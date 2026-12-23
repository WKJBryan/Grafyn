use super::super::cases::case_texts;
use super::super::shared::shared_terms;
use super::super::TwinStore;
use crate::models::twin::{DecisionEpisode, PastCase, PromotionState, PromptTarget};
use anyhow::Result;
use std::cmp::Reverse;
use std::collections::HashSet;

fn decision_case_relevance(episode: &DecisionEpisode, query: &str) -> usize {
    let mut haystack = episode.decision.clone();
    haystack.push(' ');
    haystack.push_str(&episode.options.join(" "));
    for text in [
        episode.chosen_option.as_deref(),
        episode.choice_reason.as_deref(),
        episode.initial_leaning.as_deref(),
        episode.lesson.as_deref(),
        episode.outcome.as_deref(),
        episode.correction_note.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        haystack.push(' ');
        haystack.push_str(text);
    }

    shared_terms(query, &haystack)
}

impl TwinStore {
    /// Select past decided episodes and approved learned cases as verbatim behavioral cases for
    /// twin context. Correction notes (recorded when a sealed prediction missed) break ties
    /// between equally relevant cases but never outrank a more relevant case.
    pub(in crate::services::twin) fn select_decision_cases(
        &self,
        query: &str,
        target: PromptTarget<'_>,
        max: usize,
        hidden_ids: &HashSet<String>,
    ) -> Result<Vec<PastCase>> {
        if max == 0 {
            return Ok(Vec::new());
        }

        let mut decisions = self
            .list_decision_episodes()?
            .into_iter()
            .filter(|episode| !hidden_ids.contains(&episode.id))
            .filter(|episode| episode.chosen_option.is_some())
            .filter(|episode| target.episode_id != Some(episode.id.as_str()))
            .map(|episode| {
                let score = decision_case_relevance(&episode, query);
                let has_note = episode.correction_note.is_some();
                let time = episode.updated_at;
                (score, has_note, time, PastCase::Decision(Box::new(episode)))
            })
            .collect::<Vec<_>>();
        let mut learned = self
            .list_cases()
            .into_iter()
            .filter(|case| !hidden_ids.contains(&case.id))
            .filter(|case| case.state == PromotionState::Endorsed)
            .filter(|case| target.runs_locally || !case.local_only)
            .filter(|case| target.session_id != Some(case.session_id.as_str()))
            .map(|case| {
                let text = case_texts(&case).collect::<Vec<_>>().join(" ");
                (shared_terms(query, &text), case)
            })
            .filter(|(score, _)| *score > 0)
            .collect::<Vec<_>>();

        if decisions.iter().all(|(score, ..)| *score == 0) {
            // No keyword overlap at all: include the most recent decisions rather than an empty
            // behavioral context.
            decisions.sort_by_key(|(_, _, time, _)| Reverse(*time));
            decisions.truncate(2);
        } else {
            decisions.retain(|(score, ..)| *score > 0);
            decisions.sort_by_key(|(score, has_note, time, _)| Reverse((*score, *has_note, *time)));
        }
        // Real decisions come first. A chat prompt can be long, so it shares words with nearly
        // every question, and its score says little next to theirs.
        learned.sort_by_key(|(score, case)| Reverse((*score, case.decided_at)));
        let learned = learned
            .into_iter()
            .map(|(_, case)| PastCase::Learned(Box::new(case)));
        let decisions = decisions.into_iter().map(|(.., case)| case);
        Ok(decisions.chain(learned).take(max).collect())
    }
}
