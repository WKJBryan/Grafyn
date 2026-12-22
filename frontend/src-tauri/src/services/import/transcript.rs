use crate::models::import::{ConversationMetadata, ParsedConversation, ParsedMessage};
use chrono::Utc;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

struct TranscriptTurn {
    role: &'static str,
    speaker: Option<String>,
    content: String,
}

/// Returns `None` when the text is not a labeled transcript.
pub fn parse(content: &str) -> Option<ParsedConversation> {
    let turns = parse_turns(content);
    if !is_transcript(&turns) {
        return None;
    }
    let messages = turns
        .into_iter()
        .enumerate()
        .map(|(index, turn)| ParsedMessage {
            index,
            role: turn.role.to_string(),
            content: turn.content,
            timestamp: None,
            model: turn.speaker,
        })
        .collect::<Vec<_>>();
    let title = infer_title(content).unwrap_or_else(|| "Interview Transcript".to_string());
    let id = stable_transcript_id(content);
    let message_count = messages.len();

    Some(ParsedConversation {
        id,
        title,
        platform: "interview".to_string(),
        messages,
        metadata: ConversationMetadata {
            platform: "interview".to_string(),
            created_at: None,
            updated_at: Some(Utc::now()),
            message_count,
            model_info: vec!["labeled transcript".to_string()],
        },
        suggested_tags: vec!["interview".to_string(), "evidence".to_string()],
    })
}

/// "User:" and "Customer:" also open lines in ordinary documents, so those
/// labels need a named interviewer or two full exchanges beside them.
fn is_transcript(turns: &[TranscriptTurn]) -> bool {
    let has_interviewee = turns.iter().any(|turn| turn.role == "interviewee");
    let has_named_interviewer = turns.iter().any(|turn| {
        turn.role == "user"
            && turn.speaker.as_deref().is_some_and(|speaker| {
                !speaker.eq_ignore_ascii_case("user") && !speaker.eq_ignore_ascii_case("me")
            })
    });
    let exchanges = turns
        .windows(2)
        .filter(|pair| pair[0].role == "user" && pair[1].role == "interviewee")
        .count();
    has_interviewee && (has_named_interviewer || exchanges >= 2)
}

/// Text before the first speaker label becomes a leading "system" turn.
fn parse_turns(content: &str) -> Vec<TranscriptTurn> {
    let mut turns = Vec::new();
    let mut current = TranscriptTurn {
        role: "system",
        speaker: None,
        content: String::new(),
    };

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if let Some((speaker, body)) = split_speaker_line(line) {
            turns.push(std::mem::replace(
                &mut current,
                TranscriptTurn {
                    role: role_for_speaker(speaker),
                    speaker: Some(speaker.to_string()),
                    content: body.trim().to_string(),
                },
            ));
            continue;
        }

        let text = &mut current.content;
        if line.is_empty() {
            if !text.is_empty() {
                text.push('\n');
            }
            continue;
        }
        if !text.is_empty() && !text.ends_with('\n') {
            text.push(if current.role == "system" { '\n' } else { ' ' });
        }
        text.push_str(line);
    }
    turns.push(current);

    turns.retain_mut(|turn| {
        turn.content.truncate(turn.content.trim_end().len());
        !turn.content.is_empty()
    });
    turns
}

fn split_speaker_line(line: &str) -> Option<(&str, &str)> {
    let (speaker, body) = line.split_once(':')?;
    let speaker = speaker.trim();
    if speaker.len() > 40 || speaker.split_whitespace().count() > 4 {
        return None;
    }
    let normalized = speaker.to_lowercase();
    let known = matches!(
        normalized.as_str(),
        "interviewer"
            | "interview"
            | "researcher"
            | "moderator"
            | "facilitator"
            | "me"
            | "user"
            | "participant"
            | "interviewee"
            | "respondent"
            | "customer"
            | "student"
            | "teacher"
            | "expert"
    );
    if known {
        Some((speaker, body))
    } else {
        None
    }
}

fn role_for_speaker(speaker: &str) -> &'static str {
    match speaker.to_lowercase().as_str() {
        "interviewer" | "interview" | "researcher" | "moderator" | "facilitator" | "me"
        | "user" => "user",
        _ => "interviewee",
    }
}

fn infer_title(content: &str) -> Option<String> {
    content.lines().find_map(|line| {
        let title = line.trim().trim_start_matches('#').trim();
        if title.is_empty() || title.contains(':') {
            None
        } else {
            Some(title.chars().take(80).collect())
        }
    })
}

fn stable_transcript_id(content: &str) -> String {
    let mut hasher = DefaultHasher::new();
    content.hash(&mut hasher);
    format!("interview-{:016x}", hasher.finish())
}
