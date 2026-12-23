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

        let decisions = self
            .list_decision_episodes()?
            .into_iter()
            .filter(|episode| episode.chosen_option.is_some())
            .filter(|episode| target.episode_id != Some(episode.id.as_str()))
            .map(|episode| {
                let score = decision_case_relevance(&episode, query);
                let has_note = episode.correction_note.is_some();
                let time = episode.updated_at;
                (score, has_note, time, PastCase::Decision(Box::new(episode)))
            });
        let learned = self
            .list_cases()
            .into_iter()
            .filter(|case| case.state == PromotionState::Endorsed)
            .filter(|case| target.runs_locally || !case.local_only)
            .filter(|case| target.session_id != Some(case.session_id.as_str()))
            .map(|case| {
                let text = case_texts(&case).collect::<Vec<_>>().join(" ");
                let score = shared_terms(query, &text);
                (
                    score,
                    false,
                    case.decided_at,
                    PastCase::Learned(Box::new(case)),
                )
            });
        let mut found = decisions
            .chain(learned)
            .filter(|(.., case)| !hidden_ids.contains(case.id()))
            .collect::<Vec<_>>();

        let max = if found.iter().all(|(score, ..)| *score == 0) {
            // No keyword overlap at all: include the most recent cases rather than an empty
            // behavioral context.
            found.sort_by_key(|(_, _, time, _)| Reverse(*time));
            max.min(2)
        } else {
            found.retain(|(score, ..)| *score > 0);
            found.sort_by_key(|(score, has_note, time, _)| Reverse((*score, *has_note, *time)));
            max
        };
        Ok(found.into_iter().take(max).map(|(.., case)| case).collect())
    }
}
