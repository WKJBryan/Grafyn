use super::super::shared::shared_terms;
use super::super::TwinStore;
use crate::models::twin::DecisionEpisode;
use anyhow::Result;
use std::collections::HashSet;

fn decision_case_relevance(episode: &DecisionEpisode, query: &str) -> usize {
    let mut haystack = episode.decision.clone();
    haystack.push(' ');
    haystack.push_str(&episode.options.join(" "));
    for text in [
        episode.chosen_option.as_deref(),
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
    /// Select past decided episodes as verbatim behavioral cases for twin
    /// context. Correction notes (recorded when a sealed prediction missed)
    /// break ties between equally relevant cases but never outrank a more
    /// relevant case.
    pub(in crate::services::twin) fn select_decision_cases(
        &self,
        query: &str,
        exclude_episode_id: Option<&str>,
        max: usize,
        hidden_ids: &HashSet<String>,
    ) -> Result<Vec<DecisionEpisode>> {
        if max == 0 {
            return Ok(Vec::new());
        }

        let mut scored = Vec::new();
        let mut fallback = Vec::new();

        for episode in self.list_decision_episodes()? {
            if episode.chosen_option.is_none() || hidden_ids.contains(&episode.id) {
                continue;
            }
            if exclude_episode_id.is_some_and(|id| id == episode.id) {
                continue;
            }
            let score = decision_case_relevance(&episode, query);
            if score > 0 {
                scored.push((score, episode));
            } else {
                fallback.push(episode);
            }
        }

        if scored.is_empty() {
            // No keyword overlap at all: include the most recent decided
            // cases rather than an empty behavioral context.
            fallback.sort_by_key(|item| std::cmp::Reverse(item.updated_at));
            fallback.truncate(max.min(2));
            return Ok(fallback);
        }

        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| {
                    b.1.correction_note
                        .is_some()
                        .cmp(&a.1.correction_note.is_some())
                })
                .then_with(|| b.1.updated_at.cmp(&a.1.updated_at))
        });

        Ok(scored
            .into_iter()
            .take(max)
            .map(|(_, episode)| episode)
            .collect())
    }
}
