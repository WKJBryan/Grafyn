use super::super::shared::{excerpt, extract_event_tile_id, payload_string};
use super::super::TwinStore;
use crate::models::twin::{
    ConstitutionStatus, DecisionEpisodeWithReflections, DecisionEvidencePacket,
    DecisionEvidenceSource, PromotionState, ReflectionCard, ReflectionCardCreate, TraceEvent,
    TraceEventType,
};
use anyhow::Result;
use chrono::Utc;
use serde_json::json;
use std::collections::HashMap;
use std::path::PathBuf;

impl TwinStore {
    pub fn record_reflection_card(
        &mut self,
        create: ReflectionCardCreate,
    ) -> Result<ReflectionCard> {
        Self::validate_file_id(&create.decision_episode_id)?;
        Self::validate_file_id(&create.session_id)?;
        Self::validate_file_id(&create.tile_id)?;

        let evidence_packet = match create.evidence_packet {
            Some(packet) => packet,
            None => self.build_decision_evidence_packet(
                &create.cited_note_ids,
                &create.cited_user_record_ids,
                &create.cited_constitution_item_ids,
                &create.cited_action_gap_ids,
            )?,
        };
        let card = ReflectionCard {
            id: uuid::Uuid::new_v4().to_string(),
            decision_episode_id: create.decision_episode_id,
            session_id: create.session_id,
            tile_id: create.tile_id,
            model_id: create.model_id,
            content: create.content,
            cited_note_ids: create.cited_note_ids,
            cited_user_record_ids: create.cited_user_record_ids,
            cited_constitution_item_ids: create.cited_constitution_item_ids,
            cited_action_gap_ids: create.cited_action_gap_ids,
            evidence_packet,
            created_at: Utc::now(),
        };

        self.write_reflection_file(&card)?;
        self.append_trace_event(
            &card.session_id,
            TraceEventType::ReflectionCardRecorded,
            json!({
                "reflection_card_id": card.id,
                "decision_episode_id": card.decision_episode_id,
                "tile_id": card.tile_id,
                "model_id": card.model_id,
                "cited_note_ids": card.cited_note_ids,
                "cited_user_record_ids": card.cited_user_record_ids,
                "cited_constitution_item_ids": card.cited_constitution_item_ids,
                "cited_action_gap_ids": card.cited_action_gap_ids,
                "evidence_packet": card.evidence_packet,
            }),
        )?;

        Ok(card)
    }

    fn build_decision_evidence_packet(
        &mut self,
        cited_note_ids: &[String],
        cited_user_record_ids: &[String],
        cited_constitution_item_ids: &[String],
        cited_action_gap_ids: &[String],
    ) -> Result<DecisionEvidencePacket> {
        self.ensure_record_cache()?;
        let mut selected_sources = Vec::new();

        for id in cited_note_ids {
            selected_sources.push(DecisionEvidenceSource {
                source_type: "note".to_string(),
                id: id.clone(),
                label: format!("Note {}", id),
                reason: "Selected by vault retrieval for this decision".to_string(),
            });
        }

        for id in cited_user_record_ids {
            if let Ok(record) = self.get_user_record(id) {
                let (source_type, state) = match record.promotion_state {
                    PromotionState::Endorsed => ("approved_record", "Endorsed"),
                    PromotionState::Candidate => ("candidate_record", "Candidate"),
                    PromotionState::Rejected
                    | PromotionState::Private
                    | PromotionState::NoTrain => {
                        continue;
                    }
                };
                selected_sources.push(DecisionEvidenceSource {
                    source_type: source_type.to_string(),
                    id: record.id,
                    label: excerpt(&record.content),
                    reason: format!("{state} user record selected for live twin context"),
                });
            }
        }

        for id in cited_constitution_item_ids {
            let label = self
                .read_constitution_file(&self.constitution_file_path(id))
                .ok()
                .map(|item| excerpt(&item.claim))
                .unwrap_or_else(|| format!("Constitution {}", id));
            selected_sources.push(DecisionEvidenceSource {
                source_type: "constitution_item".to_string(),
                id: id.clone(),
                label,
                reason: "Higher-order constitution item selected for decision framing".to_string(),
            });
        }

        for id in cited_action_gap_ids {
            let label = self
                .read_action_gap_file(&self.action_gap_file_path(id))
                .ok()
                .map(|gap| excerpt(&gap.decision_risk))
                .unwrap_or_else(|| format!("Action Gap {}", id));
            selected_sources.push(DecisionEvidenceSource {
                source_type: "action_gap".to_string(),
                id: id.clone(),
                label,
                reason: "Action gap selected as decision risk context".to_string(),
            });
        }

        let mut excluded_private_count = self
            .record_cache
            .values()
            .filter(|record| record.promotion_state == PromotionState::Private)
            .count();
        let mut excluded_rejected_count = self
            .record_cache
            .values()
            .filter(|record| record.promotion_state == PromotionState::Rejected)
            .count();
        let mut excluded_no_train_count = self
            .record_cache
            .values()
            .filter(|record| record.promotion_state == PromotionState::NoTrain)
            .count();

        for item in self.list_constitution_items()? {
            match item.status {
                ConstitutionStatus::Private => excluded_private_count += 1,
                ConstitutionStatus::Rejected | ConstitutionStatus::NotMe => {
                    excluded_rejected_count += 1
                }
                ConstitutionStatus::NoTrain => excluded_no_train_count += 1,
                ConstitutionStatus::Candidate
                | ConstitutionStatus::Active
                | ConstitutionStatus::Softened => {}
            }
        }
        for gap in self.list_action_gaps()? {
            match gap.status {
                ConstitutionStatus::Private => excluded_private_count += 1,
                ConstitutionStatus::Rejected | ConstitutionStatus::NotMe => {
                    excluded_rejected_count += 1
                }
                ConstitutionStatus::NoTrain => excluded_no_train_count += 1,
                ConstitutionStatus::Candidate
                | ConstitutionStatus::Active
                | ConstitutionStatus::Softened => {}
            }
        }

        Ok(DecisionEvidencePacket {
            selected_sources,
            excluded_private_count,
            excluded_rejected_count,
            excluded_no_train_count,
            created_at: Some(Utc::now()),
        })
    }

    pub fn list_decision_episodes_with_reflections(
        &self,
    ) -> Result<Vec<DecisionEpisodeWithReflections>> {
        let cards = self.list_reflection_cards()?;
        let mut cards_by_episode: HashMap<String, Vec<ReflectionCard>> = HashMap::new();
        for card in cards {
            cards_by_episode
                .entry(card.decision_episode_id.clone())
                .or_default()
                .push(card);
        }

        let mut feedback_by_session: HashMap<String, Vec<TraceEvent>> = HashMap::new();
        let mut episodes = self
            .list_decision_episodes()?
            .into_iter()
            .map(|mut episode| {
                let mut reflection_cards = cards_by_episode.remove(&episode.id).unwrap_or_default();
                reflection_cards.sort_by_key(|card| std::cmp::Reverse(card.created_at));
                let feedback_events = feedback_by_session
                    .entry(episode.session_id.clone())
                    .or_insert_with_key(|session_id| {
                        self.session_feedback_events(session_id).unwrap_or_default()
                    })
                    .iter()
                    .filter(|event| {
                        payload_string(&event.payload, &["decision_episode_id"])
                            .is_some_and(|id| id == episode.id)
                            || extract_event_tile_id(&event.payload)
                                .is_some_and(|tile_id| tile_id == episode.tile_id)
                    })
                    .cloned()
                    .collect();
                // A sealed prediction must never cross IPC before the outcome
                // is recorded; the UI only learns that one exists.
                let prediction_sealed = episode.redact_sealed_predictions();
                DecisionEpisodeWithReflections {
                    episode,
                    reflection_cards,
                    feedback_events,
                    prediction_sealed,
                }
            })
            .collect::<Vec<_>>();
        episodes.sort_by_key(|row| std::cmp::Reverse(row.episode.updated_at));
        Ok(episodes)
    }

    fn reflection_file_path(&self, reflection_id: &str) -> PathBuf {
        self.reflections_path
            .join(format!("{}.json", reflection_id))
    }

    fn write_reflection_file(&self, card: &ReflectionCard) -> Result<()> {
        let path = self.reflection_file_path(&card.id);
        self.write_pretty_json(&path, card)
    }

    fn session_feedback_events(&self, session_id: &str) -> Result<Vec<TraceEvent>> {
        Self::validate_file_id(session_id)?;
        let path = self.trace_file_path(session_id);
        if !path.exists() {
            return Ok(Vec::new());
        }

        let trace = self.read_trace_file(&path)?;
        let mut events = trace
            .events
            .into_iter()
            .filter(|event| {
                matches!(
                    event.event_type,
                    TraceEventType::FeedbackRecorded
                        | TraceEventType::RankingRecorded
                        | TraceEventType::InsightCaptured
                )
            })
            .collect::<Vec<_>>();
        events.sort_by_key(|event| std::cmp::Reverse(event.created_at));
        Ok(events)
    }
}
