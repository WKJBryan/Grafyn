//! Learned cases: past choices with the user's own reason, kept apart from the decisions of the
//! Decision Mirror. Nothing here counts for the twin before the user approves it.

use super::export::prompt_sources;
use super::private_text::Words;
use super::shared::load_or_quarantine;
use super::TwinStore;
use crate::models::twin::{CaseQuote, LearnedCase, PromotionState, RecordedChoice};
use anyhow::{Context, Result};
use chrono::Utc;
use serde_json::Value;
use std::collections::HashSet;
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

/// Every text anywhere in these values.
pub(super) fn texts_in<'a>(values: impl IntoIterator<Item = &'a Value>) -> Vec<&'a str> {
    let mut values = values.into_iter().collect::<Vec<_>>();
    let mut texts = Vec::new();
    while let Some(value) = values.pop() {
        match value {
            Value::String(text) => texts.push(text.as_str()),
            Value::Array(items) => values.extend(items),
            Value::Object(fields) => values.extend(fields.values()),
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
    /// What the user marked: the words of every quote of a private case.
    private_words: Vec<Words>,
}

impl CasePrivacy {
    pub(super) fn ids(&self) -> impl Iterator<Item = &String> {
        let private = self.cases.iter().filter(|case| is_private(case));
        private.map(|case| &case.id).chain(&self.damaged_ids)
    }

    pub(super) fn private_texts(&self) -> impl Iterator<Item = &str> {
        let private = self.cases.iter().filter(|case| is_private(case));
        private.flat_map(case_texts)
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
                return event_ids;
            }
            ids.extend(hidden);
        }
    }
}

impl TwinStore {
    /// Saves what the user clicked, with the reason they typed, for them to review.
    pub fn record_choice(&mut self, choice: RecordedChoice) -> Result<LearnedCase> {
        let trace = self.session_trace(&choice.session_id)?;
        let sources = prompt_sources(std::slice::from_ref(&trace));
        // One answer with unknown sources makes them unknown for the case.
        let context_refs = choice
            .tile_ids
            .iter()
            .map(|tile_id| sources.get(tile_id).cloned().flatten())
            .collect::<Option<Vec<_>>>()
            .map(|sources| {
                let ids = sources.into_iter().flatten().collect::<HashSet<_>>();
                let mut ids = ids.into_iter().collect::<Vec<_>>();
                ids.sort();
                ids
            });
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
                speaker: None,
            }],
            decided_at: choice.event.created_at,
            session_id: choice.session_id,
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
    pub fn drop_unreviewed_cases(&mut self, session_id: &str) -> Result<()> {
        for case in self.list_cases() {
            if case.session_id == session_id && case.state == PromotionState::Candidate {
                let path = self.case_file_path(&case.id);
                std::fs::remove_file(&path)
                    .with_context(|| format!("Failed to remove {}", path.display()))?;
            }
        }
        Ok(())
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
            private_words: private.flat_map(case_texts).map(Words::new).collect(),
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
