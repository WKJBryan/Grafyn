//! Learned cases: past choices with the user's own reason, kept apart from the decisions of the
//! Decision Mirror. Nothing here counts for the twin before the user approves it.

use super::export::{prompt_sources, UNKNOWN_SOURCE};
use super::private_text::Words;
use super::shared::load_or_quarantine;
use super::TwinStore;
use crate::models::twin::{CaseQuote, LearnedCase, PromotionState, RecordedChoice};
use anyhow::{Context, Result};
use chrono::Utc;
use serde_json::Value;
use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;
use walkdir::WalkDir;

/// How the case was found, so that the external harness can tell the kinds apart.
const FOUND_BY_RECORDED_CHOICE: &str = "recorded-choice-v1";
/// The id names the event, so that a damaged file still tells which event may be private.
const RECORDED_CASE_PREFIX: &str = "case-";

pub(super) fn case_texts(case: &LearnedCase) -> impl Iterator<Item = &str> {
    [&case.situation, &case.options, &case.picked, &case.reasons]
        .into_iter()
        .flatten()
        .map(|quote| quote.text.as_str())
}

/// The question and the user's reasons. An option or a picked answer is a model's text or a side
/// the app wrote, which unrelated debates and answers can share.
fn private_case_texts(case: &LearnedCase) -> impl Iterator<Item = &str> {
    let quotes = case.situation.iter().chain(&case.reasons);
    quotes.map(|quote| quote.text.as_str())
}

/// Whether the app wrote the value: a private reason can name a model or say "Completed".
pub(super) fn is_app_field(key: &str) -> bool {
    key.ends_with("_id")
        || matches!(
            key,
            "feedback_type"
                | "kind"
                | "status"
                | "stop_reason"
                | "model_name"
                | "winner_model_name"
                | "from"
                | "to"
        )
}

/// Every text of a person or a model anywhere in these values.
pub(super) fn texts_in<'a>(values: impl IntoIterator<Item = &'a Value>) -> Vec<&'a str> {
    let mut values = values.into_iter().collect::<Vec<_>>();
    let mut texts = Vec::new();
    while let Some(value) = values.pop() {
        match value {
            Value::String(text) => texts.push(text.as_str()),
            Value::Array(items) => values.extend(items),
            Value::Object(fields) => {
                let fields = fields.iter().filter(|(key, _)| !is_app_field(key));
                values.extend(fields.map(|(_, value)| value));
            }
            _ => {}
        }
    }
    texts
}

fn is_private(case: &LearnedCase) -> bool {
    matches!(
        case.state,
        PromotionState::Private | PromotionState::NoTrain
    )
}

/// The cases as far as privacy needs them.
#[derive(Default)]
pub(super) struct CasePrivacy {
    cases: Vec<LearnedCase>,
    damaged_ids: HashSet<String>,
    /// The words of the question and the reasons of every private case.
    pub(super) private_words: Vec<Words>,
}

impl CasePrivacy {
    /// The chats with a case.
    pub(super) fn session_ids(&self) -> impl Iterator<Item = &String> {
        self.cases.iter().map(|case| &case.session_id)
    }

    pub(super) fn ids_of_chats<'a>(
        &'a self,
        session_ids: &'a HashSet<String>,
    ) -> impl Iterator<Item = &'a String> {
        let cases = self.cases.iter();
        cases
            .filter(|case| session_ids.contains(&case.session_id))
            .map(|case| &case.id)
    }

    /// The private and the damaged cases, and the tiles whose answers the private ones are about.
    pub(super) fn ids(&self) -> impl Iterator<Item = &String> {
        let private = self.cases.iter().filter(|case| is_private(case));
        private
            .flat_map(|case| std::iter::once(&case.id).chain(&case.tile_ids))
            .chain(&self.damaged_ids)
    }

    pub(super) fn private_texts(&self) -> impl Iterator<Item = &str> {
        let private = self.cases.iter().filter(|case| is_private(case));
        private.flat_map(private_case_texts)
    }

    /// Whether a text holds the words of a private case.
    pub(super) fn words_are_in(&self, text: &str) -> bool {
        if self.private_words.is_empty() {
            return false;
        }
        let text = Words::new(text);
        self.private_words.iter().any(|words| words.are_in(&text))
    }

    pub(super) fn words_are_in_any(&self, texts: &[&str]) -> bool {
        texts.iter().any(|text| self.words_are_in(text))
    }

    /// Adds the cases that hold the words of a private text, and those whose answers may repeat
    /// something private. Returns the events of the damaged, the marked and the first kind:
    /// they hold the same words. The other kind only holds a model's text, which the export
    /// removes from the event.
    pub(super) fn hide_cases<'a>(
        &self,
        statements: impl Iterator<Item = &'a str>,
        ids: &mut HashSet<String>,
    ) -> HashSet<String> {
        let statements = statements.map(Words::new).collect::<Vec<_>>();
        let mut event_ids = self
            .damaged_ids
            .iter()
            .filter_map(|id| id.strip_prefix(RECORDED_CASE_PREFIX))
            .map(str::to_string)
            .collect::<HashSet<_>>();
        for case in &self.cases {
            let holds_private_words = || {
                case_texts(case).map(Words::new).any(|text| {
                    let mut private = statements.iter().chain(&self.private_words);
                    private.any(|words| words.are_in(&text))
                })
            };
            if is_private(case) || holds_private_words() {
                ids.insert(case.id.clone());
                event_ids.insert(case.event_id.clone());
            }
        }
        event_ids
    }

    /// Adds the cases about answers that may repeat one of `ids`.
    pub(super) fn hide_followers(&self, ids: &mut HashSet<String>) {
        // An answer can come from a prompt that held another case, so repeat until none is added.
        loop {
            let hidden = self
                .cases
                .iter()
                .filter(|case| !ids.is_empty() && !ids.contains(&case.id))
                .filter(|case| match &case.context_refs {
                    Some(refs) => refs.iter().any(|id| ids.contains(id)),
                    None => true,
                })
                .map(|case| case.id.clone())
                .collect::<Vec<_>>();
            if hidden.is_empty() {
                return;
            }
            ids.extend(hidden);
        }
    }
}

impl TwinStore {
    /// Saves what the user clicked, with the reason they typed, for them to review.
    pub fn record_choice(&mut self, choice: RecordedChoice) -> Result<LearnedCase> {
        let trace = self.session_trace(&choice.session_id)?;
        let sources = prompt_sources(std::slice::from_ref(&trace), |_| false);
        let ids = choice
            .tile_ids
            .iter()
            .map(String::as_str)
            // A debate also has what the user typed to continue it.
            .chain(choice.event.payload["debate_id"].as_str())
            .map(|id| sources.get(id).cloned())
            .collect::<Option<Vec<_>>>();
        let ids = ids.map(|ids| ids.into_iter().flatten().collect::<BTreeSet<_>>());
        // One answer with unknown sources makes them unknown for the case.
        let context_refs = ids
            .filter(|ids| !ids.contains(UNKNOWN_SOURCE))
            .map(|ids| ids.into_iter().collect());
        let now = Utc::now();
        let case = LearnedCase {
            id: format!("{RECORDED_CASE_PREFIX}{}", choice.event.id),
            state: PromotionState::Candidate,
            pick: choice.pick,
            situation: choice.situation,
            options: choice.options,
            picked: choice.picked,
            reasons: vec![CaseQuote {
                text: choice.reason,
                ..Default::default()
            }],
            decided_at: choice.event.created_at,
            session_id: choice.session_id,
            tile_ids: choice.tile_ids,
            event_id: choice.event.id,
            local_only: choice.local_only,
            found_by: FOUND_BY_RECORDED_CHOICE.to_string(),
            context_refs,
            created_at: now,
            updated_at: now,
            reviewed_at: None,
        };
        self.write_case_file(&case)?;
        Ok(case)
    }

    pub(super) fn list_cases(&self) -> Vec<LearnedCase> {
        let entries = WalkDir::new(&self.cases_path).min_depth(1).max_depth(1);
        let mut cases = entries
            .into_iter()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
            .filter_map(|entry| load_or_quarantine::<LearnedCase>(entry.path(), "learned case"))
            .collect::<Vec<_>>();
        cases.sort_by(|a, b| b.decided_at.cmp(&a.decided_at).then(a.id.cmp(&b.id)));
        cases
    }

    /// Every case, and whether privacy keeps it out of prompts and the export.
    pub fn list_cases_for_review(&mut self) -> Result<Vec<(LearnedCase, bool)>> {
        let private =
            self.private_ids(&self.list_constitution_items()?, &self.list_action_gaps()?)?;
        let cases = self.list_cases().into_iter();
        Ok(cases
            .map(|case| {
                let is_hidden = private.ids.contains(&case.id);
                (case, is_hidden)
            })
            .collect())
    }

    pub fn review_case(&mut self, id: &str, state: PromotionState) -> Result<LearnedCase> {
        Self::validate_file_id(id)?;
        let path = self.case_file_path(id);
        let content = std::fs::read_to_string(&path)
            .with_context(|| format!("Failed to read learned case: {}", path.display()))?;
        let mut case: LearnedCase = serde_json::from_str(&content)
            .with_context(|| format!("Failed to parse learned case: {}", path.display()))?;
        if case.state != state {
            let now = Utc::now();
            case.updated_at = now;
            case.reviewed_at = (state != PromotionState::Candidate).then_some(now);
            case.state = state;
            self.write_case_file(&case)?;
        }
        Ok(case)
    }

    /// Removes the unreviewed cases of a deleted chat. The export then leaves their clicks out.
    /// One that cannot be removed does not keep the others.
    pub fn drop_unreviewed_cases(&mut self, session_id: &str) -> Result<()> {
        let mut result = Ok(());
        for case in self.list_cases() {
            if case.session_id == session_id && case.state == PromotionState::Candidate {
                let path = self.case_file_path(&case.id);
                if let Err(error) = std::fs::remove_file(&path) {
                    result =
                        Err(error).with_context(|| format!("Failed to remove {}", path.display()));
                }
            }
        }
        result
    }

    pub(super) fn case_privacy(&self) -> Result<CasePrivacy> {
        let cases = self.list_cases();
        let known = cases
            .iter()
            .map(|case| case.id.as_str())
            .collect::<HashSet<_>>();
        let damaged_ids = Self::damaged_ids(&self.cases_path, |id| known.contains(id))?;
        let private = cases.iter().filter(|case| is_private(case));
        Ok(CasePrivacy {
            private_words: private
                .flat_map(private_case_texts)
                .map(Words::new)
                .collect(),
            damaged_ids,
            cases,
        })
    }

    fn case_file_path(&self, id: &str) -> PathBuf {
        self.cases_path.join(format!("{id}.json"))
    }

    fn write_case_file(&self, case: &LearnedCase) -> Result<()> {
        self.write_pretty_json(&self.case_file_path(&case.id), case)
    }
}

#[cfg(test)]
mod tests;
