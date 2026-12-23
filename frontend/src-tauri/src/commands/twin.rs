use crate::commands::canvas::has_local_answers;
use crate::models::canvas::{CanvasSession, ModelResponse, PromptTile, PromptType};
use crate::models::twin::{
    ActionGap, CanvasFeedbackRequest, CanvasFeedbackResult, CanvasFeedbackType, CanvasResponseRef,
    CaseQuote, ConstitutionInferenceSummary, ConstitutionItem, ConstitutionReviewRequest,
    ConstitutionSetup, DecisionEpisode, DecisionEpisodeWithReflections, DecisionOutcomeUpdate,
    EvidenceRef, LearnedCase, MemoryDigestItem, MemoryDigestReviewRequest, PromotionState,
    RecordOrigin, RecordedChoice, RecordedPick, ResolvedEvidenceRef, ShownCase,
    ShownConstitutionItem, StatementChange, TraceEvent, TraceEventType, TwinExportRequest,
    TwinReviewRecord, UserRecord, UserRecordCreate, UserRecordKind,
};
use crate::services::twin::shared::excerpt;
use crate::AppState;
use serde_json::json;
use std::collections::HashMap;
use tauri::State;

#[tauri::command]
pub async fn get_twin_review(state: State<'_, AppState>) -> Result<Vec<TwinReviewRecord>, String> {
    let mut store = state.twin_store.write().await;
    store.get_twin_review().map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn resolve_user_record_evidence(
    id: String,
    state: State<'_, AppState>,
) -> Result<Vec<ResolvedEvidenceRef>, String> {
    let mut store = state.twin_store.write().await;
    store
        .resolve_user_record_evidence(&id)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn set_user_record_promotion(
    id: String,
    promotion_state: PromotionState,
    rationale: Option<String>,
    state: State<'_, AppState>,
) -> Result<UserRecord, String> {
    let mut store = state.twin_store.write().await;
    store
        .set_user_record_promotion(&id, promotion_state, rationale)
        .map_err(|error| error.to_string())
}

/// Says that a user record or Constitution item is still true, no longer true or replaced.
/// Returns how many statements changed: it and its exact copies.
#[tauri::command]
pub async fn change_twin_statement(
    id: String,
    change: StatementChange,
    state: State<'_, AppState>,
) -> Result<usize, String> {
    let mut store = state.twin_store.write().await;
    store
        .change_statement(&id, change)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn export_twin_data(
    request: TwinExportRequest,
    state: State<'_, AppState>,
) -> Result<crate::models::twin::ExportBundle, String> {
    let mut store = state.twin_store.write().await;
    store
        .export_bundle(request)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn list_decision_episodes(
    state: State<'_, AppState>,
) -> Result<Vec<DecisionEpisodeWithReflections>, String> {
    let store = state.twin_store.read().await;
    store
        .list_decision_episodes_with_reflections()
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn update_decision_outcome(
    id: String,
    update: DecisionOutcomeUpdate,
    state: State<'_, AppState>,
) -> Result<DecisionEpisode, String> {
    let mut store = state.twin_store.write().await;
    let mut episode = store
        .update_decision_outcome(&id, update)
        .map_err(|error| error.to_string())?;
    // An update without a choice must not reveal sealed predictions over IPC.
    episode.redact_sealed_predictions();
    Ok(episode)
}

#[tauri::command]
pub async fn list_learned_cases(state: State<'_, AppState>) -> Result<Vec<ShownCase>, String> {
    let titles: HashMap<String, String> = {
        let mut store = state.canvas_store.write().await;
        let sessions = store.list_sessions().map_err(|error| error.to_string())?;
        let titles = sessions
            .into_iter()
            .map(|session| (session.id, session.title));
        titles.collect()
    };
    let mut store = state.twin_store.write().await;
    let cases = store
        .list_cases_for_review()
        .map_err(|error| error.to_string())?;
    Ok(cases
        .into_iter()
        .map(|(case, is_hidden)| ShownCase {
            source_title: titles.get(&case.session_id).cloned(),
            case,
            is_hidden,
        })
        .collect())
}

#[tauri::command]
pub async fn review_learned_case(
    id: String,
    promotion_state: PromotionState,
    state: State<'_, AppState>,
) -> Result<LearnedCase, String> {
    let mut store = state.twin_store.write().await;
    store
        .review_case(&id, promotion_state)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn list_memory_digest(
    state: State<'_, AppState>,
) -> Result<Vec<MemoryDigestItem>, String> {
    let mut store = state.twin_store.write().await;
    store
        .list_memory_digest()
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn review_memory_digest_item(
    id: String,
    request: MemoryDigestReviewRequest,
    state: State<'_, AppState>,
) -> Result<MemoryDigestItem, String> {
    let mut store = state.twin_store.write().await;
    store
        .review_memory_digest_item(&id, request)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn list_constitution_items(
    state: State<'_, AppState>,
) -> Result<Vec<ShownConstitutionItem>, String> {
    let mut store = state.twin_store.write().await;
    store
        .list_constitution_for_review()
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn review_constitution_item(
    id: String,
    request: ConstitutionReviewRequest,
    state: State<'_, AppState>,
) -> Result<ConstitutionItem, String> {
    let mut store = state.twin_store.write().await;
    store
        .review_constitution_item(&id, request)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn list_action_gaps(state: State<'_, AppState>) -> Result<Vec<ActionGap>, String> {
    let store = state.twin_store.read().await;
    store.list_action_gaps().map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn review_action_gap(
    id: String,
    request: ConstitutionReviewRequest,
    state: State<'_, AppState>,
) -> Result<ActionGap, String> {
    let mut store = state.twin_store.write().await;
    store
        .review_action_gap(&id, request)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn get_constitution_setup(
    state: State<'_, AppState>,
) -> Result<ConstitutionSetup, String> {
    let store = state.twin_store.read().await;
    store
        .get_constitution_setup()
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn save_constitution_setup(
    setup: ConstitutionSetup,
    state: State<'_, AppState>,
) -> Result<ConstitutionSetup, String> {
    let mut store = state.twin_store.write().await;
    store
        .save_constitution_setup(setup)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn run_constitution_inference(
    state: State<'_, AppState>,
) -> Result<ConstitutionInferenceSummary, String> {
    let notes = {
        let mut store = state.knowledge_store.write().await;
        store.refresh_cache();
        store.cached_full_notes()
    };
    let mut store = state.twin_store.write().await;
    store
        .run_constitution_inference_with_notes(&notes)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn record_canvas_feedback(
    session_id: String,
    request: CanvasFeedbackRequest,
    state: State<'_, AppState>,
) -> Result<CanvasFeedbackResult, String> {
    let session = {
        let mut canvas_store = state.canvas_store.write().await;
        canvas_store
            .get_session(&session_id)
            .map_err(|error| error.to_string())?
    };

    let local_only = has_local_answers(&session, state.settings_service.read().await.get());
    let payload = build_feedback_payload(&session, &request)?;
    let trace_event = {
        let mut twin_store = state.twin_store.write().await;
        twin_store
            .append_trace_event(
                &session_id,
                trace_event_type_for_feedback(&request.feedback_type),
                payload,
            )
            .map_err(|error| error.to_string())?
    };

    // Without a reason of the user's own, a click stays a record.
    if let Some(choice) = choice_from_feedback(&session, &trace_event, &request, local_only)? {
        let mut twin_store = state.twin_store.write().await;
        twin_store
            .record_choice(choice)
            .map_err(|error| error.to_string())?;
        return Ok(CanvasFeedbackResult {
            trace_event_id: trace_event.id,
            created_record_ids: Vec::new(),
        });
    }

    let record_create = build_record_from_feedback(&session, &session_id, &trace_event, &request)?;
    let record = {
        let mut twin_store = state.twin_store.write().await;
        twin_store
            .create_user_record(record_create)
            .map_err(|error| error.to_string())?
    };

    Ok(CanvasFeedbackResult {
        trace_event_id: trace_event.id,
        created_record_ids: vec![record.id],
    })
}

/// What the user said about answers, with why. `None` without a reason they typed. An answer of
/// the Decision Mirror is part of a saved decision, and its buttons send reasons that the app
/// wrote, so it makes no case.
fn choice_from_feedback(
    session: &CanvasSession,
    event: &TraceEvent,
    request: &CanvasFeedbackRequest,
    local_only: bool,
) -> Result<Option<RecordedChoice>, String> {
    let (pick, response_refs) = match &request.feedback_type {
        CanvasFeedbackType::Accept => (RecordedPick::MatchesMe, request.response.as_slice()),
        CanvasFeedbackType::Reject => (RecordedPick::NotMe, request.response.as_slice()),
        CanvasFeedbackType::Ranking => (RecordedPick::Ranking, request.ranked_responses.as_slice()),
        CanvasFeedbackType::Correction | CanvasFeedbackType::Insight => return Ok(None),
    };
    let reason = request.rationale.as_deref().unwrap_or_default().trim();
    let answers = response_refs
        .iter()
        .map(|response_ref| find_response(session, response_ref))
        .collect::<Result<Vec<_>, _>>()?;
    if reason.is_empty()
        || answers
            .iter()
            .any(|(tile, _)| tile.prompt_type == PromptType::Decision)
    {
        return Ok(None);
    }

    let tile_ids = answers
        .iter()
        .map(|(tile, _)| tile.id.clone())
        .collect::<Vec<_>>();
    Ok(Some(RecordedChoice {
        pick,
        situation: prompt_quotes(session, &tile_ids),
        options: Vec::new(),
        picked: answers
            .iter()
            .map(|(_, response)| CaseQuote {
                text: excerpt(&response.content),
                speaker: Some(response.model_name.clone()),
            })
            .collect(),
        reason: reason.to_string(),
        session_id: session.id.clone(),
        tile_ids,
        event: event.clone(),
        local_only,
    }))
}

/// `THINK_HARDER_PROMPT` in `stores/canvas.js`.
const THINK_HARDER_PROMPT: &str = "Think harder and improve your previous answer.";

/// The user's prompts on these tiles, each once. The app wrote the prompt of "Think harder", so
/// there the question is the one it was asked to think about again.
pub(super) fn prompt_quotes(session: &CanvasSession, tile_ids: &[String]) -> Vec<CaseQuote> {
    let mut quotes = Vec::<CaseQuote>::new();
    for tile in &session.prompt_tiles {
        if !tile_ids.contains(&tile.id) {
            continue;
        }
        let parents = session.ancestors(tile.parent_tile_id.as_deref(), None);
        let question = std::iter::once(tile)
            .chain(parents)
            .find(|tile| tile.prompt != THINK_HARDER_PROMPT);
        let quote = question.map(|tile| CaseQuote {
            text: tile.prompt.clone(),
            speaker: None,
        });
        quotes.extend(quote.filter(|quote| !quotes.contains(quote)));
    }
    quotes
}

fn trace_event_type_for_feedback(feedback_type: &CanvasFeedbackType) -> TraceEventType {
    match feedback_type {
        CanvasFeedbackType::Ranking => TraceEventType::RankingRecorded,
        CanvasFeedbackType::Insight => TraceEventType::InsightCaptured,
        CanvasFeedbackType::Accept
        | CanvasFeedbackType::Reject
        | CanvasFeedbackType::Correction => TraceEventType::FeedbackRecorded,
    }
}

fn build_feedback_payload(
    session: &CanvasSession,
    request: &CanvasFeedbackRequest,
) -> Result<serde_json::Value, String> {
    let payload = match &request.feedback_type {
        CanvasFeedbackType::Accept
        | CanvasFeedbackType::Reject
        | CanvasFeedbackType::Correction => {
            let response_ref = request
                .response
                .as_ref()
                .ok_or_else(|| "A response reference is required".to_string())?;
            let (tile, response) = find_response(session, response_ref)?;
            json!({
                "feedback_type": request.feedback_type,
                "response": response_snapshot(response_ref, tile, response),
                "content": request.content,
                "rationale": request.rationale,
                "kind": request.kind,
            })
        }
        CanvasFeedbackType::Ranking => {
            if request.ranked_responses.len() < 2 {
                return Err("At least two ranked responses are required".to_string());
            }

            let ranked = request
                .ranked_responses
                .iter()
                .enumerate()
                .map(|(index, response_ref)| {
                    let (tile, response) = find_response(session, response_ref)?;
                    Ok(json!({
                        "rank": index + 1,
                        "response": response_snapshot(response_ref, tile, response),
                    }))
                })
                .collect::<Result<Vec<_>, String>>()?;

            json!({
                "feedback_type": request.feedback_type,
                "ranked_responses": ranked,
                "content": request.content,
                "rationale": request.rationale,
            })
        }
        CanvasFeedbackType::Insight => {
            if request.kind.is_none() {
                return Err("Insight capture requires a record kind".to_string());
            }

            let evidence = if let Some(response_ref) = request.response.as_ref() {
                let (tile, response) = find_response(session, response_ref)?;
                Some(response_snapshot(response_ref, tile, response))
            } else {
                None
            };

            json!({
                "feedback_type": request.feedback_type,
                "kind": request.kind,
                "content": request.content,
                "rationale": request.rationale,
                "evidence": evidence,
            })
        }
    };

    Ok(payload)
}

fn build_record_from_feedback(
    session: &CanvasSession,
    session_id: &str,
    trace_event: &TraceEvent,
    request: &CanvasFeedbackRequest,
) -> Result<UserRecordCreate, String> {
    let mut evidence_refs = Vec::new();

    if let Some(response_ref) = request.response.as_ref() {
        evidence_refs.push(EvidenceRef {
            trace_id: session_id.to_string(),
            event_id: trace_event.id.clone(),
            session_id: session_id.to_string(),
            tile_id: Some(response_ref.tile_id.clone()),
            model_id: Some(response_ref.model_id.clone()),
            note: request.rationale.clone(),
            source_type: Some("behavior".to_string()),
            source_id: Some(trace_event.id.clone()),
            source_label: Some("Canvas feedback".to_string()),
            excerpt: request.rationale.clone(),
            speaker_role: Some("user".to_string()),
        });
    } else if let Some(first_ranked) = request.ranked_responses.first() {
        evidence_refs.push(EvidenceRef {
            trace_id: session_id.to_string(),
            event_id: trace_event.id.clone(),
            session_id: session_id.to_string(),
            tile_id: Some(first_ranked.tile_id.clone()),
            model_id: Some(first_ranked.model_id.clone()),
            note: request.rationale.clone(),
            source_type: Some("behavior".to_string()),
            source_id: Some(trace_event.id.clone()),
            source_label: Some("Canvas ranking".to_string()),
            excerpt: request.rationale.clone(),
            speaker_role: Some("user".to_string()),
        });
    } else {
        evidence_refs.push(EvidenceRef {
            trace_id: session_id.to_string(),
            event_id: trace_event.id.clone(),
            session_id: session_id.to_string(),
            tile_id: None,
            model_id: None,
            note: request.rationale.clone(),
            source_type: Some("behavior".to_string()),
            source_id: Some(trace_event.id.clone()),
            source_label: Some("Canvas feedback".to_string()),
            excerpt: request.rationale.clone(),
            speaker_role: Some("user".to_string()),
        });
    }

    let (kind, content, metadata) = match &request.feedback_type {
        CanvasFeedbackType::Accept | CanvasFeedbackType::Reject => {
            let response_ref = request
                .response
                .as_ref()
                .ok_or_else(|| "A response reference is required".to_string())?;
            let (tile, response) = find_response(session, response_ref)?;
            let label = match &request.feedback_type {
                CanvasFeedbackType::Accept => "Accepted",
                CanvasFeedbackType::Reject => "Rejected",
                _ => unreachable!(),
            };
            let content = request.content.clone().unwrap_or_else(|| {
                format!(
                    "{} response from {} for prompt: {}",
                    label, response.model_name, tile.prompt
                )
            });

            (
                request.kind.clone().unwrap_or(UserRecordKind::Preference),
                content,
                json!({
                    "feedback_type": request.feedback_type,
                    "prompt": tile.prompt,
                    "model_id": response.model_id,
                    "model_name": response.model_name,
                    "response_excerpt": excerpt(&response.content),
                    "rationale": request.rationale,
                }),
            )
        }
        CanvasFeedbackType::Ranking => {
            if request.ranked_responses.len() < 2 {
                return Err("At least two ranked responses are required".to_string());
            }

            let ranked_snapshots = request
                .ranked_responses
                .iter()
                .enumerate()
                .map(|(index, response_ref)| {
                    let (tile, response) = find_response(session, response_ref)?;
                    Ok(json!({
                        "rank": index + 1,
                        "tile_id": response_ref.tile_id,
                        "model_id": response.model_id,
                        "model_name": response.model_name,
                        "prompt": tile.prompt,
                        "response_excerpt": excerpt(&response.content),
                    }))
                })
                .collect::<Result<Vec<_>, String>>()?;

            let content = request.content.clone().unwrap_or_else(|| {
                let summary = ranked_snapshots
                    .iter()
                    .map(|snapshot| {
                        format!(
                            "{}. {}",
                            snapshot["rank"].as_u64().unwrap_or_default(),
                            snapshot["model_name"].as_str().unwrap_or("model")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(" > ");
                format!("Preference ranking recorded: {}", summary)
            });

            (
                request.kind.clone().unwrap_or(UserRecordKind::Preference),
                content,
                json!({
                    "feedback_type": request.feedback_type,
                    "rationale": request.rationale,
                    "ranked_responses": ranked_snapshots,
                }),
            )
        }
        CanvasFeedbackType::Correction => {
            let content = request
                .content
                .clone()
                .ok_or_else(|| "Correction feedback requires content".to_string())?;

            (
                request.kind.clone().unwrap_or(UserRecordKind::Fact),
                content,
                json!({
                    "feedback_type": request.feedback_type,
                    "rationale": request.rationale,
                }),
            )
        }
        CanvasFeedbackType::Insight => {
            let content = request
                .content
                .clone()
                .ok_or_else(|| "Insight capture requires content".to_string())?;
            let kind = request
                .kind
                .clone()
                .ok_or_else(|| "Insight capture requires a record kind".to_string())?;

            (
                kind,
                content,
                json!({
                    "feedback_type": request.feedback_type,
                    "rationale": request.rationale,
                }),
            )
        }
    };

    Ok(UserRecordCreate {
        kind,
        content,
        evidence_refs,
        confidence: request.confidence,
        origin: RecordOrigin::User,
        promotion_state: Some(PromotionState::Candidate),
        valid_from: None,
        valid_until: None,
        links: request.links.clone(),
        metadata: metadata
            .as_object()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .collect(),
    })
}

fn response_snapshot(
    response_ref: &CanvasResponseRef,
    tile: &PromptTile,
    response: &ModelResponse,
) -> serde_json::Value {
    json!({
        "tile_id": response_ref.tile_id,
        "model_id": response.model_id,
        "model_name": response.model_name,
        "prompt": tile.prompt,
        "response_content": response.content,
        "status": response.status,
    })
}

fn find_response<'a>(
    session: &'a CanvasSession,
    response_ref: &CanvasResponseRef,
) -> Result<(&'a PromptTile, &'a ModelResponse), String> {
    let tile = session
        .prompt_tiles
        .iter()
        .find(|tile| tile.id == response_ref.tile_id)
        .ok_or_else(|| format!("Tile not found: {}", response_ref.tile_id))?;
    let response = tile
        .responses
        .get(&response_ref.model_id)
        .ok_or_else(|| format!("Response not found: {}", response_ref.model_id))?;

    Ok((tile, response))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::canvas::test_support::{build_session, build_tile};

    fn request(kind: CanvasFeedbackType, tiles: &[&str], reason: &str) -> CanvasFeedbackRequest {
        let refs = tiles.iter().map(|tile_id| CanvasResponseRef {
            tile_id: tile_id.to_string(),
            model_id: "model".to_string(),
        });
        let mut refs = refs.collect::<Vec<_>>();
        let is_ranking = kind == CanvasFeedbackType::Ranking;
        CanvasFeedbackRequest {
            feedback_type: kind,
            response: if is_ranking { None } else { refs.pop() },
            ranked_responses: refs,
            kind: None,
            content: None,
            rationale: Some(reason.to_string()),
            confidence: 0.8,
            links: Vec::new(),
        }
    }

    #[test]
    fn a_click_makes_a_case_only_with_a_typed_reason_and_outside_decisions() {
        let mut decision = build_tile("decision", "Move?", "model", "Go.", None, None);
        decision.prompt_type = PromptType::Decision;
        let session = build_session(vec![
            build_tile("a", "Sell the van?", "model", "Sell it.", None, None),
            build_tile("b", "And the bike?", "model", "Keep it.", None, None),
            decision,
            build_tile(
                "again",
                THINK_HARDER_PROMPT,
                "model",
                "Sell.",
                Some("a"),
                Some("model"),
            ),
        ]);
        let event = TraceEvent {
            id: "event-1".to_string(),
            event_type: TraceEventType::FeedbackRecorded,
            created_at: chrono::Utc::now(),
            payload: json!({}),
        };
        let choice = |request| choice_from_feedback(&session, &event, &request, true).unwrap();
        let texts = |quotes: &[CaseQuote]| {
            let quotes = quotes.iter();
            let quotes = quotes.map(|quote| (quote.text.clone(), quote.speaker.clone()));
            quotes.collect::<Vec<_>>()
        };
        let model = Some("model".to_string());

        use CanvasFeedbackType::{Accept, Correction, Insight, Ranking, Reject};
        let accepted = choice(request(Accept, &["a"], "  I never use it. ")).unwrap();
        assert_eq!(accepted.pick, RecordedPick::MatchesMe);
        assert_eq!(accepted.reason, "I never use it.");
        assert_eq!(
            texts(&accepted.situation),
            [("Sell the van?".to_string(), None)]
        );
        assert_eq!(
            texts(&accepted.picked),
            [("Sell it.".to_string(), model.clone())]
        );
        assert!(accepted.local_only);
        let rejected = choice(request(Reject, &["a"], "I need it.")).unwrap();
        assert_eq!(rejected.pick, RecordedPick::NotMe);

        let ranked = choice(request(Ranking, &["b", "a"], "The bike is worth more.")).unwrap();
        assert_eq!(
            texts(&ranked.picked),
            [
                ("Keep it.".to_string(), model.clone()),
                ("Sell it.".to_string(), model)
            ]
        );

        // The app wrote the prompt of "Think harder", so the user's question is its parent's.
        let again = prompt_quotes(&session, &["again".to_string()]);
        assert_eq!(texts(&again), [("Sell the van?".to_string(), None)]);
        let both = ["a".to_string(), "again".to_string()];
        assert_eq!(prompt_quotes(&session, &both).len(), 1);
        assert!(include_str!("../../../src/stores/canvas.js").contains(THINK_HARDER_PROMPT));

        for (kind, tiles, reason) in [
            (Accept, vec!["a"], " "),
            (
                Accept,
                vec!["decision"],
                "Decision Mirror reflection marked useful",
            ),
            (Ranking, vec!["a", "decision"], "Clear"),
            (Correction, vec!["a"], "Wrong"),
            (Insight, vec!["a"], "Note"),
        ] {
            assert!(choice(request(kind, &tiles, reason)).is_none(), "{reason}");
        }
    }
}
