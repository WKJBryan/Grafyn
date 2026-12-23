use super::context::{resolve_prompt_context, ResolvedPromptContext};
use super::sealed_prediction::run_sealed_twin_prediction;
use super::shared::{
    append_canvas_trace, effective_model_ids, emit_to, resolve_model_route, route_prompt,
    ModelClient, ModelProviderRoute, ModelRoute,
};
use super::twin_prompt::TWIN_CONTEXT_VERSION;
use crate::models::canvas::{
    AddModelsRequest, CanvasSession, CanvasStreamEvent, ModelResponse, PromptRequest, PromptTile,
    PromptType, ResponseStatus, TileContextNote, TilePosition,
};
use crate::models::twin::{
    DecisionEpisodeCreate, PrimitiveDecisionAssessment, ReflectionCardCreate, TraceEventType,
    TwinContextRecord,
};
use crate::services::canvas_store::{CanvasStore, TileResponseUpdate};
use crate::services::openrouter::{ChatMessage, OpenRouterChatRequest};
use crate::services::twin::TwinStore;
use crate::AppState;
use chrono::{DateTime, Utc};
use futures::StreamExt;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tauri::State;
use tokio::sync::RwLock;

const EMPTY_MODEL_RESPONSE_ERROR: &str = "No response returned from model";

// LLM node layout constants
const LLM_NODE_WIDTH: f64 = 280.0;
const LLM_NODE_HEIGHT: f64 = 200.0;
const LLM_NODE_Y_STEP: f64 = 300.0; // height(200) + 100px gap for content overflow
const LLM_NODE_X_GAP: f64 = 80.0;

/// One tile's request, as sent to each model that answers it.
struct TileStream {
    client: ModelClient,
    route: ModelRoute,
    session_id: String,
    tile_id: String,
    messages: Vec<ChatMessage>,
    system_prompt: Option<String>,
    temperature: f64,
    reasoning_effort: String,
    web_search: bool,
    web_search_max_results: u32,
    context_notes: Vec<TileContextNote>,
}

impl TileStream {
    fn new(
        state: &AppState,
        route: ModelRoute,
        session_id: &str,
        tile_id: &str,
        request: &PromptRequest,
        context: &ResolvedPromptContext,
    ) -> Self {
        Self {
            client: ModelClient {
                provider: route.provider.clone(),
                openrouter: state.openrouter.clone(),
                ollama: state.ollama.clone(),
            },
            route,
            session_id: session_id.to_string(),
            tile_id: tile_id.to_string(),
            messages: context.messages.clone(),
            system_prompt: context.system_prompt.clone(),
            temperature: request.temperature,
            reasoning_effort: request.reasoning_effort.clone(),
            web_search: request.web_search,
            web_search_max_results: request.web_search_max_results,
            context_notes: context.context_notes.clone(),
        }
    }

    /// Stream one model's answer, chunk by chunk. An interrupted answer keeps its
    /// partial text and counts as an error.
    async fn stream_model(
        &self,
        model_id: String,
        emit: impl Fn(CanvasStreamEvent),
    ) -> TileResponseUpdate {
        let mut content = String::new();
        let mut cost_usd = None;
        let mut error = None;
        let model = self.route.model_for(&model_id);
        let request = OpenRouterChatRequest {
            model,
            messages: self.messages.clone(),
            system_prompt: self.system_prompt.as_deref(),
            temperature: Some(self.temperature),
            max_tokens: None,
            reasoning_effort: Some(self.reasoning_effort.as_str()),
            web_search: self.web_search,
            web_search_max_results: self.web_search_max_results,
        };

        match self.client.open_stream(request, &self.session_id).await {
            Ok(mut stream) => loop {
                match tokio::time::timeout(Duration::from_secs(60), stream.next()).await {
                    Ok(Some(Ok(update))) => {
                        if update.cost_usd.is_some() {
                            cost_usd = update.cost_usd;
                        }
                        if !update.content.is_empty() {
                            content.push_str(&update.content);
                            emit(CanvasStreamEvent::Chunk {
                                session_id: self.session_id.clone(),
                                tile_id: self.tile_id.clone(),
                                model_id: model_id.clone(),
                                chunk: update.content,
                            });
                        }
                    }
                    Ok(Some(Err(e))) => {
                        error = Some(e.to_string());
                        break;
                    }
                    Ok(None) => break, // Stream ended naturally
                    Err(_) => {
                        error = Some("Stream idle timeout (60s)".to_string());
                        break;
                    }
                }
            },
            Err(e) => error = Some(e.to_string()),
        }

        if error.is_none() && content.trim().is_empty() {
            content.clear();
            error = Some(EMPTY_MODEL_RESPONSE_ERROR.to_string());
        }

        TileResponseUpdate {
            model_name: model_name(model),
            provider: self.client.provider.as_str().to_string(),
            model_id,
            content,
            status: if error.is_some() {
                ResponseStatus::Error
            } else {
                ResponseStatus::Completed
            },
            error,
            cost_usd,
            context_notes: self.context_notes.clone(),
        }
    }

    /// Stream every model at once and save each answer as it finishes. Also
    /// returns when the first full answer reached the UI (the anchoring signal
    /// for decisions).
    async fn stream_models(
        self,
        model_ids: Vec<String>,
        canvas_store: &RwLock<CanvasStore>,
        emit: impl Fn(CanvasStreamEvent) + Clone + Send + 'static,
    ) -> (Vec<TileResponseUpdate>, Option<DateTime<Utc>>) {
        let stream = Arc::new(self);
        let mut join_set = tokio::task::JoinSet::new();
        for model_id in model_ids {
            let stream = stream.clone();
            let emit = emit.clone();
            join_set.spawn(async move { stream.stream_model(model_id, emit).await });
        }

        let mut results = Vec::new();
        let mut first_completed_at = None;
        while let Some(result) = join_set.join_next().await {
            if let Ok(update) = result {
                if first_completed_at.is_none() && update.status == ResponseStatus::Completed {
                    first_completed_at = Some(Utc::now());
                }
                stream.save_response(canvas_store, &update, &emit).await;
                results.push(update);
            }
        }
        (results, first_completed_at)
    }

    /// Save one streamed answer, then announce it. Complete or Error must be the
    /// model's last event: the UI stops listening there, so it would miss a save
    /// that fails later.
    async fn save_response(
        &self,
        canvas_store: &RwLock<CanvasStore>,
        update: &TileResponseUpdate,
        emit: &impl Fn(CanvasStreamEvent),
    ) {
        let saved = canvas_store.write().await.update_tile_response(
            &self.session_id,
            &self.tile_id,
            update.clone(),
        );
        let error = match saved {
            Ok(()) => {
                if update.status == ResponseStatus::Completed {
                    emit(CanvasStreamEvent::ContextNotes {
                        session_id: self.session_id.clone(),
                        tile_id: self.tile_id.clone(),
                        notes: update.context_notes.clone(),
                    });
                }
                emit(CanvasStreamEvent::SessionSaved {
                    session_id: self.session_id.clone(),
                });
                update.error.clone()
            }
            Err(error) => {
                log::error!(
                    "Failed to persist canvas tile '{}' response from '{}' for session '{}': {}",
                    self.tile_id,
                    update.model_id,
                    self.session_id,
                    error
                );
                Some(format!("Failed to save response: {}", error))
            }
        };
        emit(match error {
            Some(error) => CanvasStreamEvent::Error {
                session_id: self.session_id.clone(),
                tile_id: self.tile_id.clone(),
                model_id: update.model_id.clone(),
                error,
            },
            None => CanvasStreamEvent::Complete {
                session_id: self.session_id.clone(),
                tile_id: self.tile_id.clone(),
                model_id: update.model_id.clone(),
                cost_usd: update.cost_usd,
            },
        });
    }
}

/// Load the session and settle where a new prompt runs and which models answer it.
async fn open_prompt(
    state: &AppState,
    session_id: &str,
    request: &mut PromptRequest,
) -> Result<(CanvasSession, ModelRoute), String> {
    let session = {
        let mut store = state.canvas_store.write().await;
        store.get_session(session_id).map_err(|e| e.to_string())?
    };
    let settings = state.settings_service.read().await;
    let route = route_prompt(&session, request, settings.get())?;
    Ok((session, route))
}

/// Load a saved tile with its session and where its answers run.
async fn open_tile(
    state: &AppState,
    session_id: &str,
    tile_id: &str,
) -> Result<(CanvasSession, PromptTile, ModelRoute), String> {
    let session = {
        let mut store = state.canvas_store.write().await;
        store.get_session(session_id).map_err(|e| e.to_string())?
    };
    let tile = session
        .prompt_tiles
        .iter()
        .find(|t| t.id == tile_id)
        .ok_or_else(|| "Tile not found".to_string())?
        .clone();
    let settings = state.settings_service.read().await;
    let route = resolve_model_route(
        &tile.prompt_type,
        &tile.context_mode,
        tile.twin_llm_provider.as_deref(),
        settings.get(),
    )?;
    Ok((session, tile, route))
}

fn model_name(model_id: &str) -> String {
    model_id.split('/').next_back().unwrap_or(model_id).to_string()
}

/// An answer still to come, placed in its row next to the prompt.
fn pending_response(model_id: &str, prompt: &TilePosition, row: usize) -> ModelResponse {
    ModelResponse {
        model_id: model_id.to_string(),
        model_name: model_name(model_id),
        position: TilePosition {
            x: prompt.x + prompt.width + LLM_NODE_X_GAP,
            y: prompt.y + (row as f64) * LLM_NODE_Y_STEP,
            width: LLM_NODE_WIDTH,
            height: LLM_NODE_HEIGHT,
        },
        ..ModelResponse::default()
    }
}

/// Record when a decision's first answer reached the UI. The first stamp wins, so
/// add-model and regenerate only fill the gap where no earlier answer completed.
async fn stamp_first_answer(
    twin_store: &RwLock<TwinStore>,
    decision_episode_id: Option<&str>,
    first_completed_at: Option<DateTime<Utc>>,
) {
    if let (Some(id), Some(rendered_at)) = (decision_episode_id, first_completed_at) {
        let mut twin_store = twin_store.write().await;
        if let Err(error) = twin_store.mark_twin_answer_rendered(id, rendered_at) {
            log::warn!("Failed to stamp answer render time for {id}: {error}");
        }
    }
}

/// Send a prompt to multiple models with streaming responses via Tauri events.
/// Returns the tile_id immediately; actual responses stream via "canvas-stream" events.
#[tauri::command]
pub async fn send_prompt(
    window: tauri::Window,
    session_id: String,
    mut request: PromptRequest,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let tile_id = uuid::Uuid::new_v4().to_string();
    let now = Utc::now();
    let (mut session, route) = open_prompt(state.inner(), &session_id, &mut request).await?;
    let resolved_context =
        resolve_prompt_context(state.inner(), &mut session, &request, Some(&window)).await?;
    let decision_episode_id = if request.prompt_type == PromptType::Decision {
        Some(uuid::Uuid::new_v4().to_string())
    } else {
        None
    };

    let provider = route.provider.clone();
    let tile_stream = TileStream::new(
        state.inner(),
        route,
        &session_id,
        &tile_id,
        &request,
        &resolved_context,
    );

    let prompt_pos = request.position.clone().unwrap_or_default();
    let responses = request
        .models
        .iter()
        .enumerate()
        .map(|(row, model_id)| (model_id.clone(), pending_response(model_id, &prompt_pos, row)))
        .collect();

    // Create the tile (with context notes attached)
    let tile = PromptTile {
        id: tile_id.clone(),
        prompt_type: request.prompt_type.clone(),
        prompt: request.prompt.clone(),
        system_prompt: request.system_prompt.clone(),
        models: request.models.clone(),
        responses,
        position: prompt_pos,
        created_at: now,
        context_mode: request.context_mode,
        parent_tile_id: request.parent_tile_id,
        parent_model_id: request.parent_model_id,
        parent_debate_id: request.parent_debate_id.clone(),
        context_notes: resolved_context.context_notes.clone(),
        approved_twin_records: resolved_context.approved_twin_records.clone(),
        candidate_twin_records: resolved_context.candidate_twin_records.clone(),
        twin_answer_mode: request.twin_answer_mode.clone(),
        twin_llm_provider: request.twin_llm_provider.clone(),
        decision_metadata: request.decision_metadata.clone(),
        decision_episode_id: decision_episode_id.clone(),
        web_search: request.web_search,
        web_search_max_results: request.web_search_max_results,
        reasoning_effort: request.reasoning_effort.clone(),
        temperature: request.temperature,
    };

    // Save tile to session
    {
        let mut store = state.canvas_store.write().await;
        store
            .add_tile(&session_id, tile.clone())
            .map_err(|e| e.to_string())?;
    }

    if let Some(decision_episode_id) = decision_episode_id.clone() {
        let decision_metadata = request.decision_metadata.clone().unwrap_or_default();
        let decision = if decision_metadata.decision.trim().is_empty() {
            request.prompt.clone()
        } else {
            decision_metadata.decision
        };
        let recorded = state
            .twin_store
            .write()
            .await
            .record_decision_episode(DecisionEpisodeCreate {
                id: decision_episode_id,
                session_id: session_id.clone(),
                tile_id: tile_id.clone(),
                decision,
                options: decision_metadata.options,
                stakes: decision_metadata.stakes,
                initial_leaning: decision_metadata.initial_leaning,
                review_date: decision_metadata.review_date,
                repeat_of: decision_metadata.repeat_of,
                primitive_assessment: PrimitiveDecisionAssessment::default(),
                // Stamped on every decision episode — including non-Twin
                // context tiles — so attribution survives a failed or absent
                // hidden prediction call.
                context_version: Some(
                    resolved_context
                        .context_version
                        .clone()
                        .unwrap_or_else(|| TWIN_CONTEXT_VERSION.to_string()),
                ),
            });
        if let Err(error) = recorded {
            // Nothing will stream into this tile, so take it off the canvas again.
            let removed = state
                .canvas_store
                .write()
                .await
                .delete_tile(&session_id, &tile_id);
            if let Err(error) = removed {
                log::error!("Failed to remove unsent tile '{tile_id}': {error}");
            }
            return Err(error.to_string());
        }
    }

    let mut prompt_payload = payload(json!({
        "tile_id": tile.id.clone(),
        "prompt_type": tile.prompt_type.clone(),
        "decision_episode_id": tile.decision_episode_id.clone(),
        "decision_metadata": tile.decision_metadata.clone(),
        "prompt": tile.prompt.clone(),
        "models": tile.models.clone(),
        "context_mode": tile.context_mode.clone(),
        "parent_tile_id": tile.parent_tile_id.clone(),
        "parent_model_id": tile.parent_model_id.clone(),
        "parent_debate_id": tile.parent_debate_id.clone(),
        "context_note_ids": tile.context_notes.iter().map(|note| note.id.clone()).collect::<Vec<_>>(),
        "twin_answer_mode": tile.twin_answer_mode.clone(),
        "context_version": resolved_context.context_version.clone(),
        "web_search": tile.web_search,
        "web_search_max_results": tile.web_search_max_results,
    }));
    prompt_payload.extend(twin_source_ids(&resolved_context));
    append_canvas_trace(
        state.twin_store.clone(),
        &session_id,
        TraceEventType::PromptSubmitted,
        Value::Object(prompt_payload),
    )
    .await;

    let emit = emit_to(window);
    emit(CanvasStreamEvent::TileCreated {
        session_id: session_id.clone(),
        tile: Box::new(tile.clone()),
    });

    // Clone what we need for the spawned task
    let canvas_store_arc = state.canvas_store.clone();
    let twin_store_arc = state.twin_store.clone();
    let models = request.models.clone();
    let tile_id_clone = tile_id.clone();
    let session_id_clone = session_id.clone();
    let decision_episode_id_for_reflection = tile.decision_episode_id.clone();
    let reflection_note_ids = tile
        .context_notes
        .iter()
        .map(|note| note.id.clone())
        .collect::<Vec<_>>();
    let reflection_user_record_ids = tile
        .approved_twin_records
        .iter()
        .chain(tile.candidate_twin_records.iter())
        .map(|record| record.id.clone())
        .collect::<Vec<_>>();
    let reflection_constitution_item_ids = resolved_context
        .constitution_items
        .iter()
        .map(|item| item.id.clone())
        .collect::<Vec<_>>();
    let reflection_action_gap_ids = resolved_context
        .action_gaps
        .iter()
        .map(|gap| gap.id.clone())
        .collect::<Vec<_>>();

    // Spawn async task for streaming (doesn't block the IPC response)
    tauri::async_runtime::spawn(async move {
        let (results, first_completed_at) = tile_stream
            .stream_models(models, &canvas_store_arc, emit)
            .await;

        append_model_result_traces(
            twin_store_arc.clone(),
            &session_id_clone,
            &tile_id_clone,
            "send_prompt",
            &results,
        )
        .await;

        stamp_first_answer(
            &twin_store_arc,
            decision_episode_id_for_reflection.as_deref(),
            first_completed_at,
        )
        .await;
        if let Some(decision_episode_id) = decision_episode_id_for_reflection {
            let mut twin_store = twin_store_arc.write().await;
            for update in &results {
                if update.status != ResponseStatus::Completed {
                    continue;
                }

                let _ = twin_store.record_reflection_card(ReflectionCardCreate {
                    decision_episode_id: decision_episode_id.clone(),
                    session_id: session_id_clone.clone(),
                    tile_id: tile_id_clone.clone(),
                    model_id: update.model_id.clone(),
                    content: update.content.clone(),
                    cited_note_ids: reflection_note_ids.clone(),
                    cited_user_record_ids: reflection_user_record_ids.clone(),
                    cited_constitution_item_ids: reflection_constitution_item_ids.clone(),
                    cited_action_gap_ids: reflection_action_gap_ids.clone(),
                    evidence_packet: None,
                });
            }
        }
    });

    // Sealed twin prediction: one hidden, non-streaming call per decision
    // episode with at least two options. Fire-and-forget in its own task —
    // it never emits canvas-stream events and cannot block or fail the
    // visible flow above.
    if let Some(episode_id) = tile.decision_episode_id.clone() {
        let metadata = tile.decision_metadata.clone().unwrap_or_default();
        if metadata.options.len() >= 2 {
            let prediction_model = match provider {
                ModelProviderRoute::Ollama => tile.models.first().cloned().unwrap_or_default(),
                ModelProviderRoute::OpenRouter => {
                    let settings = state.settings_service.read().await;
                    settings.get().llm_model.clone()
                }
            };
            let decision = if metadata.decision.trim().is_empty() {
                tile.prompt.clone()
            } else {
                metadata.decision.clone()
            };
            let context_version = resolved_context
                .context_version
                .clone()
                .unwrap_or_else(|| TWIN_CONTEXT_VERSION.to_string());
            let shadow_predictions_enabled = state
                .settings_service
                .read()
                .await
                .get()
                .twin_shadow_predictions_enabled;
            tauri::async_runtime::spawn(run_sealed_twin_prediction(
                state.twin_store.clone(),
                ModelClient {
                    provider,
                    openrouter: state.openrouter.clone(),
                    ollama: state.ollama.clone(),
                },
                prediction_model,
                session_id.clone(),
                episode_id,
                tile.prompt.clone(),
                decision,
                metadata.options.clone(),
                metadata.stakes.clone(),
                resolved_context.twin_context_prompt.clone(),
                context_version,
                tile.decision_metadata.clone(),
                shadow_predictions_enabled,
            ));
        }
    }

    Ok(tile_id)
}

/// Add new models to an existing tile (same prompt, new model responses)
#[tauri::command]
pub async fn add_models_to_tile(
    window: tauri::Window,
    session_id: String,
    tile_id: String,
    request: AddModelsRequest,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let (mut session, tile, route) = open_tile(state.inner(), &session_id, &tile_id).await?;
    let model_ids = effective_model_ids(&route, &request.model_ids);
    let prompt_request = prompt_request_from_tile(&tile, model_ids.clone());
    let resolved_context = resolve_prompt_context(
        state.inner(),
        &mut session,
        &prompt_request,
        Some(&window),
    )
    .await?;

    // Add initial pending responses and notify frontend before streaming
    let mut new_responses: HashMap<String, ModelResponse> = HashMap::new();
    {
        let mut store = state.canvas_store.write().await;
        let mut session = store.get_session(&session_id).map_err(|e| e.to_string())?;
        if let Some(t) = session.prompt_tiles.iter_mut().find(|t| t.id == tile_id) {
            for (i, model_id) in model_ids.iter().enumerate() {
                let row = tile.responses.len() + i;
                let response = pending_response(model_id, &tile.position, row);
                new_responses.insert(model_id.clone(), response.clone());
                t.models.push(model_id.clone());
                t.responses.insert(model_id.clone(), response);
            }
            session.updated_at = Utc::now();
            store.save_session(&session).map_err(|e| e.to_string())?;
        }
    }

    // Notify frontend about new responses before streaming starts
    let emit = emit_to(window);
    emit(CanvasStreamEvent::ModelsAdded {
        session_id: session_id.clone(),
        tile_id: tile_id.clone(),
        responses: new_responses,
    });

    // Before any answer: a click on one reads the sources of its prompt from this event.
    let mut added = payload(json!({
        "tile_id": tile_id.clone(),
        "model_ids": model_ids.clone(),
    }));
    added.extend(twin_source_ids(&resolved_context));
    append_canvas_trace(
        state.twin_store.clone(),
        &session_id,
        TraceEventType::ModelsAdded,
        Value::Object(added),
    )
    .await;

    // Spawn streaming task
    let tile_stream = TileStream::new(
        state.inner(),
        route,
        &session_id,
        &tile_id,
        &prompt_request,
        &resolved_context,
    );
    let canvas_store_arc = state.canvas_store.clone();
    let twin_store_arc = state.twin_store.clone();
    let decision_episode_id = tile.decision_episode_id.clone();

    tauri::async_runtime::spawn(async move {
        let (results, first_completed_at) = tile_stream
            .stream_models(model_ids, &canvas_store_arc, emit)
            .await;

        append_model_result_traces(
            twin_store_arc.clone(),
            &session_id,
            &tile_id,
            "add_models_to_tile",
            &results,
        )
        .await;

        stamp_first_answer(
            &twin_store_arc,
            decision_episode_id.as_deref(),
            first_completed_at,
        )
        .await;
    });

    Ok(())
}

/// Regenerate a single model's response
#[tauri::command]
pub async fn regenerate_response(
    window: tauri::Window,
    session_id: String,
    tile_id: String,
    model_id: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let (mut session, tile, route) = open_tile(state.inner(), &session_id, &tile_id).await?;
    if !tile.responses.contains_key(&model_id) {
        return Err("Response not found".to_string());
    }

    let request = prompt_request_from_tile(&tile, vec![model_id.clone()]);
    let resolved_context = resolve_prompt_context(
        state.inner(),
        &mut session,
        &request,
        Some(&window),
    )
    .await?;

    let tile_stream = TileStream::new(
        state.inner(),
        route,
        &session_id,
        &tile_id,
        &request,
        &resolved_context,
    );
    let canvas_store_arc = state.canvas_store.clone();
    let twin_store_arc = state.twin_store.clone();
    let decision_episode_id = tile.decision_episode_id.clone();
    let source_ids = twin_source_ids(&resolved_context);

    tauri::async_runtime::spawn(async move {
        let (results, first_completed_at) = tile_stream
            .stream_models(vec![model_id], &canvas_store_arc, emit_to(window))
            .await;

        for update in &results {
            let mut regenerated = payload(json!({
                "tile_id": tile_id.clone(),
                "model_id": update.model_id.clone(),
                "model_name": update.model_name.clone(),
                "status": update.status.clone(),
                "error": update.error.clone(),
                "content": update.content.clone(),
            }));
            regenerated.extend(source_ids.clone());
            append_canvas_trace(
                twin_store_arc.clone(),
                &session_id,
                TraceEventType::ResponseRegenerated,
                Value::Object(regenerated),
            )
            .await;
        }

        stamp_first_answer(
            &twin_store_arc,
            decision_episode_id.as_deref(),
            first_completed_at,
        )
        .await;
    });

    Ok(())
}

fn payload(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(fields) => fields,
        _ => Map::new(),
    }
}

/// The ids of a prompt's twin sources, for its event. `prompt_sources` in
/// `services/twin/export.rs` reads them: what is private later must not leave through an answer.
fn twin_source_ids(context: &ResolvedPromptContext) -> Map<String, Value> {
    let ids_of = |records: &[TwinContextRecord]| {
        let ids = records.iter().map(|record| record.id.clone());
        ids.collect::<Vec<_>>()
    };
    let items = context.constitution_items.iter();
    let gaps = context.action_gaps.iter();
    payload(json!({
        "approved_twin_record_ids": ids_of(&context.approved_twin_records),
        "candidate_twin_record_ids": ids_of(&context.candidate_twin_records),
        "constitution_item_ids": items.map(|item| item.id.clone()).collect::<Vec<_>>(),
        "action_gap_ids": gaps.map(|gap| gap.id.clone()).collect::<Vec<_>>(),
        "decision_case_ids": context.decision_case_ids.clone(),
        "belief_change_ids": context.belief_change_ids.clone(),
    }))
}

fn prompt_request_from_tile(tile: &PromptTile, models: Vec<String>) -> PromptRequest {
    PromptRequest {
        prompt: tile.prompt.clone(),
        prompt_type: tile.prompt_type.clone(),
        system_prompt: tile.system_prompt.clone(),
        models,
        position: None,
        context_mode: tile.context_mode.clone(),
        twin_answer_mode: tile.twin_answer_mode.clone(),
        twin_llm_provider: tile.twin_llm_provider.clone(),
        decision_metadata: tile.decision_metadata.clone(),
        decision_episode_id: tile.decision_episode_id.clone(),
        parent_tile_id: tile.parent_tile_id.clone(),
        parent_model_id: tile.parent_model_id.clone(),
        parent_debate_id: tile.parent_debate_id.clone(),
        temperature: tile.temperature,
        web_search: tile.web_search,
        web_search_max_results: tile.web_search_max_results,
        reasoning_effort: tile.reasoning_effort.clone(),
    }
}

async fn append_model_result_traces(
    twin_store_arc: Arc<RwLock<TwinStore>>,
    session_id: &str,
    tile_id: &str,
    trigger: &str,
    results: &[TileResponseUpdate],
) {
    for update in results {
        let event_type = if update.status == ResponseStatus::Error {
            TraceEventType::ResponseErrored
        } else {
            TraceEventType::ResponseCompleted
        };

        append_canvas_trace(
            twin_store_arc.clone(),
            session_id,
            event_type,
            json!({
                "tile_id": tile_id,
                "model_id": update.model_id,
                "trigger": trigger,
                "status": update.status,
                "content": update.content,
                "error": update.error,
            }),
        )
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::canvas::test_support::{
        build_root_request, build_session, build_tile, ollama_client,
    };
    use crate::commands::commit_note_write_tests::build_test_state;
    use crate::models::canvas::{ContextMode, TwinAnswerMode};
    use crate::services::openrouter::test_http;
    use crate::services::twin::shared::TWIN_SOURCE_KEYS;

    /// `prompt_sources` reads each of these; one it misses would let a private source out.
    #[tokio::test]
    async fn a_prompt_event_names_the_sources_the_export_looks_for() {
        let (state, _vault, _data) = build_test_state();
        let mut session = build_session(Vec::new());
        let request = build_root_request("Move?", ContextMode::None);
        let context = resolve_prompt_context(&state, &mut session, &request, None)
            .await
            .unwrap();
        let ids = twin_source_ids(&context);
        assert_eq!(ids.len(), TWIN_SOURCE_KEYS.len());
        assert!(TWIN_SOURCE_KEYS.iter().all(|key| ids[*key].is_array()));
    }

    fn tile_stream(url: String) -> TileStream {
        TileStream {
            client: ollama_client(url),
            route: ModelRoute {
                provider: ModelProviderRoute::Ollama,
                model_ids: vec!["llama3.1:8b".to_string()],
            },
            session_id: "session".to_string(),
            tile_id: "tile".to_string(),
            messages: Vec::new(),
            system_prompt: None,
            temperature: 0.7,
            reasoning_effort: "none".to_string(),
            web_search: false,
            web_search_max_results: 5,
            context_notes: vec![note("new-note")],
        }
    }

    fn note(id: &str) -> TileContextNote {
        serde_json::from_value(json!({ "id": id, "title": id, "snippet": "", "score": 1.0 }))
            .unwrap()
    }

    /// Stream one Ollama answer made of these NDJSON lines.
    async fn stream_body(body: &'static str) -> (TileResponseUpdate, Vec<CanvasStreamEvent>) {
        let dir = tempfile::tempdir().unwrap();
        let (url, _server) = test_http::serve(vec![(200, body)]);
        let mut stream = tile_stream(url);
        let tile = build_tile("tile", "Prompt", "llama3.1:8b", "", None, None);
        let store = store_with_tile(dir.path(), &mut stream, tile);
        let (events, emit) = recorder();
        let (mut results, _) = stream
            .stream_models(vec!["llama3.1:8b".to_string()], &store, emit)
            .await;
        let events = events.lock().unwrap().clone();
        (results.remove(0), events)
    }

    #[tokio::test]
    async fn interrupted_stream_keeps_partial_text_and_is_an_error() {
        let (update, events) = stream_body(
            "{\"message\":{\"role\":\"assistant\",\"content\":\"abc\"},\"done\":false}\n{\"error\":\"boom\"}\n",
        )
        .await;

        assert_eq!(update.content, "abc");
        assert_eq!(update.status, ResponseStatus::Error);
        assert!(update.error.unwrap().contains("boom"));
        assert!(matches!(
            events.as_slice(),
            [
                CanvasStreamEvent::Chunk { chunk, .. },
                CanvasStreamEvent::SessionSaved { .. },
                CanvasStreamEvent::Error { .. }
            ] if chunk == "abc"
        ));
    }

    #[test]
    fn test_prompt_request_from_tile_preserves_web_search_settings() {
        let tile = PromptTile {
            web_search: true,
            web_search_max_results: 8,
            reasoning_effort: "high".to_string(),
            temperature: 0.3,
            ..build_tile("tile-1", "Prompt", "openai/gpt-4", "Response", None, None)
        };

        let request = prompt_request_from_tile(&tile, vec!["openai/gpt-4".to_string()]);

        assert!(request.web_search);
        assert_eq!(request.web_search_max_results, 8);
        assert_eq!(request.temperature, 0.3);
        assert_eq!(request.reasoning_effort, "high");
    }

    #[test]
    fn test_prompt_request_from_tile_preserves_twin_settings() {
        let tile = PromptTile {
            context_mode: ContextMode::Twin,
            twin_answer_mode: TwinAnswerMode::Simulation,
            twin_llm_provider: Some("ollama".to_string()),
            decision_episode_id: Some("decision-1".to_string()),
            ..build_tile("tile-1", "Prompt", "openai/gpt-4", "Response", None, None)
        };

        let request = prompt_request_from_tile(&tile, vec!["openai/gpt-4".to_string()]);

        assert_eq!(request.context_mode, ContextMode::Twin);
        assert_eq!(request.twin_answer_mode, TwinAnswerMode::Simulation);
        assert_eq!(request.twin_llm_provider.as_deref(), Some("ollama"));
        assert_eq!(request.decision_episode_id.as_deref(), Some("decision-1"));
    }

    #[tokio::test]
    async fn a_new_prompt_stays_on_the_runtime_of_the_answer_it_replies_to() {
        let (state, _vault, _data) = build_test_state();
        let parent = PromptTile {
            context_mode: ContextMode::Twin,
            twin_llm_provider: Some("ollama".to_string()),
            ..build_tile("parent", "Prompt", "llama3.1:8b", "Private", None, None)
        };
        let session_id = {
            let mut store = state.canvas_store.write().await;
            let create = serde_json::from_value(json!({ "title": "Session" })).unwrap();
            let session = store.create_session(create).unwrap();
            store.add_tile(&session.id, parent).unwrap();
            session.id
        };
        let mut request: PromptRequest = serde_json::from_value(json!({
            "prompt": "Next",
            "models": ["llama3.1:8b"],
            "parent_tile_id": "parent",
            "parent_model_id": "llama3.1:8b",
        }))
        .unwrap();

        // The default settings answer in the cloud and name no Ollama model, and a
        // test cannot change them without writing the real settings file.
        let error = open_prompt(&state, &session_id, &mut request)
            .await
            .map(|(_, provider)| provider)
            .unwrap_err();

        assert!(error.contains("Select an Ollama model"), "{error}");
    }

    #[tokio::test]
    async fn blank_stream_is_an_error() {
        let (update, events) = stream_body(
            "{\"message\":{\"role\":\"assistant\",\"content\":\"  \\n\"},\"done\":false}\n{\"done\":true}\n",
        )
        .await;

        assert_eq!(update.model_id, "llama3.1:8b");
        assert_eq!(update.content, "");
        assert_eq!(update.status, ResponseStatus::Error);
        assert_eq!(update.error.as_deref(), Some(EMPTY_MODEL_RESPONSE_ERROR));
        assert!(matches!(
            events.last(),
            Some(CanvasStreamEvent::Error { .. })
        ));
    }

    #[tokio::test]
    async fn finished_stream_is_completed() {
        let (update, events) = stream_body(
            "{\"message\":{\"role\":\"assistant\",\"content\":\"Answer\"},\"done\":false}\n{\"done\":true}\n",
        )
        .await;

        assert_eq!(update.status, ResponseStatus::Completed);
        assert_eq!(update.error, None);
        assert_eq!(update.content, "Answer");
        assert!(matches!(
            events.last(),
            Some(CanvasStreamEvent::Complete { .. })
        ));
    }

    type Events = Arc<std::sync::Mutex<Vec<CanvasStreamEvent>>>;

    fn recorder() -> (Events, impl Fn(CanvasStreamEvent) + Clone + Send + 'static) {
        let events = Events::default();
        let sink = events.clone();
        (events, move |event| sink.lock().unwrap().push(event))
    }

    /// A store holding one tile named "tile", with `stream` pointed at it.
    fn store_with_tile(
        dir: &std::path::Path,
        stream: &mut TileStream,
        tile: PromptTile,
    ) -> RwLock<CanvasStore> {
        let mut store = CanvasStore::new(dir.to_path_buf());
        let session = store
            .create_session(crate::models::canvas::SessionCreate {
                title: "Session".to_string(),
                description: None,
                tags: Vec::new(),
            })
            .unwrap();
        store.add_tile(&session.id, tile).unwrap();
        stream.session_id = session.id;
        RwLock::new(store)
    }

    async fn saved_response(
        store: &RwLock<CanvasStore>,
        session_id: &str,
        model_id: &str,
    ) -> ModelResponse {
        let session = store.write().await.get_session(session_id).unwrap();
        session.prompt_tiles[0].responses[model_id].clone()
    }

    #[tokio::test]
    async fn failed_regenerate_keeps_the_saved_answer() {
        let dir = tempfile::tempdir().unwrap();
        let (url, _server) = test_http::serve(vec![(
            200,
            "{\"message\":{\"role\":\"assistant\",\"content\":\"new\"},\"done\":false}\n{\"error\":\"boom\"}\n",
        )]);
        let mut stream = tile_stream(url);
        let tile = PromptTile {
            context_notes: vec![note("old-note")],
            ..build_tile("tile", "Prompt", "a", "Old answer", None, None)
        };
        let store = store_with_tile(dir.path(), &mut stream, tile);
        let session_id = stream.session_id.clone();
        let (events, emit) = recorder();

        let (results, _) = stream
            .stream_models(vec!["a".to_string()], &store, emit)
            .await;

        assert_eq!(results[0].status, ResponseStatus::Error);
        assert!(matches!(
            events.lock().unwrap().last(),
            Some(CanvasStreamEvent::Error { .. })
        ));
        let saved = saved_response(&store, &session_id, "a").await;
        assert_eq!(saved.content, "Old answer");
        assert_eq!(saved.status, ResponseStatus::Completed);
        let session = store.write().await.get_session(&session_id).unwrap();
        assert_eq!(session.prompt_tiles[0].context_notes[0].id, "old-note");
    }

    #[tokio::test]
    async fn a_new_answer_and_its_notes_are_on_disk_before_its_last_event() {
        let dir = tempfile::tempdir().unwrap();
        let (url, _server) = test_http::serve(vec![(
            200,
            "{\"message\":{\"role\":\"assistant\",\"content\":\"New answer\"},\"done\":false}\n{\"done\":true}\n",
        )]);
        let mut stream = tile_stream(url);
        let tile = PromptTile {
            context_notes: vec![note("old-note")],
            ..build_tile("tile", "Prompt", "a", "Old answer", None, None)
        };
        let store = store_with_tile(dir.path(), &mut stream, tile);
        let file = dir.path().join(format!("{}.json", stream.session_id));
        let (events, emit) = recorder();
        let on_disk = Arc::new(std::sync::Mutex::new(None));
        let seen = on_disk.clone();

        stream
            .stream_models(vec!["a".to_string()], &store, move |event| {
                if matches!(event, CanvasStreamEvent::Complete { .. }) {
                    *seen.lock().unwrap() = Some(std::fs::read_to_string(&file).unwrap());
                }
                emit(event);
            })
            .await;

        let events = events.lock().unwrap();
        assert!(
            matches!(
                events.as_slice(),
                [
                    CanvasStreamEvent::Chunk { .. },
                    CanvasStreamEvent::ContextNotes { tile_id, notes, .. },
                    CanvasStreamEvent::SessionSaved { .. },
                    CanvasStreamEvent::Complete { .. }
                ] if tile_id == "tile" && notes.len() == 1 && notes[0].id == "new-note"
            ),
            "{events:?}"
        );
        let on_disk = on_disk.lock().unwrap().take().unwrap();
        assert!(on_disk.contains("New answer") && on_disk.contains("new-note"));
        assert!(!on_disk.contains("old-note"));
    }

    #[tokio::test]
    async fn the_local_model_answers_again_for_an_old_cloud_answer() {
        let dir = tempfile::tempdir().unwrap();
        let (url, server) = test_http::serve(vec![(
            200,
            "{\"message\":{\"role\":\"assistant\",\"content\":\"New\"},\"done\":false}\n{\"done\":true}\n",
        )]);
        let mut stream = tile_stream(url);
        let cloud = "openai/gpt-4o";
        let tile = build_tile("tile", "Prompt", cloud, "Old", None, None);
        let store = store_with_tile(dir.path(), &mut stream, tile);
        let session_id = stream.session_id.clone();
        let (events, emit) = recorder();

        stream
            .stream_models(vec![cloud.to_string()], &store, emit)
            .await;

        let asked = server.join().unwrap().remove(0);
        assert!(asked.contains("\"model\":\"llama3.1:8b\""), "{asked}");
        assert!(matches!(
            events.lock().unwrap().last(),
            Some(CanvasStreamEvent::Complete { model_id, .. }) if model_id == cloud
        ));
        let saved = saved_response(&store, &session_id, cloud).await;
        assert_eq!(saved.content, "New");
        assert_eq!(saved.model_name, "llama3.1:8b");
    }

    #[tokio::test]
    async fn an_answer_that_cannot_be_saved_ends_in_one_error() {
        let dir = tempfile::tempdir().unwrap();
        let data_path = dir.path().join("canvas");
        let (url, _server) = test_http::serve(vec![(
            200,
            "{\"message\":{\"role\":\"assistant\",\"content\":\"Answer\"},\"done\":false}\n{\"done\":true}\n",
        )]);
        let mut stream = tile_stream(url);
        let tile = build_tile("tile", "Prompt", "a", "", None, None);
        let store = store_with_tile(&data_path, &mut stream, tile);
        // A file where the data folder was makes every write fail.
        std::fs::remove_dir_all(&data_path).unwrap();
        std::fs::write(&data_path, "").unwrap();
        let (events, emit) = recorder();

        stream
            .stream_models(vec!["a".to_string()], &store, emit)
            .await;

        let events = events.lock().unwrap();
        assert!(
            matches!(
                events.as_slice(),
                [CanvasStreamEvent::Chunk { .. }, CanvasStreamEvent::Error { error, .. }]
                    if error.starts_with("Failed to save response")
            ),
            "{events:?}"
        );
    }

    #[tokio::test]
    async fn each_answer_is_saved_while_the_others_still_stream() {
        use std::io::{Read, Write};
        let dir = tempfile::tempdir().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut stream = tile_stream(format!("http://{}", listener.local_addr().unwrap()));
        // Cut off the first request after some text; never answer the second.
        let server = tokio::task::spawn_blocking(move || {
            let mut first = listener.accept().unwrap().0;
            let second = listener.accept().unwrap().0;
            // hyper drops a connection that answers before it was asked.
            assert!(first.read(&mut [0; 4096]).unwrap() > 0);
            let body = "{\"message\":{\"role\":\"assistant\",\"content\":\"abc\"},\"done\":false}\n{\"error\":\"boom\"}\n";
            write!(
                first,
                "HTTP/1.1 200 Test\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            (first, second)
        });
        let pending = |model: &str| ModelResponse {
            model_id: model.to_string(),
            status: ResponseStatus::Pending,
            ..ModelResponse::default()
        };
        let tile = PromptTile {
            id: "tile".to_string(),
            responses: HashMap::from(["a", "b"].map(|model| (model.to_string(), pending(model)))),
            ..PromptTile::default()
        };
        let store = store_with_tile(dir.path(), &mut stream, tile);
        let session_id = stream.session_id.clone();
        let (_events, emit) = recorder();

        let running =
            stream.stream_models(vec!["a".to_string(), "b".to_string()], &store, emit);
        let finished = tokio::time::timeout(Duration::from_secs(2), running).await;

        assert!(finished.is_err(), "the second model should still be waiting");
        let _connections = server.await.unwrap();
        let mut saved = Vec::new();
        for model in ["a", "b"] {
            let response = saved_response(&store, &session_id, model).await;
            saved.push((response.status, response.content));
        }
        assert!(
            saved.contains(&(ResponseStatus::Error, "abc".to_string())),
            "{saved:?}"
        );
        assert!(saved.contains(&(ResponseStatus::Pending, String::new())));
    }
}
