use super::cases::{is_app_field, texts_in};
use super::constitution::{
    decision_texts, is_from_pick, is_ranking, linked_ids, normalize_key_text, PrivateIds,
};
#[cfg(test)]
use super::decisions::parse_twin_prediction;
#[cfg(test)]
use super::records::fixed_sentence;
use super::records::is_fixed_sentence;
use super::shared::{fnv1a64, payload_string, TWIN_SOURCE_KEYS};
use super::TwinStore;
use crate::models::twin::{
    ConstitutionItem, DecisionEpisode, EvidenceRef, ExportBundle, ExportFileSummary,
    PromotionState, ReflectionCard, SessionTrace, TraceEvent, TraceEventType, TwinExportRequest,
    TwinPrediction, UserRecord, Validity,
};
#[cfg(test)]
use crate::models::twin::{
    ConstitutionStatus, DecisionEpisodeCreate, DecisionOutcomeUpdate, PrimitiveDecisionAssessment,
    RecordOrigin, UserRecordCreate,
};
use crate::services::atomic_io::write_atomic;
use anyhow::{Context, Result};
use chrono::{Local, Utc};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;

const DEFAULT_EVAL_PERCENTAGE: u8 = 10;
const DEFAULT_HOLDOUT_PERCENTAGE: u8 = 10;

/// From the least to the most strict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
enum ExportSplit {
    Train,
    Eval,
    Holdout,
}

/// The reasons are only in the belief changes, and the ids of private replacements nowhere.
fn clean_history(validity: &mut Validity, private_ids: &HashSet<String>) {
    for change in &mut validity.validity_history {
        change.why = None;
        change
            .replaced_by
            .take_if(|new_id| private_ids.contains(new_id));
    }
}

#[derive(Serialize)]
struct ExportedItem<'a> {
    #[serde(flatten)]
    item: &'a ConstitutionItem,
    is_current: bool,
}

/// Removes what the model wrote from its context, and returns how many predictions had some.
fn withhold_prediction_text(episode: &mut DecisionEpisode) -> usize {
    let mut withheld = 0;
    for prediction in episode
        .twin_prediction
        .iter_mut()
        .chain(&mut episode.shadow_predictions)
        // This comparator is asked without any context.
        .filter(|prediction| prediction.variant.as_deref() != Some("no_context"))
    {
        let mut had_text = prediction.rationale.take().is_some();
        // Without a match this is the raw answer, not one of the options.
        if prediction.matched_option_index.is_none() {
            had_text |= !prediction.predicted_option.is_empty();
            prediction.predicted_option.clear();
        }
        prediction.text_withheld = had_text;
        withheld += usize::from(had_text);
    }
    withheld
}

/// Removes model text, and the reasons given about it, from a feedback event's payload or
/// from the metadata of the record made from it.
fn withhold_feedback_text(value: &mut Value, is_private: &impl Fn(&str) -> bool) {
    match value {
        Value::Array(items) => {
            for item in items {
                withhold_feedback_text(item, is_private);
            }
        }
        Value::Object(fields) => {
            for key in [
                "response_content",
                "response_excerpt",
                "rationale",
                "question",
                "crux",
                "sides",
                "winner_stance",
            ] {
                fields.remove(key);
            }
            // Such as the prompt.
            fields
                .retain(|key, value| is_app_field(key) || !value.as_str().is_some_and(is_private));
            for value in fields.values_mut() {
                withhold_feedback_text(value, is_private);
            }
        }
        _ => {}
    }
}

fn is_feedback(event_type: &TraceEventType) -> bool {
    matches!(
        event_type,
        TraceEventType::FeedbackRecorded
            | TraceEventType::RankingRecorded
            | TraceEventType::InsightCaptured
            | TraceEventType::DebateVerdictRecorded
    )
}

/// The tiles whose answers a feedback event is about, or the debate of a verdict.
fn feedback_tile_ids(payload: &Value) -> Vec<&str> {
    let ranked = payload["ranked_responses"].as_array().into_iter().flatten();
    [payload, &payload["response"], &payload["evidence"]]
        .into_iter()
        .chain(ranked.map(|entry| &entry["response"]))
        .map(|answer| &answer["tile_id"])
        .chain([&payload["debate_id"]])
        .filter_map(Value::as_str)
        .collect()
}

fn cited_twin_ids(card: &ReflectionCard) -> impl Iterator<Item = &String> {
    card.cited_user_record_ids
        .iter()
        .chain(&card.cited_constitution_item_ids)
        .chain(&card.cited_action_gap_ids)
}

/// Stands for the sources that are not known, among those that are.
pub(super) const UNKNOWN_SOURCE: &str = "";

/// Ids of the twin sources that a prompt event names. Older events do not name them.
fn twin_sources(payload: &Value) -> Option<HashSet<String>> {
    payload.get("action_gap_ids")?;
    let ids = TWIN_SOURCE_KEYS
        .iter()
        .flat_map(|key| payload[key].as_array().into_iter().flatten())
        .filter_map(Value::as_str);
    Some(ids.map(str::to_string).collect())
}

/// The tiles whose answers a debate is about.
pub(super) fn debate_tile_ids(started: &Value) -> Vec<String> {
    let tile_ids = started["source_tile_ids"].as_array().into_iter().flatten();
    let tile_ids = tile_ids.filter_map(Value::as_str);
    tile_ids.map(str::to_string).collect()
}

/// Ids of what the answers of each tile and debate can repeat: the twin sources in their
/// prompts, their own tile or debate, which a private click can be about, and the same for the
/// answers they follow. `UNKNOWN_SOURCE` is one of them when some are not known, or when the
/// user's own prompt is private.
pub(super) fn prompt_sources(
    traces: &[SessionTrace],
    is_private: impl Fn(&str) -> bool,
) -> HashMap<String, HashSet<String>> {
    let unknown = || HashSet::from([UNKNOWN_SOURCE.to_string()]);
    let mut sources = HashMap::<String, HashSet<String>>::new();
    for trace in traces {
        let mut has_debate = false;
        let mut debate_tiles = HashMap::<String, Vec<String>>::new();
        // What each tile follows, and whether it ran outside Twin mode.
        let mut tiles = HashMap::<String, (Option<String>, bool)>::new();
        // The tiles and debates with new answers after the first ones.
        let mut changed = HashSet::new();
        for event in &trace.events {
            let payload = &event.payload;
            let of = |id: &str| sources.get(id).cloned().unwrap_or_else(unknown);
            // The prompt of a reply has every answer above it, as each is then.
            let chain = |parent_id: &str| {
                let above = |id: &&str| tiles.get(*id)?.0.as_deref();
                std::iter::successors(Some(parent_id), above)
                    .take(tiles.len() + 1)
                    .filter(|id| *id == parent_id || changed.contains(*id))
                    .flat_map(of)
                    .collect::<HashSet<_>>()
            };
            let (key, mut ids) = match event.event_type {
                TraceEventType::DebateStarted | TraceEventType::DebateContinued => {
                    has_debate = true;
                    let Some(debate_id) = payload_string(payload, &["debate_id"]) else {
                        continue;
                    };
                    let mut ids = HashSet::from([debate_id.clone()]);
                    if event.event_type == TraceEventType::DebateStarted {
                        debate_tiles.insert(debate_id.clone(), debate_tile_ids(payload));
                    } else {
                        ids.extend(of(&debate_id));
                    }
                    // Each start quotes the answers as they are then.
                    for tile_id in debate_tiles.get(&debate_id).into_iter().flatten() {
                        ids.extend(of(tile_id));
                    }
                    (debate_id, ids)
                }
                // The new answers had a context of their own.
                TraceEventType::ModelsAdded | TraceEventType::ResponseRegenerated => {
                    let Some(tile_id) = payload_string(payload, &["tile_id"]) else {
                        continue;
                    };
                    let mut ids = of(&tile_id);
                    let (parent_id, is_plain) =
                        tiles.get(&tile_id).cloned().unwrap_or((None, false));
                    match twin_sources(payload) {
                        Some(new_ids) => ids.extend(new_ids),
                        // An older event does not name them. Outside Twin mode there are none.
                        None if is_plain => {}
                        None => ids.extend(unknown()),
                    }
                    ids.extend(parent_id.iter().flat_map(|parent_id| chain(parent_id)));
                    (tile_id, ids)
                }
                TraceEventType::PromptSubmitted => {
                    let Some(tile_id) = payload_string(payload, &["tile_id"]) else {
                        continue;
                    };
                    let parent_id = payload_string(payload, &["parent_tile_id"])
                        .or_else(|| payload_string(payload, &["parent_debate_id"]));
                    let mut ids = match &parent_id {
                        Some(parent_id) => chain(parent_id),
                        // In an older event a reply to a debate looks the same as a first prompt.
                        None if has_debate && payload.get("parent_debate_id").is_none() => {
                            unknown()
                        }
                        None => HashSet::new(),
                    };
                    ids.extend(twin_sources(payload).unwrap_or_else(unknown));
                    // The prompt states the decision and the user's leaning.
                    ids.extend(payload_string(payload, &["decision_episode_id"]));
                    ids.insert(tile_id.clone());
                    let mode = payload["context_mode"].as_str();
                    let is_plain = mode.is_some_and(|mode| mode != "twin");
                    tiles.insert(tile_id.clone(), (parent_id, is_plain));
                    (tile_id, ids)
                }
                _ => continue,
            };
            if payload["prompt"].as_str().is_some_and(&is_private) {
                ids.extend(unknown());
            }
            if sources.insert(key.clone(), ids).is_some() {
                changed.insert(key);
            }
        }
    }
    sources
}

impl TwinStore {
    pub fn export_bundle(&mut self, request: TwinExportRequest) -> Result<ExportBundle> {
        let eval_percentage = request.eval_percentage.unwrap_or(DEFAULT_EVAL_PERCENTAGE);
        let holdout_percentage = request
            .holdout_percentage
            .unwrap_or(DEFAULT_HOLDOUT_PERCENTAGE);

        if eval_percentage + holdout_percentage >= 100 {
            anyhow::bail!("Eval and holdout percentages must total less than 100");
        }

        let bundle_name = request.bundle_name.as_deref().unwrap_or("latest").trim();
        if bundle_name.is_empty() {
            anyhow::bail!("Bundle name cannot be empty");
        }
        Self::validate_file_id(bundle_name)?;

        let output_dir = self.exports_path.join(bundle_name);
        std::fs::create_dir_all(&output_dir).with_context(|| {
            format!(
                "Failed to create export directory: {}",
                output_dir.display()
            )
        })?;

        let approved_path = output_dir.join("approved_user_records.jsonl");
        let candidate_path = output_dir.join("candidate_user_records.jsonl");
        let rejected_path = output_dir.join("rejected_user_records.jsonl");
        let train_path = output_dir.join("train.jsonl");
        let eval_path = output_dir.join("eval.jsonl");
        let holdout_path = output_dir.join("holdout.jsonl");
        let belief_changes_path = output_dir.join("belief_changes.jsonl");
        let benchmark_path = output_dir.join("decision_mirror_benchmark.jsonl");
        let constitution_path = output_dir.join("constitution_items.jsonl");
        let action_gaps_path = output_dir.join("action_gaps.jsonl");
        let decision_episodes_path = output_dir.join("decision_episodes.jsonl");
        let feedback_events_path = output_dir.join("feedback_events.jsonl");
        let learned_cases_path = output_dir.join("learned_cases.jsonl");
        let manifest_path = output_dir.join("manifest.json");

        // Privacy rule: no private text leaves the machine, nor any copy of it, nor model text
        // that may quote it. Unknown sources count as private ones.
        let items = self.list_constitution_items()?;
        let gaps = self.list_action_gaps()?;
        let mut private = self.private_ids(&items, &gaps)?;
        // In prompts only an equal text is a copy of a private record. A file stays with others,
        // so here every statement with its words goes, but for the app's text of a click: that
        // is replaced below.
        let picks = self.record_cache.values().filter(|r| is_from_pick(r));
        let picks = picks.map(|record| &record.id).collect::<HashSet<_>>();
        let is_typed = |item: &&ConstitutionItem| {
            let mut linked_record_ids = item.linked_record_ids.iter();
            !linked_record_ids.any(|id| picks.contains(id))
        };
        let items_typed = items.iter().filter(is_typed);
        let decisions = self.list_decision_episodes()?;
        let decision_texts = decisions
            .iter()
            .flat_map(|decision| decision_texts(decision).map(|text| (&decision.id, text)));
        let copies = self
            .record_cache
            .values()
            .filter(|record| !is_from_pick(record) && !is_fixed_sentence(record))
            .map(|record| (&record.id, record.content.as_str()))
            .chain(items_typed.map(|item| (&item.id, item.claim.as_str())))
            .chain(decision_texts)
            .filter(|(_, text)| private.words_are_in(text))
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        private.ids.extend(copies);
        let made_from_copies = linked_ids(&items, &gaps)
            .filter(|(_, linked_ids)| linked_ids.iter().any(|id| private.ids.contains(*id)))
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        private.ids.extend(made_from_copies);
        // From every item, because a private copy, or a rejected record that the item was made
        // from, speaks for the whole change.
        let hidden_ids = self.hidden_ids(&private, &items, &gaps);
        let mut belief_changes = self.belief_changes(&items, &hidden_ids, &private);
        // Only what privacy leaves out is counted, so a rejected change is in neither.
        let not_private = &hidden_ids - &private.ids;
        let all_belief_changes = self
            .belief_changes(&items, &not_private, &PrivateIds::default())
            .len();
        let private_ids = private.ids.clone();
        let (private_items, mut constitution_items): (Vec<_>, Vec<_>) = items
            .into_iter()
            .partition(|item| private_ids.contains(&item.id));
        constitution_items.retain(|item| !self.is_retired_copy(item));
        let listed_items = constitution_items.len();
        constitution_items.retain(|item| !item.validity.was_removed_from_setup());
        let removed_setup_lines = listed_items - constitution_items.len();
        let (private_gaps, action_gaps): (Vec<_>, Vec<_>) = gaps
            .into_iter()
            .partition(|gap| private_ids.contains(&gap.id));
        let (private_episodes, episodes): (Vec<_>, Vec<_>) = decisions
            .into_iter()
            .partition(|episode| private_ids.contains(&episode.id));
        let (private_records, mut records): (Vec<UserRecord>, Vec<UserRecord>) = self
            .record_cache
            .values()
            .cloned()
            .partition(|record| private_ids.contains(&record.id));
        records.sort_by(|a, b| a.id.cmp(&b.id));
        let (private_cases, learned_cases): (Vec<_>, Vec<_>) = self
            .list_cases()
            .into_iter()
            .partition(|case| private_ids.contains(&case.id));

        let traces = self.list_session_traces()?;
        let cards = self.list_reflection_cards()?;
        // A click with private words stays, reworded, but a prompt had it with these words.
        let clicks = records.iter().filter(|r| is_from_pick(r) && !is_ranking(r));
        let clicks = clicks.filter(|record| private.words_are_in(&record.content));
        let clicks = clicks.map(|record| &record.id).collect::<HashSet<_>>();
        let click_copies = linked_ids(&constitution_items, &action_gaps)
            .filter(|(_, linked_ids)| linked_ids.iter().any(|id| clicks.contains(*id)))
            .map(|(id, _)| id);
        let mut quoted_ids = private_ids.clone();
        quoted_ids.extend(clicks.iter().copied().chain(click_copies).cloned());
        let may_quote_private = |ids: &HashSet<String>| {
            !private_ids.is_empty()
                && (ids.contains(UNKNOWN_SOURCE) || !ids.is_disjoint(&quoted_ids))
        };
        let mut tile_sources = prompt_sources(&traces, |prompt| private.words_are_in(prompt));
        // The card's text can quote what it cites, so the whole card goes.
        let mut private_card_ids = cards
            .iter()
            .filter(|card| {
                private_ids.contains(&card.decision_episode_id)
                    || cited_twin_ids(card).any(|id| private_ids.contains(id))
                    // A vault note can have the words too, and no mark can name it.
                    || private.words_are_in(&card.content)
                    || tile_sources
                        .get(&card.tile_id)
                        .is_some_and(may_quote_private)
            })
            .map(|card| card.id.clone())
            .collect::<HashSet<_>>();
        for card in &cards {
            let ids = tile_sources.entry(card.tile_id.clone()).or_default();
            ids.insert(card.decision_episode_id.clone());
            ids.extend(cited_twin_ids(card).cloned());
        }
        let tile_may_quote_private = |tile_id: &str| match tile_sources.get(tile_id) {
            Some(ids) => may_quote_private(ids),
            None => !private_ids.is_empty(),
        };
        // A seal without context_refs held what its tile's answer cites. When that is nothing,
        // the seal had a context of its own, which was not recorded.
        let citing_episode_ids = cards
            .iter()
            .filter(|card| cited_twin_ids(card).next().is_some())
            .map(|card| card.decision_episode_id.as_str())
            .collect::<HashSet<_>>();
        let prediction_may_quote_private = |episode: &DecisionEpisode| {
            let has_private_words = |prediction: &TwinPrediction| {
                let texts = [
                    prediction.rationale.as_ref(),
                    Some(&prediction.predicted_option),
                ];
                texts.into_iter().flatten().any(|t| private.words_are_in(t))
            };
            let mut predictions = episode
                .twin_prediction
                .iter()
                .chain(&episode.shadow_predictions);
            if predictions.any(has_private_words) {
                return true;
            }
            let refs = episode.twin_prediction.as_ref().map(|p| &p.context_refs);
            match refs.filter(|refs| !refs.is_empty()) {
                Some(refs) => refs.iter().any(|id| quoted_ids.contains(id)),
                None if citing_episode_ids.contains(episode.id.as_str()) => {
                    tile_may_quote_private(&episode.tile_id)
                }
                None => !private_ids.is_empty(),
            }
        };

        // Evidence refs quote their event, so a private record's event must not leave through
        // another record or item that cites it. A damaged record's events are known only
        // from its copies. A fixed sentence cites every event of its type, so hiding it says
        // nothing about the events themselves.
        let quotes_its_events = |record: &&UserRecord| !is_fixed_sentence(record);
        let private_tile_ids = private_episodes
            .iter()
            .map(|episode| episode.tile_id.as_str())
            .collect::<HashSet<_>>();
        let feedback_events = || {
            traces
                .iter()
                .flat_map(|trace| &trace.events)
                .filter(|event| is_feedback(&event.event_type))
        };
        // A damaged record cannot name its insight, so one that no other record names may be it.
        let damaged_records = self.damaged_record_ids()?.len();
        let named_event_ids = private_records
            .iter()
            .chain(&records)
            .filter(quotes_its_events)
            .flat_map(|record| &record.evidence_refs)
            .map(|evidence| evidence.event_id.as_str())
            .chain(
                private_cases
                    .iter()
                    .chain(&learned_cases)
                    .map(|case| case.event_id.as_str()),
            )
            .collect::<HashSet<_>>();
        let is_lost_insight = |event: &&TraceEvent| {
            damaged_records > 0
                && event.event_type == TraceEventType::InsightCaptured
                && !named_event_ids.contains(event.id.as_str())
        };
        // Every click makes a record or a case. Without one, such as after its chat was deleted,
        // the user cannot mark the reason they typed as private.
        let has_lost_reason = |event: &&TraceEvent| {
            let reason = event.payload["rationale"].as_str().unwrap_or_default();
            event.event_type != TraceEventType::InsightCaptured
                && !reason.trim().is_empty()
                && !named_event_ids.contains(event.id.as_str())
        };
        let private_event_ids = private_records
            .iter()
            .filter(quotes_its_events)
            .flat_map(|record| &record.evidence_refs)
            .chain(
                private_items
                    .iter()
                    .filter(|item| item.source.as_deref() != Some("behavior_inference"))
                    .flat_map(|item| &item.evidence_refs),
            )
            .chain(private_gaps.iter().flat_map(|gap| &gap.evidence_refs))
            .map(|evidence| evidence.event_id.clone())
            .chain(
                feedback_events()
                    .filter(|event| {
                        feedback_tile_ids(&event.payload)
                            .iter()
                            .any(|tile_id| private_tile_ids.contains(tile_id))
                            || is_lost_insight(event)
                            || has_lost_reason(event)
                            || private.cases.words_are_in_any(&texts_in([&event.payload]))
                    })
                    .map(|event| event.id.clone()),
            )
            .chain(private.case_event_ids.iter().cloned())
            .collect::<HashSet<_>>();
        let holds_private_words = |text: &str| private.words_are_in(text);
        // An insight about no answer names no tile: it is the user's own.
        let withheld_event_ids = feedback_events()
            .filter(|event| {
                let tile_ids = feedback_tile_ids(&event.payload);
                tile_ids.into_iter().any(&tile_may_quote_private)
                    || texts_in([&event.payload])
                        .into_iter()
                        .any(holds_private_words)
            })
            .map(|event| event.id.clone())
            .collect::<HashSet<_>>();
        // The app's text of a verdict quotes the debate, that of another click the question. The
        // record stays, with other words; what was copied from it goes. A ranking has only the
        // names of models.
        let reworded_ids = records
            .iter()
            .filter(|record| is_from_pick(record) && !is_ranking(record))
            .filter(|record| {
                let debate_id = record.metadata.get("debate_id").and_then(Value::as_str);
                clicks.contains(&record.id) || debate_id.is_some_and(tile_may_quote_private)
            })
            .map(|record| record.id.clone())
            .collect::<HashSet<_>>();
        let is_copy = |linked_record_ids: &[String]| {
            linked_record_ids.iter().any(|id| reworded_ids.contains(id))
        };
        let (item_copies, mut constitution_items): (Vec<_>, Vec<_>) = constitution_items
            .into_iter()
            .partition(|item| is_copy(&item.linked_record_ids));
        let (gap_copies, mut action_gaps): (Vec<_>, Vec<_>) = action_gaps
            .into_iter()
            .partition(|gap| is_copy(&gap.linked_record_ids));
        // A card has the text of what it cites.
        let copy_ids = reworded_ids
            .iter()
            .chain(item_copies.iter().map(|item| &item.id))
            .chain(gap_copies.iter().map(|gap| &gap.id))
            .collect::<HashSet<_>>();
        private_card_ids.extend(
            cards
                .iter()
                .filter(|card| cited_twin_ids(card).any(|id| copy_ids.contains(id)))
                .map(|card| card.id.clone()),
        );
        belief_changes.retain(|change| {
            let mut ids = std::iter::once(&change.old_id).chain(&change.new_id);
            !ids.any(|id| copy_ids.contains(id))
        });
        let clean_evidence = |evidence_refs: &mut Vec<EvidenceRef>| {
            evidence_refs.retain(|evidence| !private_event_ids.contains(&evidence.event_id));
            for evidence in evidence_refs {
                if withheld_event_ids.contains(&evidence.event_id) {
                    evidence.note = None;
                    evidence.excerpt = None;
                }
                // The title and excerpt of a vault note have no click that could be private.
                evidence.note.take_if(|text| holds_private_words(text));
                evidence.excerpt.take_if(|text| holds_private_words(text));
            }
        };
        // Ranking / Matches-Me / insight raw material. Privacy rule: skip
        // events that are evidence for records now marked Rejected, Private,
        // or NoTrain.
        let mut excluded_event_ids = private_event_ids.clone();
        excluded_event_ids.extend(
            records
                .iter()
                .filter(|record| record.promotion_state == PromotionState::Rejected)
                .filter(quotes_its_events)
                .flat_map(|record| &record.evidence_refs)
                .map(|evidence| evidence.event_id.clone())
                .chain(
                    learned_cases
                        .iter()
                        .filter(|case| case.state == PromotionState::Rejected)
                        .map(|case| case.event_id.clone()),
                ),
        );

        let mut approved_lines = Vec::new();
        let mut candidate_lines = Vec::new();
        let mut rejected_lines = Vec::new();
        let mut train_lines = Vec::new();
        let mut eval_lines = Vec::new();
        let mut holdout_lines = Vec::new();
        let mut included_record_ids = Vec::new();

        let now = Utc::now();
        let mut split_by_text = HashMap::new();
        let ended_records = records
            .iter()
            .filter(|record| record.validity.has_ended(now))
            .count();
        for mut record in records {
            let withheld = quotes_its_events(&&record)
                && record
                    .evidence_refs
                    .iter()
                    .any(|evidence| withheld_event_ids.contains(&evidence.event_id));
            clean_evidence(&mut record.evidence_refs);
            record
                .links
                .retain(|link| !private_ids.contains(&link.target_record_id));
            clean_history(&mut record.validity, &private_ids);
            let mut value = Self::record_to_export_value(&record);
            value["is_current"] = json!(record.validity.is_current(now));
            value["validity_history"] = json!(record.validity.validity_history);
            if withheld {
                withhold_feedback_text(&mut value["metadata"], &holds_private_words);
            }
            if reworded_ids.contains(&record.id) {
                value["content"] = json!("Judged an answer or a debate.");
            }
            let line = serde_json::to_string(&value)?;

            match record.promotion_state {
                PromotionState::Endorsed => {
                    included_record_ids.push(record.id.clone());
                    approved_lines.push(line.clone());
                    let split = Self::split_for_id(&record.id, eval_percentage, holdout_percentage);
                    let strictest = split_by_text
                        .entry(normalize_key_text(&record.content))
                        .or_insert(split);
                    *strictest = split.max(*strictest);
                    match split {
                        ExportSplit::Train => train_lines.push(line),
                        ExportSplit::Eval => eval_lines.push(line),
                        ExportSplit::Holdout => holdout_lines.push(line),
                    }
                }
                PromotionState::Candidate => {
                    candidate_lines.push(line);
                }
                PromotionState::Rejected => {
                    rejected_lines.push(line);
                }
                PromotionState::Private | PromotionState::NoTrain => {}
            }
        }

        self.write_jsonl_file(&approved_path, &approved_lines)?;
        self.write_jsonl_file(&candidate_path, &candidate_lines)?;
        self.write_jsonl_file(&rejected_path, &rejected_lines)?;
        self.write_jsonl_file(&train_path, &train_lines)?;
        self.write_jsonl_file(&eval_path, &eval_lines)?;
        self.write_jsonl_file(&holdout_path, &holdout_lines)?;

        let belief_change_lines = belief_changes
            .iter()
            .map(|change| {
                // The strictest split of both statements and of every record with their text:
                // a training row must not tell a held-out belief.
                let ids = std::iter::once(&change.old_id).chain(&change.new_id);
                let texts = std::iter::once(&change.old_text).chain(&change.new_text);
                let split =
                    ids.map(|id| Self::split_for_id(id, eval_percentage, holdout_percentage))
                        .chain(texts.filter_map(|text| {
                            split_by_text.get(&normalize_key_text(text)).copied()
                        }))
                        .max();
                let mut value = serde_json::to_value(change)?;
                value["split"] = json!(split);
                serde_json::to_string(&value)
            })
            .collect::<std::result::Result<Vec<_>, _>>()?;
        self.write_jsonl_file(&belief_changes_path, &belief_change_lines)?;

        let mut withheld_predictions = 0_usize;
        let benchmark_lines = self
            .list_decision_episodes_with_reflections()?
            .into_iter()
            .filter(|entry| !private_ids.contains(&entry.episode.id))
            .map(|mut entry| {
                entry
                    .reflection_cards
                    .retain(|card| !private_card_ids.contains(&card.id));
                if prediction_may_quote_private(&entry.episode) {
                    withheld_predictions += withhold_prediction_text(&mut entry.episode);
                }
                serde_json::to_string(&json!({
                    "variant": "decision_mirror",
                    "baseline_variants": [
                        "generic_llm",
                        "persona_prompt",
                        "vault_only_rag",
                        "twin_rag",
                        "decision_mirror"
                    ],
                    "episode": entry.episode,
                    "reflection_cards": entry.reflection_cards,
                }))
            })
            .collect::<std::result::Result<Vec<_>, _>>()?;
        self.write_jsonl_file(&benchmark_path, &benchmark_lines)?;
        let constitution_lines = constitution_items
            .iter_mut()
            .map(|item| {
                clean_evidence(&mut item.evidence_refs);
                clean_history(&mut item.validity, &private_ids);
                // Straight to text: a detour over a JSON value turns 0.9 into 0.8999999761581421.
                serde_json::to_string(&ExportedItem {
                    is_current: item.validity.is_current(now),
                    item,
                })
            })
            .collect::<std::result::Result<Vec<_>, _>>()?;
        self.write_jsonl_file(&constitution_path, &constitution_lines)?;
        let action_gap_lines = action_gaps
            .iter_mut()
            .map(|gap| {
                clean_evidence(&mut gap.evidence_refs);
                serde_json::to_string(gap)
            })
            .collect::<std::result::Result<Vec<_>, _>>()?;
        self.write_jsonl_file(&action_gaps_path, &action_gap_lines)?;

        // Decision episodes with sealed-prediction integrity: while an
        // episode has no recorded choice, its prediction exports as a
        // non-revealing stub so the bet cannot leak through an early export.
        let decision_episode_lines = episodes
            .into_iter()
            .map(|mut episode| {
                if prediction_may_quote_private(&episode) {
                    withhold_prediction_text(&mut episode);
                }
                let mut value = serde_json::to_value(&episode)?;
                if episode.chosen_option.is_none() {
                    let stub = |prediction: &TwinPrediction| {
                        json!({
                            "variant": prediction.variant,
                            "sealed": true,
                            "sealed_at": prediction.sealed_at,
                            "model_id": prediction.model_id,
                            "context_version": prediction.context_version,
                            "parse_mode": prediction.parse_mode,
                        })
                    };
                    if let Some(object) = value.as_object_mut() {
                        if let Some(prediction) = episode.twin_prediction.as_ref() {
                            object.insert("twin_prediction".to_string(), stub(prediction));
                        }
                        let shadows = episode.shadow_predictions.iter().map(stub).collect();
                        object.insert("shadow_predictions".to_string(), Value::Array(shadows));
                    }
                }
                serde_json::to_string(&value).map_err(anyhow::Error::from)
            })
            .collect::<Result<Vec<_>>>()?;
        self.write_jsonl_file(&decision_episodes_path, &decision_episode_lines)?;

        let mut excluded_feedback_events = 0_usize;
        let mut withheld_feedback_texts = 0_usize;
        let mut feedback_event_lines = Vec::new();
        for trace in &traces {
            for event in trace
                .events
                .iter()
                .filter(|event| is_feedback(&event.event_type))
            {
                if excluded_event_ids.contains(&event.id) {
                    excluded_feedback_events += 1;
                    continue;
                }
                let text_withheld = withheld_event_ids.contains(&event.id);
                let mut event = serde_json::to_value(event)?;
                if text_withheld {
                    withheld_feedback_texts += 1;
                    withhold_feedback_text(&mut event["payload"], &holds_private_words);
                }
                feedback_event_lines.push(serde_json::to_string(&json!({
                    "session_id": trace.session_id,
                    "trace_id": trace.id,
                    "event": event,
                    "text_withheld": text_withheld,
                }))?);
            }
        }
        self.write_jsonl_file(&feedback_events_path, &feedback_event_lines)?;

        let all_learned_cases = private_cases.len() + learned_cases.len();
        let learned_case_lines = learned_cases
            .iter()
            // Its excerpt is of the answer that the event leaves out.
            .filter(|case| !withheld_event_ids.contains(&case.event_id))
            .map(serde_json::to_string)
            .collect::<std::result::Result<Vec<_>, _>>()?;
        self.write_jsonl_file(&learned_cases_path, &learned_case_lines)?;

        let manifest = serde_json::json!({
            // v3: sealed predictions carry option_probabilities, elicitation_prompt,
            // temperature, sealed_payload_hash; episodes carry repeat_of,
            // twin_answer_rendered_at, twin_answer_visible_before_choice, and
            // prediction_status "voided" (exclude from scoring).
            // v4: episodes carry shadow_predictions (comparators sealed at the
            // same moment, variants "no_context" and "reasoning_on"; stubbed
            // pre-outcome like the primary); predictions carry variant and
            // reasoning_effort.
            // v5: the primary prediction carries context_refs (ids of what its system prompt
            // held). Private records, items, gaps and decisions, their copies, and reflection
            // cards that may quote them are dropped. Other model text that may quote one is
            // removed and marked "text_withheld": a prediction's rationale, its
            // predicted_option if that matched no option, and the answers and reasons in
            // feedback events. excluded_counts has the number of each.
            // v6: approved records are only those the user endorsed, never "auto_promoted", and
            // unendorsed fixed sentences of older versions are in no record or Constitution file;
            // old cards and predictions still quote them. Benchmark lines have no "config"; reflection cards have no "scores", and their evidence packets no
            // "weight" or "config_snapshot".
            // v7: records and Constitution items carry validity_history and is_current. Ended
            // ones stay in their split files, so a reader must check is_current, or it takes an
            // old belief for a current one. What Grafyn knew at a time T is the last history
            // entry recorded by then; before the first, the dates were unknown and the statement
            // counted as true. belief_changes has each change of mind with the user's reason and
            // its own split. valid_from, valid_until and changed_on are the user's local midnight
            // written in UTC; local_utc_offset is this machine's offset at the time of the
            // export. Lines only taken out of the setup form are left out and counted.
            // v8: learned_cases has the choices the user made in a chat with a typed reason, in
            // every state but Private and No Train. They have no sealed prediction and are no
            // decision episodes. "picked" and quotes with a speaker are not the user's words.
            // Such a choice makes no user record any more. Decision episodes carry
            // "choice_reason". context_refs can name learned cases.
            "bundle_schema_version": 8,
            "local_utc_offset": Local::now().offset().to_string(),
            // shortcut: split assignments changed once when the hash moved to FNV-1a over
            // record.id; external harnesses must not mix holdouts across split_method values.
            "split_method": "fnv1a64-id",
            "generated_at": Utc::now(),
            "root_path": self.root_path.display().to_string(),
            "eval_percentage": eval_percentage,
            "holdout_percentage": holdout_percentage,
            "included_record_ids": included_record_ids,
            "ended_user_records": ended_records,
            "record_files": {
                "approved_user_records": {
                    "path": approved_path.display().to_string(),
                    "count": approved_lines.len(),
                },
                "candidate_user_records": {
                    "path": candidate_path.display().to_string(),
                    "count": candidate_lines.len(),
                },
                "rejected_user_records": {
                    "path": rejected_path.display().to_string(),
                    "count": rejected_lines.len(),
                },
                "belief_changes": {
                    "path": belief_changes_path.display().to_string(),
                    "count": belief_change_lines.len(),
                },
                "decision_mirror_benchmark": {
                    "path": benchmark_path.display().to_string(),
                    "count": benchmark_lines.len(),
                },
                "constitution_items": {
                    "path": constitution_path.display().to_string(),
                    "count": constitution_lines.len(),
                },
                "action_gaps": {
                    "path": action_gaps_path.display().to_string(),
                    "count": action_gap_lines.len(),
                },
                "decision_episodes": {
                    "path": decision_episodes_path.display().to_string(),
                    "count": decision_episode_lines.len(),
                },
                "feedback_events": {
                    "path": feedback_events_path.display().to_string(),
                    "count": feedback_event_lines.len(),
                },
                "learned_cases": {
                    "path": learned_cases_path.display().to_string(),
                    "count": learned_case_lines.len(),
                },
            },
            "excluded_counts": {
                "private_or_no_train": private_records.len(),
                "damaged_records": damaged_records,
                "constitution_items": private_items.len() + item_copies.len(),
                "action_gaps": private_gaps.len() + gap_copies.len(),
                "reflection_cards": private_card_ids.len(),
                "decision_episodes": private_episodes.len(),
                "feedback_events": excluded_feedback_events,
                "prediction_texts": withheld_predictions,
                "feedback_texts": withheld_feedback_texts,
                "belief_changes": all_belief_changes.saturating_sub(belief_change_lines.len()),
                "removed_setup_lines": removed_setup_lines,
                "learned_cases": all_learned_cases - learned_case_lines.len(),
            }
        });
        self.write_pretty_json(&manifest_path, &manifest)?;

        Ok(ExportBundle {
            output_dir: output_dir.display().to_string(),
            approved_user_records: ExportFileSummary {
                path: approved_path.display().to_string(),
                count: approved_lines.len(),
            },
            candidate_user_records: ExportFileSummary {
                path: candidate_path.display().to_string(),
                count: candidate_lines.len(),
            },
            rejected_user_records: ExportFileSummary {
                path: rejected_path.display().to_string(),
                count: rejected_lines.len(),
            },
            belief_changes: ExportFileSummary {
                path: belief_changes_path.display().to_string(),
                count: belief_change_lines.len(),
            },
            decision_mirror_benchmark: ExportFileSummary {
                path: benchmark_path.display().to_string(),
                count: benchmark_lines.len(),
            },
            constitution_items: ExportFileSummary {
                path: constitution_path.display().to_string(),
                count: constitution_lines.len(),
            },
            action_gaps: ExportFileSummary {
                path: action_gaps_path.display().to_string(),
                count: action_gap_lines.len(),
            },
            decision_episodes: ExportFileSummary {
                path: decision_episodes_path.display().to_string(),
                count: decision_episode_lines.len(),
            },
            feedback_events: ExportFileSummary {
                path: feedback_events_path.display().to_string(),
                count: feedback_event_lines.len(),
            },
            learned_cases: ExportFileSummary {
                path: learned_cases_path.display().to_string(),
                count: learned_case_lines.len(),
            },
            train: ExportFileSummary {
                path: train_path.display().to_string(),
                count: train_lines.len(),
            },
            eval: ExportFileSummary {
                path: eval_path.display().to_string(),
                count: eval_lines.len(),
            },
            holdout: ExportFileSummary {
                path: holdout_path.display().to_string(),
                count: holdout_lines.len(),
            },
            manifest_path: manifest_path.display().to_string(),
            included_records: train_lines.len() + eval_lines.len() + holdout_lines.len(),
            excluded_records: private_records.len(),
        })
    }

    fn split_for_id(id: &str, eval_percentage: u8, holdout_percentage: u8) -> ExportSplit {
        // Id only: edits must never move a record between splits (holdout contamination).
        let bucket = Self::stable_bucket(id);

        if bucket < holdout_percentage {
            ExportSplit::Holdout
        } else if bucket < holdout_percentage + eval_percentage {
            ExportSplit::Eval
        } else {
            ExportSplit::Train
        }
    }

    fn stable_bucket(key: &str) -> u8 {
        (fnv1a64(key) % 100) as u8
    }

    fn record_to_export_value(record: &UserRecord) -> serde_json::Value {
        serde_json::json!({
            "id": record.id,
            "kind": record.kind,
            "content": record.content,
            "origin": record.origin,
            "promotion_state": record.promotion_state,
            "confidence": record.confidence,
            "created_at": record.created_at,
            "updated_at": record.updated_at,
            "valid_from": record.validity.valid_from,
            "valid_until": record.validity.valid_until,
            "links": record.links,
            "evidence_refs": record.evidence_refs,
            "metadata": record.metadata,
        })
    }

    fn write_jsonl_file(&self, path: &Path, lines: &[String]) -> Result<()> {
        let mut content = lines.join("\n");
        if !content.is_empty() {
            content.push('\n');
        }
        write_atomic(path, content.as_bytes())
            .with_context(|| format!("Failed to write JSONL file: {}", path.display()))
    }
}

#[cfg(test)]
mod tests;
