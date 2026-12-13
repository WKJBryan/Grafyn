//! Pure logic for turn-taking canvas debates: prompts, turn parsing, stance
//! bookkeeping, speaker order, and the stopping rule.
//!
//! The command layer (`commands/canvas/debate.rs`) does the I/O — streaming
//! turns, calling the moderator, persisting rounds. Everything here is
//! deterministic so it can be unit-tested without a model.

use crate::models::canvas::{DebateModeratorNote, DebateResponse, DebateRound, DebateStance};
use serde_json::Value;

pub const DEBATE_FORMAT_TURNS: &str = "turns";
pub const DEFAULT_MAX_ROUNDS: u32 = 4;
pub const MIN_ROUNDS_BEFORE_SETTLED: u32 = 2;
pub const HARD_MAX_ROUNDS: u32 = 6;
pub const TURN_WORD_LIMIT: usize = 150;
/// Opening answers are quoted into every turn; cap each so long answers
/// don't crowd out the debate itself.
pub const OPENING_ANSWER_CHAR_CAP: usize = 3000;

pub const STOP_SETTLED: &str = "settled";
pub const STOP_CONCESSION: &str = "concession";
pub const STOP_ROUND_LIMIT: &str = "round_limit";

pub const STATUS_ACTIVE: &str = "active";
pub const STATUS_CONCEDED: &str = "conceded";

/// What a speaker reported on the last line of their turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PositionMove {
    Held,
    Moved(String),
    Conceded,
}

impl PositionMove {
    pub fn label(&self) -> &'static str {
        match self {
            PositionMove::Held => "held",
            PositionMove::Moved(_) => "moved",
            PositionMove::Conceded => "conceded",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedTurn {
    /// The turn without the trailing POSITION line.
    pub body: String,
    pub movement: PositionMove,
}

pub fn clamp_max_rounds(requested: u32) -> u32 {
    if requested == 0 {
        DEFAULT_MAX_ROUNDS
    } else {
        requested.clamp(MIN_ROUNDS_BEFORE_SETTLED, HARD_MAX_ROUNDS)
    }
}

/// Short display names for each model id, made unique when two ids share a
/// final path segment.
pub fn speaker_names(model_ids: &[String]) -> Vec<String> {
    let base: Vec<String> = model_ids
        .iter()
        .map(|id| id.rsplit('/').next().unwrap_or(id).to_string())
        .collect();
    base.iter()
        .enumerate()
        .map(|(index, name)| {
            let duplicates = base.iter().filter(|other| *other == name).count();
            if duplicates > 1 {
                format!("{} #{}", name, index + 1)
            } else {
                name.clone()
            }
        })
        .collect()
}

/// Generic opposing sides, used when the moderator can't frame the debate.
pub fn fallback_stance(index: usize) -> String {
    match index {
        0 => "For: make the strongest case in favour".to_string(),
        1 => "Against: make the strongest case against".to_string(),
        _ => "Devil's advocate: attack whichever side sounds most convincing".to_string(),
    }
}

pub fn initial_stances(model_ids: &[String]) -> Vec<DebateStance> {
    speaker_names(model_ids)
        .into_iter()
        .zip(model_ids.iter())
        .enumerate()
        .map(|(index, (name, model_id))| DebateStance {
            model_id: model_id.clone(),
            model_name: name,
            stance: fallback_stance(index),
            opening_stance: fallback_stance(index),
            status: STATUS_ACTIVE.to_string(),
        })
        .collect()
}

pub fn truncate_chars(text: &str, cap: usize) -> String {
    if text.chars().count() <= cap {
        return text.to_string();
    }
    let mut cut: String = text.chars().take(cap).collect();
    cut.push_str(" […]");
    cut
}

/// Pull the first JSON object out of a model reply that may wrap it in prose
/// or a code fence.
pub fn extract_json_object(raw: &str) -> Option<Value> {
    let start = raw.find('{')?;
    let end = raw.rfind('}')?;
    if end <= start {
        return None;
    }
    serde_json::from_str(&raw[start..=end]).ok()
}

fn json_str(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// Find a speaker by the name a model wrote, tolerating case and extra words.
pub fn find_speaker(stances: &[DebateStance], name: &str) -> Option<usize> {
    let wanted = name.trim().to_lowercase();
    if wanted.is_empty() {
        return None;
    }
    stances
        .iter()
        .position(|s| s.model_name.to_lowercase() == wanted || s.model_id.to_lowercase() == wanted)
        .or_else(|| {
            stances.iter().position(|s| {
                let name = s.model_name.to_lowercase();
                wanted.contains(&name) || name.contains(&wanted)
            })
        })
}

// ---------------------------------------------------------------------------
// Opening: the moderator frames the question and assigns sides
// ---------------------------------------------------------------------------

pub fn build_opening_moderator_prompt(source_content: &str, stances: &[DebateStance]) -> String {
    let names = stances
        .iter()
        .map(|s| s.model_name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "You are the moderator of a debate between {names}. You do not take sides.\n\n\
Here is what started it, including each speaker's first answer:\n{source_content}\n\n\
Frame the debate:\n\
- State the question being decided in one sentence.\n\
- Give every speaker a side to defend, in under 15 words. Draw each side from that \
speaker's first answer when the answers really differ. When answers agree, assign one \
of them the opposing side, and any extra speaker the devil's advocate role, so at least \
two sides clash.\n\
- Pick who opens.\n\n\
Reply with JSON only, no prose:\n\
{{\"question\": \"...\", \"stances\": [{{\"speaker\": \"<name>\", \"stance\": \"...\"}}], \
\"first_speaker\": \"<name>\"}}"
    )
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct OpeningPlan {
    pub question: Option<String>,
    pub first_speaker: Option<usize>,
}

/// Apply the moderator's framing to `stances`. Speakers the moderator left
/// out keep their fallback side. Returns the question and opener.
pub fn apply_opening(raw: &str, stances: &mut [DebateStance]) -> OpeningPlan {
    let Some(value) = extract_json_object(raw) else {
        return OpeningPlan::default();
    };
    if let Some(items) = value.get("stances").and_then(Value::as_array) {
        for item in items {
            let (Some(speaker), Some(stance)) =
                (json_str(item, "speaker"), json_str(item, "stance"))
            else {
                continue;
            };
            if let Some(index) = find_speaker(stances, &speaker) {
                stances[index].stance = stance.clone();
                stances[index].opening_stance = stance;
            }
        }
    }
    OpeningPlan {
        question: json_str(&value, "question"),
        first_speaker: json_str(&value, "first_speaker")
            .and_then(|name| find_speaker(stances, &name)),
    }
}

// ---------------------------------------------------------------------------
// Turns
// ---------------------------------------------------------------------------

pub struct TurnContext<'a> {
    pub question: Option<&'a str>,
    pub source_content: &'a str,
    pub stances: &'a [DebateStance],
    pub speaker: usize,
    pub rounds: &'a [DebateRound],
    pub round_number: u32,
    /// Turns already taken in the current round, in order.
    pub current_turns: &'a [DebateResponse],
    pub moderator_question: Option<&'a str>,
    pub steer: Option<&'a str>,
}

fn format_turn(turn: &DebateResponse) -> String {
    match turn.stance.as_deref() {
        Some(stance) if !stance.is_empty() => {
            format!(
                "{} ({}): {}\n",
                turn.model_name,
                stance,
                turn.content.trim()
            )
        }
        _ => format!("{}: {}\n", turn.model_name, turn.content.trim()),
    }
}

pub fn format_transcript(
    rounds: &[DebateRound],
    round_number: u32,
    current_turns: &[DebateResponse],
) -> String {
    let mut body = String::new();
    for round in rounds {
        body.push_str(&format!("\n[Round {}]\n", round.round_number));
        for turn in &round.responses {
            body.push_str(&format_turn(turn));
        }
        if let Some(note) = &round.moderator {
            if let Some(crux) = &note.crux {
                body.push_str(&format!("Moderator — the crux: {}\n", crux));
            }
            if let Some(question) = &note.question {
                body.push_str(&format!("Moderator asks: {}\n", question));
            }
        }
    }
    if !current_turns.is_empty() {
        body.push_str(&format!("\n[Round {}, so far]\n", round_number));
        for turn in current_turns {
            body.push_str(&format_turn(turn));
        }
    }
    body
}

pub fn build_turn_prompt(ctx: &TurnContext<'_>) -> String {
    let me = &ctx.stances[ctx.speaker];
    let opponents: Vec<&DebateStance> = ctx
        .stances
        .iter()
        .enumerate()
        .filter(|(index, s)| *index != ctx.speaker && s.status == STATUS_ACTIVE)
        .map(|(_, s)| s)
        .collect();

    let mut message = format!(
        "You are {} in a moderated debate. Your side: {}\n\
Defend it until an argument actually persuades you. Do not drift toward polite agreement.\n",
        me.model_name, me.stance
    );
    if let Some(question) = ctx.question {
        message.push_str(&format!("\nThe question: {}\n", question));
    }
    message.push_str("\nThe opponents and their sides:\n");
    for opponent in &opponents {
        message.push_str(&format!("- {}: {}\n", opponent.model_name, opponent.stance));
    }
    message.push_str("\nOpening answers, from before the debate:\n");
    message.push_str(ctx.source_content.trim());
    message.push('\n');

    let transcript = format_transcript(ctx.rounds, ctx.round_number, ctx.current_turns);
    if transcript.trim().is_empty() {
        message.push_str("\nNo one has spoken in the debate yet. You open it.\n");
    } else {
        message.push_str("\nThe debate so far:\n");
        message.push_str(&transcript);
    }

    if let Some(question) = ctx.moderator_question.filter(|q| !q.trim().is_empty()) {
        message.push_str(&format!(
            "\nThe moderator's question: {}\n",
            question.trim()
        ));
    }
    if let Some(steer) = ctx.steer.map(str::trim).filter(|s| !s.is_empty()) {
        message.push_str(&format!(
            "\nThe person watching wants this addressed: {}\n",
            steer
        ));
    }

    let names = opponents
        .iter()
        .map(|o| o.model_name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    message.push_str(&format!(
        "\nYour turn. Rules:\n\
- Name one opponent ({names}) and quote one specific claim they made, in quotation marks. \
Prefer the most recent thing said against you.\n\
- Attack that claim with a concrete reason, number, or counterexample, or concede it if it is right.\n\
- Do not repeat points you already made.\n\
- Under {TURN_WORD_LIMIT} words. Plain prose: no headings, lists, preamble, or pleasantries.\n"
    ));
    if ctx.moderator_question.is_some_and(|q| !q.trim().is_empty()) {
        message.push_str("- If the moderator's question is aimed at you, answer it.\n");
    }
    message.push_str(
        "- End with one final line, exactly one of:\n\
POSITION: held\n\
POSITION: moved - <your new side in under 15 words>\n\
POSITION: conceded\n",
    );
    message
}

fn strip_markup(line: &str) -> String {
    line.trim()
        .trim_matches(|c: char| c == '*' || c == '_' || c == '`' || c == '>')
        .trim()
        .to_string()
}

/// Split a turn into its body and the POSITION line. A missing or unreadable
/// line counts as `held`.
pub fn parse_turn(raw: &str) -> ParsedTurn {
    let lines: Vec<&str> = raw.trim_end().lines().collect();
    let Some(last_index) = lines.iter().rposition(|line| !line.trim().is_empty()) else {
        return ParsedTurn {
            body: String::new(),
            movement: PositionMove::Held,
        };
    };
    let last = strip_markup(lines[last_index]);
    let not_marked = || ParsedTurn {
        body: raw.trim().to_string(),
        movement: PositionMove::Held,
    };
    let Some((head, tail)) = last.split_once(':') else {
        return not_marked();
    };
    if head.trim().to_lowercase() != "position" {
        return not_marked();
    }
    let tail = tail
        .trim()
        .trim_matches(|c: char| c == '*' || c == '_')
        .trim();
    let lower = tail.to_lowercase();

    let movement = if lower.starts_with("concede") {
        PositionMove::Conceded
    } else if lower.starts_with("move") {
        let new_side = tail
            .trim_start_matches(|c: char| c.is_alphabetic())
            .trim_start_matches([' ', '-', '—', '–', ':'])
            .trim()
            .to_string();
        PositionMove::Moved(new_side)
    } else {
        PositionMove::Held
    };

    ParsedTurn {
        body: lines[..last_index].join("\n").trim().to_string(),
        movement,
    }
}

/// Update a speaker's side after their turn.
pub fn apply_turn(stances: &mut [DebateStance], speaker: usize, movement: &PositionMove) {
    let Some(stance) = stances.get_mut(speaker) else {
        return;
    };
    match movement {
        PositionMove::Held => {}
        PositionMove::Moved(new_side) => {
            if !new_side.is_empty() {
                stance.stance = new_side.clone();
            }
        }
        PositionMove::Conceded => {
            stance.status = STATUS_CONCEDED.to_string();
        }
    }
}

pub fn active_speakers(stances: &[DebateStance]) -> Vec<usize> {
    stances
        .iter()
        .enumerate()
        .filter(|(_, s)| s.status == STATUS_ACTIVE)
        .map(|(index, _)| index)
        .collect()
}

/// Speaking order for a round: active speakers, starting with the one the
/// moderator picked, otherwise rotating so no one always opens.
pub fn speaking_order(
    stances: &[DebateStance],
    first: Option<usize>,
    round_number: u32,
) -> Vec<usize> {
    let active = active_speakers(stances);
    if active.is_empty() {
        return active;
    }
    let start = first
        .and_then(|wanted| active.iter().position(|index| *index == wanted))
        .unwrap_or_else(|| (round_number.saturating_sub(1) as usize) % active.len());
    active[start..]
        .iter()
        .chain(active[..start].iter())
        .copied()
        .collect()
}

/// The stopping rule. Ends when at most one side is left standing, when no
/// one changed position for a full round (from round 2 on), or at the cap.
pub fn stop_reason(
    round_number: u32,
    max_rounds: u32,
    movements: &[PositionMove],
    stances: &[DebateStance],
) -> Option<&'static str> {
    if active_speakers(stances).len() < 2 {
        return Some(STOP_CONCESSION);
    }
    if round_number >= MIN_ROUNDS_BEFORE_SETTLED
        && !movements.is_empty()
        && movements.iter().all(|m| *m == PositionMove::Held)
    {
        return Some(STOP_SETTLED);
    }
    if round_number >= max_rounds {
        return Some(STOP_ROUND_LIMIT);
    }
    None
}

// ---------------------------------------------------------------------------
// Moderator between rounds and the closing recap
// ---------------------------------------------------------------------------

fn format_sides(stances: &[DebateStance]) -> String {
    stances
        .iter()
        .map(|s| {
            let status = if s.status == STATUS_CONCEDED {
                " (conceded)"
            } else {
                ""
            };
            format!("- {}: {}{}\n", s.model_name, s.stance, status)
        })
        .collect()
}

pub fn build_round_moderator_prompt(
    question: Option<&str>,
    stances: &[DebateStance],
    rounds: &[DebateRound],
) -> String {
    let mut message = String::from("You are the moderator of a debate. You do not take sides.\n");
    if let Some(question) = question {
        message.push_str(&format!("\nThe question: {}\n", question));
    }
    message.push_str("\nThe sides:\n");
    message.push_str(&format_sides(stances));
    message.push_str("\nTranscript:\n");
    message.push_str(&format_transcript(rounds, 0, &[]));
    message.push_str(
        "\nRead the latest round. Then:\n\
- Name the crux: the one point the sides actually disagree on, in one sentence. Not a topic, a disagreement.\n\
- Ask one pointed question, addressed by name to the speaker on the weakest footing, that forces them to deal with the crux.\n\
- Pick who speaks first next round: usually the person your question is for.\n\n\
Reply with JSON only, no prose:\n\
{\"crux\": \"...\", \"question\": \"...\", \"next_speaker\": \"<name>\"}",
    );
    message
}

pub fn parse_moderator_note(raw: &str) -> DebateModeratorNote {
    let Some(value) = extract_json_object(raw) else {
        return DebateModeratorNote::default();
    };
    DebateModeratorNote {
        crux: json_str(&value, "crux"),
        question: json_str(&value, "question"),
        next_speaker: json_str(&value, "next_speaker"),
    }
}

pub fn build_recap_prompt(
    question: Option<&str>,
    source_content: &str,
    stances: &[DebateStance],
    rounds: &[DebateRound],
    crux: Option<&str>,
) -> String {
    let mut message = String::from(
        "You moderated this debate. Write the closing summary for the person who has to decide.\n",
    );
    if let Some(question) = question {
        message.push_str(&format!("\nThe question: {}\n", question));
    }
    message.push_str("\nWhat started it:\n");
    message.push_str(source_content.trim());
    message.push_str("\n\nWhere each side ended:\n");
    message.push_str(&format_sides(stances));
    if let Some(crux) = crux {
        message.push_str(&format!("\nThe crux you named last: {}\n", crux));
    }
    message.push_str("\nTranscript:\n");
    message.push_str(&format_transcript(rounds, 0, &[]));
    message.push_str(
        "\nIn under 180 words of plain prose: state the crux, give each side's strongest \
argument that survived the attacks, say who moved or conceded and what moved them, and say \
what fact or value would settle it. Do not pick a winner — the person will. No headings or lists.\n",
    );
    message
}

/// Content for the candidate twin record captured from a verdict.
pub fn verdict_record_content(
    question: Option<&str>,
    winner_stance: Option<&str>,
    rationale: Option<&str>,
) -> String {
    let topic = question.unwrap_or("a canvas debate");
    let mut content = match winner_stance {
        Some(stance) => format!(
            "In a debate on \"{}\", was convinced by the side: \"{}\".",
            topic, stance
        ),
        None => format!("In a debate on \"{}\", no side was convincing.", topic),
    };
    if let Some(rationale) = rationale.map(str::trim).filter(|r| !r.is_empty()) {
        content.push_str(&format!(" Why: {}", rationale));
    }
    content
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn ids(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    fn turn(name: &str, stance: &str, content: &str) -> DebateResponse {
        DebateResponse {
            model_id: format!("x/{name}"),
            model_name: name.to_string(),
            content: content.to_string(),
            stance: Some(stance.to_string()),
            cost_usd: None,
            position: Some("held".to_string()),
        }
    }

    #[test]
    fn names_are_short_and_unique() {
        let names = speaker_names(&ids(&["openai/gpt-5", "anthropic/claude", "other/gpt-5"]));
        assert_eq!(names, vec!["gpt-5 #1", "claude", "gpt-5 #3"]);
    }

    #[test]
    fn fallback_stances_oppose_each_other() {
        let stances = initial_stances(&ids(&["a/one", "b/two", "c/three"]));
        assert!(stances[0].stance.starts_with("For"));
        assert!(stances[1].stance.starts_with("Against"));
        assert!(stances[2].stance.starts_with("Devil's advocate"));
        assert!(stances.iter().all(|s| s.status == STATUS_ACTIVE));
    }

    #[test]
    fn opening_assigns_sides_from_fenced_json() {
        let mut stances = initial_stances(&ids(&["openai/gpt-5", "anthropic/claude"]));
        let raw = "Sure.\n```json\n{\"question\": \"Should Ana move to Berlin?\", \"stances\": [\
{\"speaker\": \"Claude\", \"stance\": \"Stay: the rent math fails\"}, \
{\"speaker\": \"gpt-5\", \"stance\": \"Move: career upside wins\"}], \"first_speaker\": \"claude\"}\n```";
        let plan = apply_opening(raw, &mut stances);
        assert_eq!(plan.question.as_deref(), Some("Should Ana move to Berlin?"));
        assert_eq!(plan.first_speaker, Some(1));
        assert_eq!(stances[0].stance, "Move: career upside wins");
        assert_eq!(stances[1].opening_stance, "Stay: the rent math fails");
    }

    #[test]
    fn opening_garbage_keeps_fallbacks() {
        let mut stances = initial_stances(&ids(&["a/one", "b/two"]));
        let plan = apply_opening("no json here", &mut stances);
        assert_eq!(plan, OpeningPlan::default());
        assert!(stances[0].stance.starts_with("For"));
    }

    #[test]
    fn turn_prompt_demands_a_quoted_rebuttal_of_a_named_opponent() {
        let stances = initial_stances(&ids(&["a/one", "b/two"]));
        let rounds = vec![DebateRound {
            round_number: 1,
            topic: "Round 1".into(),
            responses: vec![turn("one", "For", "Rent is \"only 30%\" of pay.")],
            moderator: Some(DebateModeratorNote {
                crux: Some("Whether savings matter more than growth".into()),
                question: Some("two, what does growth buy?".into()),
                next_speaker: None,
            }),
            created_at: Utc::now(),
        }];
        let prompt = build_turn_prompt(&TurnContext {
            question: Some("Move?"),
            source_content: "Prompt: move?\none responded: yes",
            stances: &stances,
            speaker: 1,
            rounds: &rounds,
            round_number: 2,
            current_turns: &[],
            moderator_question: Some("two, what does growth buy?"),
            steer: None,
        });
        assert!(prompt.contains("You are two"));
        assert!(prompt.contains("Your side: Against"));
        assert!(prompt.contains("Name one opponent (one)"));
        assert!(prompt.contains("quotation marks"));
        assert!(prompt.contains("Under 150 words"));
        assert!(prompt.contains("Moderator — the crux: Whether savings"));
        assert!(prompt.contains("The moderator's question: two, what does growth buy?"));
        assert!(prompt.contains("POSITION: conceded"));
        assert!(!prompt.contains("Talk like a person"));
    }

    #[test]
    fn turn_prompt_shows_turns_already_taken_this_round() {
        let stances = initial_stances(&ids(&["a/one", "b/two"]));
        let current = vec![turn(
            "one",
            "For",
            "You said \"rent is fine\" but it isn't.",
        )];
        let prompt = build_turn_prompt(&TurnContext {
            question: None,
            source_content: "Prompt: x",
            stances: &stances,
            speaker: 1,
            rounds: &[],
            round_number: 1,
            current_turns: &current,
            moderator_question: None,
            steer: Some("Talk about taxes"),
        });
        assert!(prompt.contains("[Round 1, so far]"));
        assert!(prompt.contains("rent is fine"));
        assert!(prompt.contains("wants this addressed: Talk about taxes"));
        assert!(!prompt.contains("You open it"));
    }

    #[test]
    fn first_turn_is_told_it_opens() {
        let stances = initial_stances(&ids(&["a/one", "b/two"]));
        let prompt = build_turn_prompt(&TurnContext {
            question: None,
            source_content: "Prompt: x",
            stances: &stances,
            speaker: 0,
            rounds: &[],
            round_number: 1,
            current_turns: &[],
            moderator_question: None,
            steer: None,
        });
        assert!(prompt.contains("You open it"));
    }

    #[test]
    fn parses_position_lines() {
        let held = parse_turn("You claim \"x\". Wrong.\n\nPOSITION: held");
        assert_eq!(held.body, "You claim \"x\". Wrong.");
        assert_eq!(held.movement, PositionMove::Held);

        let moved =
            parse_turn("Fair point.\n**Position: moved - Move, but only with a remote fallback**");
        assert_eq!(
            moved.movement,
            PositionMove::Moved("Move, but only with a remote fallback".into())
        );
        assert_eq!(moved.body, "Fair point.");

        let conceded = parse_turn("You're right.\nPOSITION: Conceded");
        assert_eq!(conceded.movement, PositionMove::Conceded);

        let missing = parse_turn("No marker at all.");
        assert_eq!(missing.movement, PositionMove::Held);
        assert_eq!(missing.body, "No marker at all.");
    }

    #[test]
    fn conceded_speakers_sit_out_and_order_rotates() {
        let mut stances = initial_stances(&ids(&["a/one", "b/two", "c/three"]));
        assert_eq!(speaking_order(&stances, None, 1), vec![0, 1, 2]);
        assert_eq!(speaking_order(&stances, None, 2), vec![1, 2, 0]);
        assert_eq!(speaking_order(&stances, Some(2), 2), vec![2, 0, 1]);
        apply_turn(&mut stances, 1, &PositionMove::Conceded);
        assert_eq!(speaking_order(&stances, Some(1), 3), vec![0, 2]);
        apply_turn(&mut stances, 0, &PositionMove::Moved("New side".into()));
        assert_eq!(stances[0].stance, "New side");
        assert!(stances[0].opening_stance.starts_with("For"));
    }

    #[test]
    fn stopping_rule() {
        let mut stances = initial_stances(&ids(&["a/one", "b/two"]));
        let held = vec![PositionMove::Held, PositionMove::Held];
        let moved = vec![PositionMove::Held, PositionMove::Moved("x".into())];
        // Round 1 never ends as settled: everyone starts by holding.
        assert_eq!(stop_reason(1, 4, &held, &stances), None);
        assert_eq!(stop_reason(2, 4, &held, &stances), Some(STOP_SETTLED));
        assert_eq!(stop_reason(2, 4, &moved, &stances), None);
        assert_eq!(stop_reason(4, 4, &moved, &stances), Some(STOP_ROUND_LIMIT));
        apply_turn(&mut stances, 1, &PositionMove::Conceded);
        assert_eq!(stop_reason(1, 4, &moved, &stances), Some(STOP_CONCESSION));
    }

    #[test]
    fn moderator_note_parses_and_tolerates_garbage() {
        let note = parse_moderator_note(
            "{\"crux\": \"Is rent fixed?\", \"question\": \"two: why?\", \"next_speaker\": \"two\"}",
        );
        assert_eq!(note.crux.as_deref(), Some("Is rent fixed?"));
        assert_eq!(note.next_speaker.as_deref(), Some("two"));
        assert_eq!(parse_moderator_note("nope"), DebateModeratorNote::default());
    }

    #[test]
    fn recap_leaves_the_verdict_to_the_person() {
        let stances = initial_stances(&ids(&["a/one", "b/two"]));
        let prompt =
            build_recap_prompt(Some("Move?"), "Prompt: move?", &stances, &[], Some("rent"));
        assert!(prompt.contains("Do not pick a winner"));
        assert!(prompt.contains("The crux you named last: rent"));
        assert!(prompt.contains("who moved or conceded"));
    }

    #[test]
    fn max_rounds_are_clamped() {
        assert_eq!(clamp_max_rounds(0), DEFAULT_MAX_ROUNDS);
        assert_eq!(clamp_max_rounds(1), 2);
        assert_eq!(clamp_max_rounds(99), HARD_MAX_ROUNDS);
    }

    #[test]
    fn verdict_content_reads_as_evidence() {
        let content =
            verdict_record_content(Some("Move?"), Some("Stay: rent"), Some(" savings first "));
        assert_eq!(
            content,
            "In a debate on \"Move?\", was convinced by the side: \"Stay: rent\". Why: savings first"
        );
        assert!(verdict_record_content(None, None, None).contains("no side was convincing"));
    }
}
