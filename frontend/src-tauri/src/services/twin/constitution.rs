use super::cases::{is_app_field, texts_in, CasePrivacy};
use super::export::{debate_tile_ids, prompt_sources};
use super::private_text::Words;
use super::records::{is_fixed_sentence, last_promotion_was_manual};
use super::shared::{
    count_terms, excerpt, load_or_default, load_or_quarantine, shared_terms, text_contains_any,
};
use super::TwinStore;
use super::REVIEW_SUPPORT_COUNT;
use crate::models::note::Note;
use crate::models::twin::{
    ActionGap, ActionGapCreate, BeliefChange, ConstitutionInferenceSummary, ConstitutionItem,
    ConstitutionItemCreate, ConstitutionReviewRequest, ConstitutionSetup, ConstitutionStatus,
    DecisionEpisode, EvidenceRef, MemoryDigestAction, PastCase, PromotionState, PromptTarget,
    RecordOrigin, SessionTrace, TraceEventType, TwinContextRecord, UserRecord, UserRecordCreate,
    UserRecordKind, Validity, ValidityChange,
};
use crate::services::canvas_block;
use anyhow::{Context, Result};
use chrono::Utc;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

fn clean_setup_entries(entries: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    entries
        .into_iter()
        .map(|entry| entry.trim().to_string())
        .filter(|entry| !entry.is_empty())
        .filter(|entry| seen.insert(entry.to_lowercase()))
        .collect()
}

fn clean_optional_setup_entry(entry: Option<String>) -> Option<String> {
    entry
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn constitution_setup_groups(setup: &ConstitutionSetup) -> [(&'static str, &[String]); 5] {
    [
        ("values", &setup.values),
        ("taste", &setup.tastes),
        ("constraints", &setup.constraints),
        ("somatic", &setup.somatic_cues),
        ("action_tendency", &setup.action_tendencies),
    ]
}

fn constitution_setup_keys(setup: &ConstitutionSetup) -> HashSet<String> {
    constitution_setup_groups(setup)
        .into_iter()
        .flat_map(|(dimension, entries)| {
            entries
                .iter()
                .map(move |entry| constitution_key(dimension, entry))
        })
        .collect()
}

fn constitution_key(dimension: &str, claim: &str) -> String {
    format!(
        "{}::{}",
        dimension.trim().to_lowercase(),
        normalize_key_text(claim)
    )
}

fn action_gap_key(stated_value: &str, revealed_behavior: &str) -> String {
    format!(
        "{}::{}",
        normalize_key_text(stated_value),
        normalize_key_text(revealed_behavior)
    )
}

pub(super) fn normalize_key_text(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn constitution_allows_record(record: &UserRecord) -> bool {
    !matches!(
        record.promotion_state,
        PromotionState::Rejected | PromotionState::Private | PromotionState::NoTrain
    ) && record.kind != UserRecordKind::Fact
}

fn behavior_event_for_constitution(event_type: &TraceEventType) -> bool {
    matches!(
        event_type,
        TraceEventType::PromptSubmitted
            | TraceEventType::FeedbackRecorded
            | TraceEventType::RankingRecorded
            | TraceEventType::InsightCaptured
            | TraceEventType::DebateStarted
            | TraceEventType::DebateContinued
            | TraceEventType::DebateVerdictRecorded
            | TraceEventType::NoteExported
            | TraceEventType::NoteCanonicalPromoted
            | TraceEventType::DecisionEpisodeCreated
            | TraceEventType::OutcomeFollowUpRecorded
    )
}

fn constitution_status_from_record(record: &UserRecord) -> ConstitutionStatus {
    let support_count = record.evidence_refs.len();
    match record.promotion_state {
        // Only the user's endorsement makes an item Active.
        PromotionState::Endorsed if support_count >= REVIEW_SUPPORT_COUNT => {
            ConstitutionStatus::Active
        }
        _ => ConstitutionStatus::Candidate,
    }
}

pub(super) fn constitution_context_allowed(status: &ConstitutionStatus) -> bool {
    matches!(
        status,
        ConstitutionStatus::Active | ConstitutionStatus::Candidate | ConstitutionStatus::Softened
    )
}

fn constitution_status_is_private(status: &ConstitutionStatus) -> bool {
    matches!(
        status,
        ConstitutionStatus::Private | ConstitutionStatus::NoTrain
    )
}

/// Whether this item or gap keeps another with the same text from being made. A copy the
/// twin does not use does not (`unused_ids`); one the user closed by review does.
fn blocks_same_text(status: &ConstitutionStatus, id: &str, unused_ids: &HashSet<String>) -> bool {
    !constitution_context_allowed(status) || !unused_ids.contains(id)
}

/// Note inference stores the sentence under one of these prefixes.
const NOTE_CLAIM_PREFIXES: [&str; 3] = [
    "Note-backed preference: ",
    "Note-backed reasoning pattern: ",
    "Interview finding: ",
];

pub(super) fn without_note_prefix(content: &str) -> &str {
    NOTE_CLAIM_PREFIXES
        .iter()
        .find_map(|prefix| content.strip_prefix(prefix))
        .unwrap_or(content)
}

fn push_copy_keys(keys: &mut Vec<String>, content: &str) {
    keys.push(normalize_key_text(content));
    if let Some((stated_value, revealed_behavior)) = split_action_gap_claim(content) {
        keys.push(action_gap_key(&stated_value, &revealed_behavior));
    }
}

/// The keys of the item claim and of the gap that inference makes from this text.
/// A note-backed claim is a copy of the same sentence without the prefix.
fn copied_texts(content: &str) -> impl Iterator<Item = String> {
    let mut keys = Vec::new();
    push_copy_keys(&mut keys, content);
    let sentence = without_note_prefix(content);
    if sentence != content {
        push_copy_keys(&mut keys, sentence);
    }
    keys.into_iter()
}

/// Whether this text, or the gap that inference makes from it, is one of `texts`.
pub(super) fn is_copy_of_any(content: &str, texts: &HashSet<String>) -> bool {
    copied_texts(content).any(|text| texts.contains(&text))
}

/// The app writes the text of a ranking, so many have the same one.
pub(super) fn is_ranking(record: &UserRecord) -> bool {
    record.metadata.get("feedback_type").and_then(Value::as_str) == Some("ranking")
}

/// Whether the app wrote this text: records with an equal one then share nothing of the user's.
fn has_app_text(record: &UserRecord) -> bool {
    is_ranking(record) || is_fixed_sentence(record)
}

fn change_reasons(validity: &Validity) -> impl Iterator<Item = &str> {
    let changes = validity.validity_history.iter();
    changes.filter_map(|change| change.why.as_deref())
}

/// Whether the app made the record's text from a click: it names a model and quotes a question
/// or a side.
pub(super) fn is_from_pick(record: &UserRecord) -> bool {
    record_quotes_judged_response(record) || debate_id(record).is_some()
}

/// The debate of a verdict that is a record.
fn debate_id(record: &UserRecord) -> Option<&str> {
    record.metadata.get("debate_id").and_then(Value::as_str)
}

/// The tiles and the debate that a click was about.
fn judged_ids(record: &UserRecord, traces: &[SessionTrace]) -> Vec<String> {
    let tile_ids = record.evidence_refs.iter().flat_map(|e| e.tile_id.clone());
    // The evidence has only the first answer of a ranking or a debate.
    let ranked = record.metadata.get("ranked_responses");
    let ranked = ranked.and_then(Value::as_array).into_iter().flatten();
    let ranked = ranked.filter_map(|answer| answer["tile_id"].as_str());
    let mut ids = tile_ids
        .chain(ranked.map(str::to_string))
        .collect::<Vec<_>>();
    if let Some(debate_id) = debate_id(record) {
        ids.push(debate_id.to_string());
        let events = traces.iter().flat_map(|trace| &trace.events);
        let started = events
            .filter(|event| event.event_type == TraceEventType::DebateStarted)
            .filter(|event| event.payload["debate_id"].as_str() == Some(debate_id));
        ids.extend(started.flat_map(|event| debate_tile_ids(&event.payload)));
    }
    ids
}

fn is_private_record(record: &UserRecord) -> bool {
    matches!(
        record.promotion_state,
        PromotionState::Private | PromotionState::NoTrain
    )
}

/// What the user typed for a decision. Many decisions have the option "No" or the stakes "Money",
/// so short options and single words do not count.
pub(super) fn decision_texts(decision: &DecisionEpisode) -> impl Iterator<Item = &str> {
    let options = [&decision.initial_leaning, &decision.chosen_option];
    let options = options.into_iter().flatten().chain(&decision.options);
    [
        &decision.choice_reason,
        &decision.stakes,
        &decision.outcome,
        &decision.lesson,
        &decision.missed_something,
        &decision.correction_note,
    ]
    .into_iter()
    .flatten()
    .filter(|text| !Words::new(text).is_one_word())
    .chain([&decision.decision])
    .chain(options.filter(|option| count_terms(option) >= 3))
    .map(String::as_str)
}

/// The reasons that the Decision Mirror buttons in `CanvasContainer.vue` send. The last one is
/// from versions up to 0.5.0.
const APP_REASONS: [&str; 4] = [
    "Decision Mirror reflection marked useful",
    "Decision Mirror reflection marked Not Me",
    "Decision Mirror pattern rejected",
    "Saved from Decision Mirror one-click feedback",
];

/// What the user typed about a record: its text, the note of a click, and why it changed.
fn typed_texts(record: &UserRecord) -> impl Iterator<Item = &str> {
    let text = (!has_app_text(record)).then_some(record.content.as_str());
    let note = record.metadata.get("rationale").and_then(Value::as_str);
    let note = note.filter(|note| !APP_REASONS.contains(note));
    text.into_iter()
        .chain(note)
        .chain(change_reasons(&record.validity))
}

/// Every text saved in a record, such as the prompt of the answer it is about, apart from
/// sentences the app wrote. The reason of a change is not here: it is left out by itself.
fn saved_texts(record: &UserRecord) -> Vec<&str> {
    let saved = record.metadata.iter().filter(|(key, _)| !is_app_field(key));
    let mut texts = texts_in(saved.map(|(_, value)| value));
    if !has_app_text(record) {
        texts.push(&record.content);
    }
    texts
}

/// Adds the records with the same text. An item or gap without links has its own source.
fn link_equal_records(linked_record_ids: &mut Vec<String>, equal: Option<&Vec<String>>) -> bool {
    if linked_record_ids.is_empty() {
        return false;
    }
    let missing = equal
        .into_iter()
        .flatten()
        .filter(|id| !linked_record_ids.contains(id))
        .cloned()
        .collect::<Vec<_>>();
    linked_record_ids.extend_from_slice(&missing);
    !missing.is_empty()
}

/// What the user leaned towards and what they chose instead, as the text of an action gap.
fn decision_gap_claim(decision: &DecisionEpisode) -> Option<(String, String)> {
    let leaning = decision.initial_leaning.as_deref()?.trim();
    let chosen = decision.chosen_option.as_deref()?.trim();
    (!leaning.eq_ignore_ascii_case(chosen)).then(|| {
        (
            format!("Initial leaning: {leaning}"),
            format!("Chosen option: {chosen}"),
        )
    })
}

fn constitution_status_for_action(action: &MemoryDigestAction) -> ConstitutionStatus {
    match action {
        MemoryDigestAction::Keep => ConstitutionStatus::Active,
        MemoryDigestAction::Soften => ConstitutionStatus::Softened,
        MemoryDigestAction::NotMe => ConstitutionStatus::NotMe,
        MemoryDigestAction::Private => ConstitutionStatus::Private,
        MemoryDigestAction::NoTrain => ConstitutionStatus::NoTrain,
        MemoryDigestAction::Reject => ConstitutionStatus::Rejected,
    }
}

fn constitution_status_sort_key(status: &ConstitutionStatus) -> u8 {
    match status {
        ConstitutionStatus::Active => 0,
        ConstitutionStatus::Candidate => 1,
        ConstitutionStatus::Softened => 2,
        ConstitutionStatus::NotMe => 3,
        ConstitutionStatus::Private => 4,
        ConstitutionStatus::NoTrain => 5,
        ConstitutionStatus::Rejected => 6,
    }
}

fn infer_constitution_dimension(content: &str, kind: &UserRecordKind) -> String {
    let lower = content.to_lowercase();
    if text_contains_any(&lower, &["taste", "aesthetic", "style", "design", "feel"]) {
        "taste".to_string()
    } else if text_contains_any(
        &lower,
        &["constraint", "deadline", "budget", "time", "cost"],
    ) {
        "constraints".to_string()
    } else if text_contains_any(&lower, &["somatic", "gut", "body", "energy", "fatigue"]) {
        "somatic".to_string()
    } else if text_contains_any(&lower, &["value", "principle", "mission", "care about"]) {
        "values".to_string()
    } else {
        match kind {
            UserRecordKind::Preference => "preferences".to_string(),
            UserRecordKind::ReasoningPattern => "reasoning".to_string(),
            UserRecordKind::Fact => "facts".to_string(),
        }
    }
}

fn note_is_interview(note: &Note) -> bool {
    note.properties
        .get("source_type")
        .or_else(|| note.properties.get("source"))
        .and_then(Value::as_str)
        .is_some_and(|value| value.eq_ignore_ascii_case("interview"))
        || note
            .tags
            .iter()
            .any(|tag| tag.eq_ignore_ascii_case("interview"))
}

#[derive(Debug, Clone)]
struct InterviewTurn {
    role: String,
    content: String,
}

enum InterviewExtraction {
    Unlabeled,
    Labeled {
        interviewer_turns: Vec<InterviewTurn>,
        interviewee_turns: Vec<InterviewTurn>,
    },
}

fn extract_interview_note_evidence(note: &Note) -> InterviewExtraction {
    let content = canvas_block::without_markers(&note.content);
    let turns = extract_markdown_interview_turns(&content)
        .or_else(|| extract_colon_labeled_interview_turns(&content));
    let Some(turns) = turns else {
        return InterviewExtraction::Unlabeled;
    };
    let interviewer_turns = turns
        .iter()
        .filter(|turn| turn.role == "user")
        .cloned()
        .collect::<Vec<_>>();
    let interviewee_turns = turns
        .into_iter()
        .filter(|turn| turn.role == "interviewee")
        .collect::<Vec<_>>();
    if interviewer_turns.is_empty() || interviewee_turns.is_empty() {
        return InterviewExtraction::Unlabeled;
    }
    InterviewExtraction::Labeled {
        interviewer_turns,
        interviewee_turns,
    }
}

fn extract_markdown_interview_turns(content: &str) -> Option<Vec<InterviewTurn>> {
    let mut turns = Vec::new();
    let mut current_role: Option<String> = None;
    let mut current_content = String::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(role) = markdown_message_role(trimmed) {
            flush_interview_turn(&mut turns, &mut current_role, &mut current_content);
            current_role = Some(role);
            continue;
        }
        if current_role.is_some() {
            current_content.push_str(line);
            current_content.push('\n');
        }
    }
    flush_interview_turn(&mut turns, &mut current_role, &mut current_content);
    if turns.len() >= 2 {
        Some(turns)
    } else {
        None
    }
}

fn markdown_message_role(line: &str) -> Option<String> {
    let lower = line.to_lowercase();
    if !(lower.starts_with("### message") || lower.starts_with("## message")) {
        return None;
    }
    if lower.contains("interviewee") || lower.contains("participant") {
        Some("interviewee".to_string())
    } else if lower.contains("user")
        || lower.contains("interviewer")
        || lower.contains("researcher")
    {
        Some("user".to_string())
    } else {
        None
    }
}

fn extract_colon_labeled_interview_turns(content: &str) -> Option<Vec<InterviewTurn>> {
    let mut turns = Vec::new();
    for line in content.lines() {
        let Some((speaker, body)) = line.split_once(':') else {
            continue;
        };
        let speaker = speaker.trim().to_lowercase();
        let role = match speaker.as_str() {
            "interviewer" | "researcher" | "moderator" | "facilitator" | "me" | "user" => "user",
            "interviewee" | "participant" | "respondent" | "customer" | "student" | "teacher" => {
                "interviewee"
            }
            _ => continue,
        };
        let content = body.trim();
        if !content.is_empty() {
            turns.push(InterviewTurn {
                role: role.to_string(),
                content: content.to_string(),
            });
        }
    }
    if turns.len() >= 2 {
        Some(turns)
    } else {
        None
    }
}

fn flush_interview_turn(
    turns: &mut Vec<InterviewTurn>,
    current_role: &mut Option<String>,
    current_content: &mut String,
) {
    let Some(role) = current_role.take() else {
        return;
    };
    let content = current_content.trim().to_string();
    current_content.clear();
    if content.is_empty() {
        return;
    }
    turns.push(InterviewTurn { role, content });
}

fn constitution_claim_from_interviewer_turn(content: &str) -> Option<(String, String)> {
    let lower = content.to_lowercase();
    if text_contains_any(
        &lower,
        &[
            "concrete example",
            "compare",
            "why",
            "how do you",
            "what makes",
            "walk me through",
        ],
    ) {
        return Some((
            "reasoning".to_string(),
            "Uses interview questions to probe for concrete examples and comparisons before treating claims as useful.".to_string(),
        ));
    }
    None
}

fn looks_like_research_finding(content: &str) -> bool {
    content.split_whitespace().count() >= 8
        && text_contains_any(
            content,
            &[
                "need", "want", "trust", "frustrat", "prefer", "hard", "easy", "useful", "demo",
                "workflow",
            ],
        )
}

fn constitution_claim_from_note(note: &Note) -> Option<(String, String)> {
    if note.is_topic_hub() {
        return None;
    }
    let content = canvas_block::without_markers(&note.content);
    let content = content.trim();
    if content.len() < 24 {
        return None;
    }
    let lower = content.to_lowercase();
    if !text_contains_any(
        &lower,
        &[
            "i prefer",
            "i need",
            "i value",
            "my reasoning",
            "works for me",
            "not me",
            "i reject",
            "i decide",
        ],
    ) {
        return None;
    }
    if text_contains_any(&lower, &["prefer"]) {
        Some((
            "preferences".to_string(),
            format!("Note-backed preference: {}", excerpt(content)),
        ))
    } else {
        Some((
            "reasoning".to_string(),
            format!("Note-backed reasoning pattern: {}", excerpt(content)),
        ))
    }
}

fn note_evidence_ref(
    note: &Note,
    source_type: &str,
    source_label: &str,
    speaker_role: Option<&str>,
    content: &str,
) -> EvidenceRef {
    EvidenceRef {
        trace_id: format!("note-{}", note.id),
        event_id: note.id.clone(),
        session_id: "vault-note".to_string(),
        tile_id: None,
        model_id: None,
        note: Some(note.title.clone()),
        source_type: Some(source_type.to_string()),
        source_id: Some(note.id.clone()),
        source_label: Some(source_label.to_string()),
        excerpt: Some(excerpt(content.trim())),
        speaker_role: speaker_role.map(ToOwned::to_owned),
    }
}

fn constitution_item_is_vault_derived(item: &ConstitutionItem) -> bool {
    matches!(
        item.source.as_deref(),
        Some("note_inference")
            | Some("interview_behavior_inference")
            | Some("interview_research_inference")
    ) || item.evidence_refs.iter().any(|evidence| {
        matches!(
            evidence.source_type.as_deref(),
            Some("note") | Some("interview-question") | Some("interview-answer")
        )
    })
}

fn record_is_vault_derived(record: &UserRecord) -> bool {
    record.metadata.contains_key("source_note_id")
        || matches!(
            record.metadata.get("source_type").and_then(Value::as_str),
            Some("interview_answer") | Some("note")
        )
        || record.evidence_refs.iter().any(|evidence| {
            matches!(
                evidence.source_type.as_deref(),
                Some("note") | Some("interview-question") | Some("interview-answer")
            )
        })
}

/// Accept, reject and ranking records quote the prompt or model names, not the user's view.
fn record_quotes_judged_response(record: &UserRecord) -> bool {
    matches!(
        record.metadata.get("feedback_type").and_then(Value::as_str),
        Some("accept" | "reject" | "ranking")
    )
}

fn split_action_gap_claim(content: &str) -> Option<(String, String)> {
    // ASCII only: full lowercasing can change the byte length and shift the split point.
    let lowered = content.to_ascii_lowercase();
    for separator in [" but ", " however ", " yet ", " although "] {
        if let Some(index) = lowered.find(separator) {
            let left = content[..index].trim();
            let right = content[index + separator.len()..].trim();
            if left.len() >= 8 && right.len() >= 8 {
                return Some((left.to_string(), right.to_string()));
            }
        }
    }
    None
}

fn constitution_item_relevance(item: &ConstitutionItem, query: &str) -> usize {
    let mut haystack = format!("{} {} {}", item.claim, item.dimension, item.scope.join(" "));
    for tension in &item.tensions {
        haystack.push(' ');
        haystack.push_str(tension);
    }
    shared_terms(query, &haystack)
}

fn action_gap_relevance(gap: &ActionGap, query: &str) -> usize {
    let mut haystack = format!(
        "{} {} {}",
        gap.stated_value, gap.revealed_behavior, gap.decision_risk
    );
    if let Some(driver) = &gap.driver_hypothesis {
        haystack.push(' ');
        haystack.push_str(driver);
    }
    if let Some(signal) = &gap.somatic_taste_signal {
        haystack.push(' ');
        haystack.push_str(signal);
    }
    shared_terms(query, &haystack)
}

/// Approved records, candidate records, Constitution items, action gaps, past decisions and
/// changes of mind.
type TwinContext = (
    Vec<TwinContextRecord>,
    Vec<TwinContextRecord>,
    Vec<ConstitutionItem>,
    Vec<ActionGap>,
    Vec<PastCase>,
    Vec<BeliefChange>,
);

/// What must not leave the machine or reach a model.
#[derive(Default)]
pub(super) struct PrivateIds {
    pub(super) ids: HashSet<String>,
    /// The normalized text of every private statement, open or ended.
    pub(super) texts: HashSet<String>,
    /// The same without records the app wrote. Its sentences are not the user's, so marking
    /// such a record hides no other statement that only has the same words.
    pub(super) user_texts: HashSet<String>,
    pub(super) cases: CasePrivacy,
    /// What the user typed in private statements, without the text the app makes of a click.
    typed_words: Vec<Words>,
    /// The statements that hold the words of a private case.
    case_copies: HashSet<String>,
    /// The clicks behind the learned cases that hold private words.
    pub(super) case_event_ids: HashSet<String>,
}

impl PrivateIds {
    /// Whether a text holds the words of a private case or of a private statement.
    pub(super) fn words_are_in(&self, text: &str) -> bool {
        let text = Words::new(text);
        let mut private = self.cases.private_words.iter().chain(&self.typed_words);
        private.any(|words| words.are_in(&text))
    }
}

fn cited_decision_ids(gap: &ActionGap) -> impl Iterator<Item = &String> {
    gap.evidence_refs
        .iter()
        .filter(|evidence| evidence.source_type.as_deref() == Some("decision"))
        .filter_map(|evidence| evidence.source_id.as_ref())
}

/// Every item and gap with what its text is copied from: records or, for a gap without them,
/// the decision.
pub(super) fn linked_ids<'a>(
    items: &'a [ConstitutionItem],
    gaps: &'a [ActionGap],
) -> impl Iterator<Item = (&'a String, Vec<&'a String>)> {
    let items = items
        .iter()
        .map(|item| (&item.id, item.linked_record_ids.iter().collect()));
    items.chain(gaps.iter().map(|gap| {
        let mut ids = gap.linked_record_ids.iter().collect::<Vec<_>>();
        if ids.is_empty() {
            ids.extend(cited_decision_ids(gap));
        }
        (&gap.id, ids)
    }))
}

/// Pass the decision being answered as `exclude_episode_id`: an action gap derived from
/// it states the option the user chose.
fn select_constitution_context(
    items: Vec<ConstitutionItem>,
    gaps: Vec<ActionGap>,
    hidden_ids: &HashSet<String>,
    query: &str,
    exclude_episode_id: Option<&str>,
) -> (Vec<ConstitutionItem>, Vec<ActionGap>) {
    let mut items = items
        .into_iter()
        .filter(|item| constitution_context_allowed(&item.status) && !hidden_ids.contains(&item.id))
        .map(|item| (constitution_item_relevance(&item, query), item))
        .filter(|(score, item)| *score > 0 || item.status == ConstitutionStatus::Active)
        .collect::<Vec<_>>();
    items.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| {
                b.1.priority
                    .partial_cmp(&a.1.priority)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| b.1.updated_at.cmp(&a.1.updated_at))
    });

    let mut gaps = gaps
        .into_iter()
        .filter(|gap| {
            constitution_context_allowed(&gap.status)
                && !hidden_ids.contains(&gap.id)
                && !exclude_episode_id.is_some_and(|id| {
                    gap.evidence_refs
                        .iter()
                        .any(|evidence| evidence.source_id.as_deref() == Some(id))
                })
        })
        .map(|gap| (action_gap_relevance(&gap, query), gap))
        .filter(|(score, gap)| *score > 0 || gap.status == ConstitutionStatus::Active)
        .collect::<Vec<_>>();
    gaps.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| {
                b.1.confidence
                    .partial_cmp(&a.1.confidence)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| b.1.updated_at.cmp(&a.1.updated_at))
    });

    (
        items.into_iter().take(8).map(|(_, item)| item).collect(),
        gaps.into_iter().take(4).map(|(_, gap)| gap).collect(),
    )
}

impl TwinStore {
    pub fn list_constitution_items(&self) -> Result<Vec<ConstitutionItem>> {
        let mut items = Vec::new();
        if !self.constitution_path.exists() {
            return Ok(items);
        }

        for entry in WalkDir::new(&self.constitution_path)
            .min_depth(1)
            .max_depth(1)
            .into_iter()
            .filter_map(|entry| entry.ok())
        {
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "json") {
                if let Some(item) =
                    load_or_quarantine::<ConstitutionItem>(path, "constitution item")
                {
                    items.push(item);
                }
            }
        }

        items.sort_by(|a, b| {
            constitution_status_sort_key(&a.status)
                .cmp(&constitution_status_sort_key(&b.status))
                .then_with(|| {
                    b.priority
                        .partial_cmp(&a.priority)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        Ok(items)
    }

    /// The items the user can review and export.
    pub fn list_shown_constitution_items(&mut self) -> Result<Vec<ConstitutionItem>> {
        self.ensure_record_cache()?;
        let mut items = self.list_constitution_items()?;
        items.retain(|item| !self.is_retired_copy(item));
        Ok(items)
    }

    /// An unreviewed copy of a fixed sentence that no longer counts. Inference makes some copies
    /// Active, so the status does not tell; only the user's review moves `updated_at`. Such a
    /// sentence never made an action gap.
    pub(super) fn is_retired_copy(&self, item: &ConstitutionItem) -> bool {
        item.updated_at == item.created_at
            && !item.linked_record_ids.is_empty()
            && item
                .linked_record_ids
                .iter()
                .all(|id| self.retired_record_ids.contains(id))
    }

    pub fn create_constitution_item(
        &self,
        create: ConstitutionItemCreate,
    ) -> Result<ConstitutionItem> {
        let now = Utc::now();
        let item = ConstitutionItem {
            id: uuid::Uuid::new_v4().to_string(),
            claim: create.claim,
            dimension: create.dimension,
            scope: create.scope,
            priority: create.priority.clamp(0.0, 1.0),
            confidence: create.confidence.clamp(0.0, 1.0),
            status: create.status,
            evidence_refs: create.evidence_refs,
            tensions: create.tensions,
            linked_record_ids: create.linked_record_ids,
            source: create.source,
            created_at: now,
            updated_at: now,
            validity: Validity::default(),
        };
        self.write_constitution_file(&item)?;
        Ok(item)
    }

    pub fn review_constitution_item(
        &mut self,
        id: &str,
        request: ConstitutionReviewRequest,
    ) -> Result<ConstitutionItem> {
        Self::validate_file_id(id)?;
        self.ensure_record_cache()?;
        let mut item = self.read_constitution_file(&self.constitution_file_path(id))?;
        item.status = constitution_status_for_action(&request.action);
        // A principle does not count while its records are rejected, so keeping it takes that
        // back, with the states that the memory digest gives. A closed one stays the past.
        let is_rejected = |id: &String| {
            let record = self.record_cache.get(id);
            record.is_some_and(|record| {
                record.promotion_state == PromotionState::Rejected && !record.validity.has_end()
            })
        };
        let state = match request.action {
            MemoryDigestAction::Keep => Some(PromotionState::Endorsed),
            MemoryDigestAction::Soften => Some(PromotionState::Candidate),
            _ => None,
        };
        let is_hidden = !item.validity.has_end() && item.linked_record_ids.iter().all(is_rejected);
        if let Some(state) = state.filter(|_| is_hidden) {
            for record_id in &item.linked_record_ids {
                let rationale = request.rationale.clone();
                self.set_user_record_promotion(record_id, state.clone(), rationale)?;
            }
        }
        item.updated_at = Utc::now();
        self.write_constitution_file(&item)?;
        self.append_trace_event(
            "constitution-review",
            TraceEventType::ConstitutionItemReviewed,
            json!({
                "constitution_item_id": item.id,
                "action": request.action,
                "rationale": request.rationale,
            }),
        )?;
        Ok(item)
    }

    pub fn list_action_gaps(&self) -> Result<Vec<ActionGap>> {
        let mut gaps = Vec::new();
        if !self.action_gaps_path.exists() {
            return Ok(gaps);
        }

        for entry in WalkDir::new(&self.action_gaps_path)
            .min_depth(1)
            .max_depth(1)
            .into_iter()
            .filter_map(|entry| entry.ok())
        {
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "json") {
                if let Some(gap) = load_or_quarantine::<ActionGap>(path, "action gap") {
                    gaps.push(gap);
                }
            }
        }

        gaps.sort_by(|a, b| {
            constitution_status_sort_key(&a.status)
                .cmp(&constitution_status_sort_key(&b.status))
                .then_with(|| {
                    b.confidence
                        .partial_cmp(&a.confidence)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        Ok(gaps)
    }

    pub fn create_action_gap(&self, create: ActionGapCreate) -> Result<ActionGap> {
        let now = Utc::now();
        let gap = ActionGap {
            id: uuid::Uuid::new_v4().to_string(),
            stated_value: create.stated_value,
            revealed_behavior: create.revealed_behavior,
            driver_hypothesis: create.driver_hypothesis,
            somatic_taste_signal: create.somatic_taste_signal,
            decision_risk: create.decision_risk,
            evidence_refs: create.evidence_refs,
            linked_record_ids: create.linked_record_ids,
            confidence: create.confidence.clamp(0.0, 1.0),
            status: create.status,
            created_at: now,
            updated_at: now,
        };
        self.write_action_gap_file(&gap)?;
        Ok(gap)
    }

    pub fn review_action_gap(
        &mut self,
        id: &str,
        request: ConstitutionReviewRequest,
    ) -> Result<ActionGap> {
        Self::validate_file_id(id)?;
        let mut gap = self.read_action_gap_file(&self.action_gap_file_path(id))?;
        gap.status = constitution_status_for_action(&request.action);
        gap.updated_at = Utc::now();
        self.write_action_gap_file(&gap)?;
        self.append_trace_event(
            "constitution-review",
            TraceEventType::ActionGapReviewed,
            json!({
                "action_gap_id": gap.id,
                "action": request.action,
                "rationale": request.rationale,
            }),
        )?;
        Ok(gap)
    }

    pub fn get_constitution_setup(&self) -> Result<ConstitutionSetup> {
        load_or_default(&self.setup_path, "constitution setup")
    }

    pub fn save_constitution_setup(
        &mut self,
        mut setup: ConstitutionSetup,
    ) -> Result<ConstitutionSetup> {
        setup.twin_name = clean_optional_setup_entry(setup.twin_name);
        setup.twin_role = clean_optional_setup_entry(setup.twin_role);
        setup.source_boundaries = clean_setup_entries(setup.source_boundaries);
        setup.values = clean_setup_entries(setup.values);
        setup.tastes = clean_setup_entries(setup.tastes);
        setup.constraints = clean_setup_entries(setup.constraints);
        setup.somatic_cues = clean_setup_entries(setup.somatic_cues);
        setup.action_tendencies = clean_setup_entries(setup.action_tendencies);
        setup.updated_at = Some(Utc::now());
        let event = self.append_trace_event(
            "constitution-setup",
            TraceEventType::ConstitutionSetupSaved,
            json!({
                "twin_name": setup.twin_name,
                "twin_role": setup.twin_role,
                "source_boundaries": setup.source_boundaries,
                "values": setup.values,
                "tastes": setup.tastes,
                "constraints": setup.constraints,
                "somatic_cues": setup.somatic_cues,
                "action_tendencies": setup.action_tendencies,
            }),
        )?;
        let previous = constitution_setup_keys(&self.get_constitution_setup()?);
        // Before the write: if this fails, the saved setup still lists the lines to retry.
        self.end_dropped_setup_items(&previous, &setup)?;
        self.write_pretty_json(&self.setup_path, &setup)?;
        let evidence_ref = EvidenceRef {
            trace_id: "constitution-setup".to_string(),
            event_id: event.id,
            session_id: "constitution-setup".to_string(),
            tile_id: None,
            model_id: None,
            note: Some("Guided Twin setup".to_string()),
            source_type: Some("setup".to_string()),
            source_id: Some("constitution-setup".to_string()),
            source_label: Some("Guided Twin setup".to_string()),
            excerpt: None,
            speaker_role: None,
        };

        self.seed_constitution_setup_items(&previous, &setup, evidence_ref)?;
        Ok(setup)
    }

    #[cfg(test)]
    pub fn run_constitution_inference(&mut self) -> Result<ConstitutionInferenceSummary> {
        self.run_constitution_inference_with_notes(&[])
    }

    pub fn run_constitution_inference_with_notes(
        &mut self,
        notes: &[Note],
    ) -> Result<ConstitutionInferenceSummary> {
        self.ensure_record_cache()?;
        let current_note_ids = notes
            .iter()
            .map(|note| note.id.clone())
            .collect::<HashSet<_>>();
        let pruned_stale_records = self.prune_stale_note_records(&current_note_ids)?;
        let pruned_stale_constitution_items =
            self.prune_stale_note_constitution_items(&current_note_ids)?;
        let existing_items = self.list_constitution_items()?;
        let existing_gaps = self.list_action_gaps()?;
        let private = self.private_ids(&existing_items, &existing_gaps)?;
        let hidden_ids = self.hidden_ids(&private, &existing_items, &existing_gaps);
        let unused_ids = self.unused_ids(&private, &existing_items, &existing_gaps);
        let now = Utc::now();
        let records = self
            .record_cache
            .values()
            .filter(|record| constitution_allows_record(record) && !hidden_ids.contains(&record.id))
            .filter(|record| record.validity.is_current(now))
            .cloned()
            .collect::<Vec<_>>();
        let traces = self.list_session_traces()?;
        let scanned_behavior_events = traces
            .iter()
            .flat_map(|trace| trace.events.iter())
            .filter(|event| behavior_event_for_constitution(&event.event_type))
            .count();
        let decisions = self.list_decision_episodes()?;
        // A note makes nothing again that ended or is private, whichever note or dimension it
        // came from. A record that is true does, unless a review of the ended item forbids it.
        let ended_texts = {
            let records = self.record_cache.values();
            let records = records.map(|record| (&record.content, &record.validity));
            let items = existing_items
                .iter()
                .map(|item| (&item.claim, &item.validity));
            records
                .chain(items)
                .filter(|(_, validity)| validity.has_ended(now))
                .flat_map(|(text, _)| copied_texts(text))
                .collect::<HashSet<_>>()
        };
        let is_closed_text = |claim: &str| {
            is_copy_of_any(claim, &ended_texts) || is_copy_of_any(claim, &private.user_texts)
        };
        let mut item_keys = existing_items
            .iter()
            .filter(|item| blocks_same_text(&item.status, &item.id, &unused_ids))
            .filter(|item| {
                !constitution_context_allowed(&item.status) || !item.validity.has_ended(now)
            })
            .map(|item| constitution_key(&item.dimension, &item.claim))
            .collect::<HashSet<_>>();
        let mut gap_keys = existing_gaps
            .iter()
            .filter(|gap| blocks_same_text(&gap.status, &gap.id, &unused_ids))
            .map(|gap| action_gap_key(&gap.stated_value, &gap.revealed_behavior))
            .collect::<HashSet<_>>();

        // A note claim quotes the note's opening, so its key changes with every edit there.
        let reviewed_source_ids = existing_items
            .iter()
            .filter(|item| {
                item.status != ConstitutionStatus::Candidate || item.validity.last().is_some()
            })
            .flat_map(|item| &item.evidence_refs)
            .filter_map(|evidence| evidence.source_id.clone())
            .collect::<HashSet<_>>();

        let mut created_constitution_items = 0_usize;
        let mut created_action_gaps = 0_usize;
        let mut auto_active_items = 0_usize;
        let mut review_candidate_items = 0_usize;
        let mut skipped_domain_claims = 0_usize;
        let mut extracted_research_findings = 0_usize;

        for record in &records {
            let dimension = infer_constitution_dimension(&record.content, &record.kind);
            let claim = record.content.trim().to_string();
            if claim.is_empty() || is_ranking(record) {
                continue;
            }
            let key = constitution_key(&dimension, &claim);
            if item_keys.insert(key) {
                let status = constitution_status_from_record(record);
                if status == ConstitutionStatus::Active {
                    auto_active_items += 1;
                } else if status == ConstitutionStatus::Candidate {
                    review_candidate_items += 1;
                }
                let source = if record.origin == RecordOrigin::Inferred {
                    "behavior_inference"
                } else {
                    "constitution_inference"
                };
                let mut item = self.create_constitution_item(ConstitutionItemCreate {
                    claim,
                    dimension,
                    scope: vec!["general".to_string()],
                    priority: record.confidence,
                    confidence: record.confidence,
                    status,
                    evidence_refs: record.evidence_refs.clone(),
                    tensions: Vec::new(),
                    linked_record_ids: vec![record.id.clone()],
                    source: Some(source.to_string()),
                })?;
                if record.validity.last().is_some() {
                    item.validity = record.validity.clone();
                    self.write_constitution_file(&item)?;
                }
                created_constitution_items += 1;
            }

            if record_quotes_judged_response(record) {
                continue;
            }
            if let Some((stated_value, revealed_behavior)) = split_action_gap_claim(&record.content)
            {
                let key = action_gap_key(&stated_value, &revealed_behavior);
                if gap_keys.insert(key) {
                    self.create_action_gap(ActionGapCreate {
                        stated_value,
                        revealed_behavior,
                        driver_hypothesis: Some(
                            "Inferred from a contradiction-style user record".to_string(),
                        ),
                        somatic_taste_signal: None,
                        decision_risk:
                            "The user's endorsed intent may diverge from what they repeatedly do."
                                .to_string(),
                        evidence_refs: record.evidence_refs.clone(),
                        linked_record_ids: vec![record.id.clone()],
                        confidence: record.confidence,
                        status: ConstitutionStatus::Candidate,
                    })?;
                    created_action_gaps += 1;
                }
            }
        }

        let mut ids_by_text: HashMap<String, Vec<String>> = HashMap::new();
        for record in records.iter().filter(|record| !has_app_text(record)) {
            for text in copied_texts(&record.content) {
                ids_by_text.entry(text).or_default().push(record.id.clone());
            }
        }
        for mut item in self.list_constitution_items()? {
            let equal = ids_by_text.get(&normalize_key_text(&item.claim));
            if !hidden_ids.contains(&item.id)
                && link_equal_records(&mut item.linked_record_ids, equal)
            {
                self.write_constitution_file(&item)?;
            }
        }
        for mut gap in self.list_action_gaps()? {
            let equal = ids_by_text.get(&action_gap_key(&gap.stated_value, &gap.revealed_behavior));
            if !hidden_ids.contains(&gap.id)
                && link_equal_records(&mut gap.linked_record_ids, equal)
            {
                self.write_action_gap_file(&gap)?;
            }
        }

        for decision in decisions.iter().filter(|d| !hidden_ids.contains(&d.id)) {
            let Some((stated_value, revealed_behavior)) = decision_gap_claim(decision) else {
                continue;
            };
            let key = action_gap_key(&stated_value, &revealed_behavior);
            if gap_keys.insert(key) {
                self.create_action_gap(ActionGapCreate {
                    stated_value,
                    revealed_behavior,
                    driver_hypothesis: Some("Inferred from a decision where final action diverged from initial leaning.".to_string()),
                    somatic_taste_signal: decision.primitive_assessment.somatic_signal.clone(),
                    decision_risk: "Grafyn should check whether future similar decisions repeat this gap.".to_string(),
                    evidence_refs: self.decision_evidence_refs(&decision.id)?,
                    linked_record_ids: Vec::new(),
                    confidence: 0.68,
                    status: ConstitutionStatus::Candidate,
                })?;
                created_action_gaps += 1;
            }
        }

        for note in notes {
            if note_is_interview(note) {
                match extract_interview_note_evidence(note) {
                    InterviewExtraction::Unlabeled => {
                        skipped_domain_claims += 1;
                    }
                    InterviewExtraction::Labeled {
                        interviewer_turns,
                        interviewee_turns,
                    } => {
                        for turn in interviewer_turns {
                            if let Some((dimension, claim)) =
                                constitution_claim_from_interviewer_turn(&turn.content)
                            {
                                let key = constitution_key(&dimension, &claim);
                                if !is_closed_text(&claim) && item_keys.insert(key) {
                                    self.create_constitution_item(ConstitutionItemCreate {
                                        claim,
                                        dimension,
                                        scope: vec!["interview".to_string()],
                                        priority: 0.62,
                                        confidence: 0.62,
                                        status: ConstitutionStatus::Candidate,
                                        evidence_refs: vec![note_evidence_ref(
                                            note,
                                            "interview-question",
                                            "Interviewer question",
                                            Some("user"),
                                            &turn.content,
                                        )],
                                        tensions: Vec::new(),
                                        linked_record_ids: Vec::new(),
                                        source: Some("interview_behavior_inference".to_string()),
                                    })?;
                                    created_constitution_items += 1;
                                    review_candidate_items += 1;
                                }
                            }
                        }
                        for turn in interviewee_turns {
                            if !looks_like_research_finding(&turn.content) {
                                skipped_domain_claims += 1;
                                continue;
                            }
                            if self.create_interview_research_record(note, &turn.content)? {
                                extracted_research_findings += 1;
                            }
                        }
                    }
                }
                continue;
            }

            if let Some((dimension, claim)) = constitution_claim_from_note(note) {
                let key = constitution_key(&dimension, &claim);
                if !reviewed_source_ids.contains(&note.id)
                    && !is_closed_text(&claim)
                    && item_keys.insert(key)
                {
                    self.create_constitution_item(ConstitutionItemCreate {
                        claim,
                        dimension,
                        scope: vec!["note".to_string()],
                        priority: 0.58,
                        confidence: 0.58,
                        status: ConstitutionStatus::Candidate,
                        evidence_refs: vec![note_evidence_ref(
                            note,
                            "note",
                            "Vault note",
                            Some("user"),
                            &canvas_block::without_markers(&note.content),
                        )],
                        tensions: Vec::new(),
                        linked_record_ids: Vec::new(),
                        source: Some("note_inference".to_string()),
                    })?;
                    created_constitution_items += 1;
                    review_candidate_items += 1;
                }
            } else {
                skipped_domain_claims += 1;
            }
        }

        let summary = ConstitutionInferenceSummary {
            scanned_records: records.len(),
            scanned_decisions: decisions.len(),
            created_constitution_items,
            created_action_gaps,
            scanned_behavior_events,
            scanned_notes: notes.len(),
            scanned_interviews: notes.iter().filter(|note| note_is_interview(note)).count(),
            auto_active_items,
            review_candidate_items,
            skipped_domain_claims,
            extracted_research_findings,
            pruned_stale_constitution_items,
            pruned_stale_records,
            generated_at: Utc::now(),
        };
        self.append_trace_event(
            "constitution-inference",
            TraceEventType::ConstitutionInferenceRun,
            serde_json::to_value(&summary)?,
        )?;
        Ok(summary)
    }

    fn create_interview_research_record(&mut self, note: &Note, content: &str) -> Result<bool> {
        self.ensure_record_cache()?;
        let finding = format!("Interview finding: {}", excerpt(content.trim()));
        let existing = self.record_cache.values().any(|record| {
            record.kind == UserRecordKind::Fact
                && record.content == finding
                && record.metadata.get("source_type").and_then(Value::as_str)
                    == Some("interview_answer")
        });
        if existing {
            return Ok(false);
        }

        self.create_user_record(UserRecordCreate {
            kind: UserRecordKind::Fact,
            content: finding,
            evidence_refs: vec![note_evidence_ref(
                note,
                "interview-answer",
                "Interviewee answer",
                Some("interviewee"),
                content,
            )],
            confidence: 0.66,
            origin: RecordOrigin::Inferred,
            promotion_state: Some(PromotionState::Candidate),
            valid_from: None,
            valid_until: None,
            links: Vec::new(),
            metadata: HashMap::from([
                ("source_type".to_string(), json!("interview_answer")),
                ("source_note_id".to_string(), json!(note.id.clone())),
            ]),
        })?;
        Ok(true)
    }

    fn prune_stale_note_records(&mut self, current_note_ids: &HashSet<String>) -> Result<usize> {
        self.ensure_record_cache()?;
        let stale_ids = self
            .record_cache
            .values()
            .filter(|record| {
                record.promotion_state == PromotionState::Candidate
                    && record_is_vault_derived(record)
                    && !last_promotion_was_manual(record)
                    && record.validity.last().is_none()
            })
            .filter(|record| {
                record
                    .metadata
                    .get("source_note_id")
                    .and_then(Value::as_str)
                    .is_some_and(|source_note_id| !current_note_ids.contains(source_note_id))
            })
            .map(|record| record.id.clone())
            .collect::<Vec<_>>();

        for id in &stale_ids {
            self.record_cache.remove(id);
            let path = self.records_path.join(format!("{}.json", id));
            if path.exists() {
                std::fs::remove_file(&path).with_context(|| {
                    format!("Failed to remove stale Twin record: {}", path.display())
                })?;
            }
        }

        Ok(stale_ids.len())
    }

    fn prune_stale_note_constitution_items(
        &self,
        current_note_ids: &HashSet<String>,
    ) -> Result<usize> {
        let stale_items = self
            .list_constitution_items()?
            .into_iter()
            .filter(|item| {
                item.status == ConstitutionStatus::Candidate
                    && constitution_item_is_vault_derived(item)
                    && item.validity.last().is_none()
            })
            .filter(|item| {
                item.evidence_refs
                    .iter()
                    .filter_map(|evidence| evidence.source_id.as_deref())
                    .any(|source_id| !current_note_ids.contains(source_id))
            })
            .collect::<Vec<_>>();

        for item in &stale_items {
            let path = self.constitution_path.join(format!("{}.json", item.id));
            if path.exists() {
                std::fs::remove_file(&path).with_context(|| {
                    format!(
                        "Failed to remove stale Constitution item: {}",
                        path.display()
                    )
                })?;
            }
        }

        Ok(stale_items.len())
    }

    /// Everything whose text must not leave the machine or reach a model: Private and NoTrain
    /// records, items and gaps, every record or decision such an item or gap has its text
    /// from, every other statement with a private text, and records whose file is damaged,
    /// because their state is unknown. Dates do not matter: an ended private statement hides
    /// what it hid.
    pub(super) fn private_ids(
        &mut self,
        items: &[ConstitutionItem],
        gaps: &[ActionGap],
    ) -> Result<PrivateIds> {
        self.ensure_record_cache()?;
        let damaged_ids = self.damaged_record_ids()?;
        // The text of a damaged record is known only from the items and gaps made from it.
        let is_private = |status: &ConstitutionStatus, linked_record_ids: &[String]| {
            constitution_status_is_private(status)
                || linked_record_ids.iter().any(|id| damaged_ids.contains(id))
        };
        // Links alone are not enough: items and gaps from before equal records were linked
        // name only the first one, and a newer record is linked at the next inference.
        let mut texts = HashSet::new();
        let mut user_texts = HashSet::new();
        // What the user typed in private statements, also as a note or a reason.
        let mut written_texts = Vec::new();
        // Texts that the app made from a click, also as the claim of an item. The question or the
        // side in it can be in many other clicks.
        let mut pick_texts = HashSet::new();
        let mut ids = damaged_ids.clone();
        let cases = self.case_privacy()?;
        ids.extend(cases.ids().cloned());
        // The logs of the chats with a case or a verdict: both can be about answers that repeat
        // something private.
        let has_private = !ids.is_empty()
            || self.record_cache.values().any(is_private_record)
            || items
                .iter()
                .any(|i| is_private(&i.status, &i.linked_record_ids))
            || gaps
                .iter()
                .any(|g| is_private(&g.status, &g.linked_record_ids));
        let verdicts = self.record_cache.values();
        let verdicts = verdicts.filter(|record| debate_id(record).is_some());
        let verdict_chats = verdicts.flat_map(|record| &record.evidence_refs);
        let verdict_chats = verdict_chats.map(|evidence| &evidence.session_id);
        let chats = verdict_chats.chain(cases.session_ids());
        let chats = chats.filter(|_| has_private).cloned();
        let chats = chats.collect::<HashSet<_>>();
        let mut traces = Vec::new();
        // While a log cannot be read, such as a locked one, the cases and verdicts of its chat
        // count as private. The other chats go on.
        let mut unread_chats = HashSet::new();
        for session_id in chats {
            match self.session_trace(&session_id) {
                Ok(trace) => traces.push(trace),
                Err(error) => {
                    log::error!("Hiding the cases and verdicts of a chat: {error:#}");
                    unread_chats.insert(session_id);
                }
            }
        }
        user_texts.extend(cases.private_texts().map(normalize_key_text));
        for record in self.record_cache.values() {
            if is_from_pick(record) {
                pick_texts.insert(record.content.trim());
            }
            if is_private_record(record) {
                ids.insert(record.id.clone());
                texts.extend(copied_texts(&record.content));
                if !has_app_text(record) {
                    user_texts.extend(copied_texts(&record.content));
                }
            }
        }
        for item in items {
            if is_private(&item.status, &item.linked_record_ids) {
                written_texts.push(item.claim.as_str());
                written_texts.extend(change_reasons(&item.validity));
                user_texts.extend(copied_texts(&item.claim));
                ids.insert(item.id.clone());
                ids.extend(item.linked_record_ids.iter().cloned());
            }
        }
        let mut private_gaps = Vec::new();
        for gap in gaps {
            if is_private(&gap.status, &gap.linked_record_ids) {
                written_texts.extend([gap.stated_value.as_str(), &gap.revealed_behavior]);
                user_texts.insert(action_gap_key(&gap.stated_value, &gap.revealed_behavior));
                let stated = without_note_prefix(&gap.stated_value);
                if stated != gap.stated_value {
                    user_texts.insert(action_gap_key(stated, &gap.revealed_behavior));
                }
                ids.insert(gap.id.clone());
                ids.extend(gap.linked_record_ids.iter().cloned());
                private_gaps.push(gap);
            }
        }
        // Also when only the item made from a record is private: the item lacks the typed note, and
        // what follows a judged answer can repeat it.
        let records = self.record_cache.values();
        let private_records = records.filter(|record| ids.contains(&record.id));
        written_texts.extend(private_records.clone().flat_map(typed_texts));
        let private_picks = private_records.filter(|record| is_from_pick(record));
        let judged = private_picks.flat_map(|record| judged_ids(record, &traces));
        let judged = judged.collect::<Vec<_>>();
        ids.extend(judged);
        texts.extend(user_texts.iter().cloned());
        if !user_texts.is_empty() {
            // Every ranking with the same order has the same text, and each is its own event.
            let records = self.record_cache.values().filter(|r| !is_ranking(r));
            let records = records.map(|record| (&record.id, &record.content));
            let statements = records.chain(items.iter().map(|item| (&item.id, &item.claim)));
            let copies = statements.filter(|(_, text)| is_copy_of_any(text, &user_texts));
            ids.extend(copies.map(|(id, _)| id.clone()));
        }
        let records = self.record_cache.values();
        let records = records.map(|record| (&record.id, saved_texts(record)));
        let items_and_gaps = items
            .iter()
            .map(|item| (&item.id, vec![item.claim.as_str()]))
            .chain(gaps.iter().map(|gap| {
                let texts = vec![gap.stated_value.as_str(), &gap.revealed_behavior];
                (&gap.id, texts)
            }));
        let mut case_copies = records
            .chain(items_and_gaps)
            .filter(|(_, texts)| cases.words_are_in_any(texts))
            .map(|(id, _)| id.clone())
            .collect::<HashSet<_>>();
        let unread_verdicts = self.record_cache.values().filter(|record| {
            let mut evidence_refs = record.evidence_refs.iter();
            debate_id(record).is_some()
                && evidence_refs.any(|evidence| unread_chats.contains(&evidence.session_id))
        });
        case_copies.extend(unread_verdicts.map(|record| record.id.clone()));
        case_copies.extend(cases.ids_of_chats(&unread_chats).cloned());
        ids.extend(case_copies.iter().cloned());
        let decisions = if has_private {
            self.list_decision_episodes()?
        } else {
            Vec::new()
        };
        let decision_copies = decisions.iter().filter(|decision| {
            let mut texts = decision_texts(decision);
            texts.any(|text| cases.words_are_in(text) || is_copy_of_any(text, &user_texts))
        });
        ids.extend(decision_copies.map(|decision| decision.id.clone()));
        let in_case =
            |decision: &&DecisionEpisode| decision_texts(decision).any(|t| cases.words_are_in(t));
        let decisions_in_case = decisions.iter().filter(in_case);
        case_copies.extend(decisions_in_case.map(|decision| decision.id.clone()));
        for gap in private_gaps {
            let gap_key = action_gap_key(&gap.stated_value, &gap.revealed_behavior);
            let cited_ids = cited_decision_ids(gap).cloned().collect::<HashSet<_>>();
            let questions = decisions
                .iter()
                .filter(|decision| cited_ids.contains(&decision.id))
                .map(|decision| normalize_key_text(&decision.decision))
                .collect::<HashSet<_>>();
            // A gap names one of the decisions it stands for. "Yes" then "No" fits many others,
            // so with so few words only those that repeat its question are copies.
            let is_copy = |decision: &&DecisionEpisode| {
                let Some((stated, revealed)) = decision_gap_claim(decision) else {
                    return false;
                };
                let options = [&decision.initial_leaning, &decision.chosen_option];
                let options = options.map(|option| option.as_deref().unwrap_or_default());
                action_gap_key(&stated, &revealed) == gap_key
                    && (questions.is_empty()
                        || questions.contains(&normalize_key_text(&decision.decision))
                        || count_terms(&options.join(" ")) >= 3)
            };
            let copies = decisions.iter().filter(is_copy);
            ids.extend(copies.map(|decision| decision.id.clone()));
            ids.extend(cited_ids);
        }

        let copies = linked_ids(items, gaps)
            .filter(|(_, linked_ids)| linked_ids.iter().any(|id| ids.contains(*id)))
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        // Hidden only through records or decisions that only a private case hides.
        let linked_case_copies = linked_ids(items, gaps)
            .filter(|(id, linked_ids)| {
                let mut hidden = linked_ids.iter().filter(|id| ids.contains(**id));
                !ids.contains(*id) && hidden.all(|id| case_copies.contains(*id))
            })
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        case_copies.extend(linked_case_copies);
        ids.extend(copies);
        let typed_texts = written_texts
            .iter()
            .filter(|text| !pick_texts.contains(text.trim()));
        let typed_words = typed_texts.map(|text| Words::new(text)).collect();
        let case_event_ids = cases.hide_cases(written_texts.into_iter(), &mut ids);
        let private = PrivateIds {
            ids,
            texts,
            user_texts,
            cases,
            typed_words,
            case_copies,
            case_event_ids,
        };
        self.hide_followers(private, &traces, items, gaps)
    }

    /// Adds what may repeat something private without its words: the cases and verdicts about
    /// answers that follow it, and what was made from these verdicts.
    fn hide_followers(
        &self,
        mut private: PrivateIds,
        traces: &[SessionTrace],
        items: &[ConstitutionItem],
        gaps: &[ActionGap],
    ) -> Result<PrivateIds> {
        let events = traces.iter().flat_map(|trace| &trace.events);
        let private_prompts = events
            .filter(|event| {
                let prompt = event.payload["prompt"].as_str();
                // "What do you think?" is asked in many chats.
                prompt
                    .is_some_and(|prompt| private.words_are_in(prompt) && count_terms(prompt) >= 3)
            })
            .flat_map(|event| ["tile_id", "debate_id"].map(|key| event.payload[key].as_str()))
            .flatten()
            .map(str::to_string)
            .collect::<Vec<_>>();
        private.ids.extend(private_prompts);
        let sources = prompt_sources(traces, |_| false);
        loop {
            private.cases.hide_followers(&mut private.ids);
            let ids = &private.ids;
            // When only unknown sources are left, the record stays, and the export replaces its
            // text.
            let quotes_private = |record: &&UserRecord| {
                let sources = debate_id(record).and_then(|id| sources.get(id));
                sources.is_some_and(|sources| !sources.is_disjoint(ids))
            };
            let verdicts = self.record_cache.values().filter(quotes_private);
            let verdicts = verdicts.map(|record| &record.id).collect::<HashSet<_>>();
            let copies = linked_ids(items, gaps)
                .filter(|(_, linked_ids)| linked_ids.iter().any(|id| verdicts.contains(*id)))
                .map(|(id, _)| id);
            let added = verdicts.iter().copied().chain(copies);
            let added = added.filter(|id| !ids.contains(*id)).cloned();
            let added = added.collect::<Vec<_>>();
            if added.is_empty() {
                return Ok(private);
            }
            // They count again when the mark is lifted, so nothing makes them a second time.
            private.case_copies.extend(added.iter().cloned());
            private.ids.extend(added);
        }
    }

    /// The private ids plus the Rejected records, the items and gaps copied from nothing else,
    /// and the copies of retired records: the twin must not see these.
    pub(super) fn hidden_ids(
        &self,
        private: &PrivateIds,
        items: &[ConstitutionItem],
        gaps: &[ActionGap],
    ) -> HashSet<String> {
        let mut ids = self.rejected_ids(items, gaps);
        ids.extend(private.ids.iter().cloned());
        ids
    }

    /// The hidden ids that a new statement with the same text does not continue. What only a
    /// private case hides counts again when that mark is lifted, so it gets no second copy.
    pub(super) fn unused_ids(
        &self,
        private: &PrivateIds,
        items: &[ConstitutionItem],
        gaps: &[ActionGap],
    ) -> HashSet<String> {
        let mut ids = self.rejected_ids(items, gaps);
        ids.extend(private.ids.difference(&private.case_copies).cloned());
        ids
    }

    fn rejected_ids(&self, items: &[ConstitutionItem], gaps: &[ActionGap]) -> HashSet<String> {
        let rejected = self
            .record_cache
            .values()
            .filter(|record| record.promotion_state == PromotionState::Rejected)
            .map(|record| record.id.clone())
            .collect::<HashSet<_>>();
        let mut ids = linked_ids(items, gaps)
            .filter(|(_, linked_ids)| {
                !linked_ids.is_empty() && linked_ids.iter().all(|id| rejected.contains(*id))
            })
            .map(|(id, _)| id.clone())
            .collect::<HashSet<_>>();
        ids.extend(rejected);
        let retired_copies = items.iter().filter(|item| self.is_retired_copy(item));
        ids.extend(retired_copies.map(|item| item.id.clone()));
        ids
    }

    /// What one twin prompt can hold, from a single read of the items and gaps.
    pub fn select_twin_context(
        &mut self,
        record_query: &str,
        query: &str,
        target: PromptTarget<'_>,
        max_cases: usize,
    ) -> Result<TwinContext> {
        let items = self.list_constitution_items()?;
        let gaps = self.list_action_gaps()?;
        let private = self.private_ids(&items, &gaps)?;
        let mut hidden_ids = self.hidden_ids(&private, &items, &gaps);
        let changes = self.select_belief_changes(&items, &hidden_ids, &private, query);
        self.hide_what_is_not_current(&items, &gaps, &mut hidden_ids);
        let (approved, candidates) = self.select_context_records(record_query, &hidden_ids);
        let (items, gaps) =
            select_constitution_context(items, gaps, &hidden_ids, query, target.episode_id);
        let cases = self.select_decision_cases(query, target, max_cases, &hidden_ids)?;
        Ok((approved, candidates, items, gaps, cases, changes))
    }

    /// Adds what is not true now, and the items and gaps copied from nothing else. Kept apart
    /// from the other hidden ids because an ended statement may still be shown as the past.
    fn hide_what_is_not_current(
        &self,
        items: &[ConstitutionItem],
        gaps: &[ActionGap],
        hidden_ids: &mut HashSet<String>,
    ) {
        let now = Utc::now();
        let records = self.record_cache.values();
        let records = records.map(|record| (&record.id, &record.validity));
        let statements = records.chain(items.iter().map(|item| (&item.id, &item.validity)));
        hidden_ids.extend(
            statements
                .filter(|(_, validity)| !validity.is_current(now))
                .map(|(id, _)| id.clone()),
        );
        let copies = linked_ids(items, gaps)
            .filter(|(_, ids)| !ids.is_empty() && ids.iter().all(|id| hidden_ids.contains(*id)))
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        hidden_ids.extend(copies);
    }

    pub(super) fn constitution_file_path(&self, item_id: &str) -> PathBuf {
        self.constitution_path.join(format!("{}.json", item_id))
    }

    pub(super) fn action_gap_file_path(&self, gap_id: &str) -> PathBuf {
        self.action_gaps_path.join(format!("{}.json", gap_id))
    }

    pub(super) fn read_constitution_file(&self, path: &Path) -> Result<ConstitutionItem> {
        let content = std::fs::read_to_string(path)
            .with_context(|| format!("Failed to read constitution file: {}", path.display()))?;
        serde_json::from_str(&content)
            .with_context(|| format!("Failed to parse constitution file: {}", path.display()))
    }

    pub(super) fn read_action_gap_file(&self, path: &Path) -> Result<ActionGap> {
        let content = std::fs::read_to_string(path)
            .with_context(|| format!("Failed to read action gap file: {}", path.display()))?;
        serde_json::from_str(&content)
            .with_context(|| format!("Failed to parse action gap file: {}", path.display()))
    }

    pub(super) fn write_constitution_file(&self, item: &ConstitutionItem) -> Result<()> {
        let path = self.constitution_file_path(&item.id);
        self.write_pretty_json(&path, item)
    }

    fn write_action_gap_file(&self, gap: &ActionGap) -> Result<()> {
        let path = self.action_gap_file_path(&gap.id);
        self.write_pretty_json(&path, gap)
    }

    /// Ends the principles seeded from lines the user has taken out of the setup form. When they
    /// stopped being true is not known.
    fn end_dropped_setup_items(
        &self,
        previous: &HashSet<String>,
        setup: &ConstitutionSetup,
    ) -> Result<()> {
        let kept = constitution_setup_keys(setup);
        let now = Utc::now();
        for mut item in self.list_constitution_items()? {
            let key = constitution_key(&item.dimension, &item.claim);
            if item.source.as_deref() == Some("guided_setup")
                && constitution_context_allowed(&item.status)
                && previous.contains(&key)
                && !kept.contains(&key)
                // A planned end stays as the user set it.
                && !item.validity.has_end()
            {
                item.updated_at = now;
                item.validity.apply(ValidityChange {
                    recorded_at: now,
                    valid_from: item.validity.valid_from,
                    valid_until: None,
                    ended: true,
                    replaced_by: None,
                    why: None,
                    removed_from_setup: true,
                });
                self.write_constitution_file(&item)?;
            }
        }
        Ok(())
    }

    /// The statements that replaced another one, with the records behind them.
    fn replacement_ids(&self, items: &[ConstitutionItem]) -> HashSet<String> {
        let records = self.record_cache.values();
        let mut ids = records
            .map(|record| &record.validity)
            .chain(items.iter().map(|item| &item.validity))
            .flat_map(|validity| &validity.validity_history)
            .filter_map(|change| change.replaced_by.clone())
            .collect::<HashSet<_>>();
        let replacements = items.iter().filter(|item| ids.contains(&item.id));
        let linked = replacements.flat_map(|item| item.linked_record_ids.clone());
        ids.extend(linked.collect::<Vec<_>>());
        ids
    }

    fn seed_constitution_setup_items(
        &mut self,
        previous: &HashSet<String>,
        setup: &ConstitutionSetup,
        evidence_ref: EvidenceRef,
    ) -> Result<()> {
        let items = self.list_constitution_items()?;
        let gaps = self.list_action_gaps()?;
        let private = self.private_ids(&items, &gaps)?;
        let hidden_ids = self.hidden_ids(&private, &items, &gaps);
        let unused_ids = self.unused_ids(&private, &items, &gaps);
        // A line for something that has an end means the user says it is true again. Closing
        // does not undo a review: what is private or rejected still keeps its line out.
        let mut created_keys = items
            .iter()
            .filter(|item| blocks_same_text(&item.status, &item.id, &unused_ids))
            .filter(|item| !constitution_context_allowed(&item.status) || !item.validity.has_end())
            .map(|item| constitution_key(&item.dimension, &item.claim))
            .collect::<HashSet<_>>();
        let replacement_ids = self.replacement_ids(&items);

        for (dimension, entries) in constitution_setup_groups(setup) {
            for entry in entries.iter().filter(|entry| !entry.trim().is_empty()) {
                let claim = entry.trim().to_string();
                let key = constitution_key(dimension, &claim);
                let text = normalize_key_text(&claim);
                // The line of a replacement is in Setup already. Once the user rejects that,
                // saving the line unchanged does not bring it back, unless they confirmed the
                // same text elsewhere. A Candidate is only the app's guess.
                let mut linked_record_ids = Vec::new();
                if previous.contains(&key) {
                    let (mut is_closed, mut is_confirmed) = (false, false);
                    for item in &items {
                        if normalize_key_text(&item.claim) != text {
                            continue;
                        }
                        if !constitution_context_allowed(&item.status) {
                            is_closed |= replacement_ids.contains(&item.id);
                        } else if item.status != ConstitutionStatus::Candidate {
                            is_confirmed |=
                                !hidden_ids.contains(&item.id) && !item.validity.has_end();
                        }
                    }
                    for record in self.record_cache.values() {
                        if !replacement_ids.contains(&record.id)
                            || normalize_key_text(&record.content) != text
                        {
                            continue;
                        }
                        if hidden_ids.contains(&record.id) {
                            is_closed = true;
                        } else if !record.validity.has_end() {
                            linked_record_ids.push(record.id.clone());
                        }
                    }
                    if is_closed && !is_confirmed {
                        continue;
                    }
                }
                if is_copy_of_any(&claim, &private.user_texts) || !created_keys.insert(key) {
                    continue;
                }
                // The same belief can be in another dimension already, for example picked as a
                // replacement from a planned day on. Then the line starts on that day too.
                let dated_item = items.iter().find(|item| {
                    normalize_key_text(&item.claim) == text
                        && constitution_context_allowed(&item.status)
                        && !hidden_ids.contains(&item.id)
                        && item.validity.last().is_some()
                        && !item.validity.has_end()
                });
                let dated_record = self.record_cache.values().find(|record| {
                    normalize_key_text(&record.content) == text
                        && constitution_allows_record(record)
                        && !hidden_ids.contains(&record.id)
                        && record.validity.last().is_some()
                        && !record.validity.has_end()
                });
                let dated_copy = dated_item
                    .map(|item| item.validity.clone())
                    .or_else(|| dated_record.map(|record| record.validity.clone()));
                let mut item = self.create_constitution_item(ConstitutionItemCreate {
                    claim,
                    dimension: dimension.to_string(),
                    scope: vec!["setup".to_string()],
                    priority: 0.9,
                    confidence: 0.9,
                    status: ConstitutionStatus::Active,
                    evidence_refs: vec![evidence_ref.clone()],
                    tensions: Vec::new(),
                    linked_record_ids,
                    source: Some("guided_setup".to_string()),
                })?;
                if let Some(validity) = dated_copy {
                    item.validity = validity;
                    self.write_constitution_file(&item)?;
                }
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests;
