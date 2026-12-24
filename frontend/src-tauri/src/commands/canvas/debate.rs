//! Canvas debates: moderated, turn-taking arguments between models.
//!
//! A debate runs like this:
//! 1. The moderator (the configured chair model, not a participant) frames the
//!    question and assigns each speaker a side, drawn from their first answer.
//! 2. Each round, speakers go one at a time. Every turn names one opponent,
//!    quotes one of their claims, and attacks or concedes it in under 150
//!    words, then reports whether its position held, moved, or conceded.
//! 3. Between rounds the moderator names the crux, asks a pointed question,
//!    and picks who speaks next.
//! 4. The debate stops when nobody moved for a full round, when only one side
//!    is left standing, or at the round cap. The moderator then writes a
//!    recap that leaves the verdict to the person.
//! 5. The person picks the side that convinced them and why
//!    (`record_debate_verdict`), which is captured as twin evidence.
//!
//! Prompts, parsing, and the stopping rule live in `services::debate` so they
//! can be tested without a model.

use super::shared::{
    append_canvas_trace, effective_model_ids, emit_to, has_local_answers, route_for_tiles,
    ModelClient, ModelProviderRoute,
};
use crate::commands::twin::prompt_quotes;
use crate::models::canvas::{
    CanvasSession, CanvasStreamEvent, Debate, DebateContinueRequest, DebateResponse, DebateRound,
    DebateStance, DebateStartRequest, DebateVerdict, DebateVerdictRequest, PromptType,
    TilePosition,
};
use crate::models::settings::UserSettings;
use crate::models::twin::{
    CaseQuote, EvidenceRef, PromotionState, RecordOrigin, RecordedChoice, RecordedPick, TraceEvent,
    TraceEventType, UserRecordCreate, UserRecordKind,
};
use crate::services::canvas_store::CanvasStore;
use crate::services::debate::{self as logic, PositionMove, TurnContext};
use crate::services::openrouter::{ChatMessage, OpenRouterChatRequest};
use crate::services::settings::SettingsService;
use crate::services::twin::shared::excerpt;
use crate::AppState;
use chrono::Utc;
use futures::StreamExt;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tauri::State;
use tokio::sync::RwLock;

const TURN_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

/// The source prompt and each participant's first answer, as the opening
/// statements of the debate.
fn build_source_content(session: &CanvasSession, tile_ids: &[String], models: &[String]) -> String {
    let mut source = String::new();
    for tile_id in tile_ids {
        if let Some(tile) = session.prompt_tiles.iter().find(|t| &t.id == tile_id) {
            source.push_str(&format!("Prompt: {}\n", tile.prompt));
            for model_id in models {
                if let Some(resp) = tile.responses.get(model_id) {
                    source.push_str(&format!(
                        "{} answered: {}\n",
                        resp.model_name,
                        logic::truncate_chars(resp.content.trim(), logic::OPENING_ANSWER_CHAR_CAP)
                    ));
                }
            }
        }
    }
    source
}

/// Everything a running debate task needs.
struct DebateRuntime {
    emit: Box<dyn Fn(CanvasStreamEvent) + Send + Sync>,
    session_id: String,
    debate_id: String,
    client: ModelClient,
    canvas_store: Arc<RwLock<CanvasStore>>,
    reasoning_effort: String,
    /// The moderator. `None` when no chair model is configured; the debate
    /// then runs on fallback sides with no moderator notes.
    chair_model: Option<String>,
}

struct TurnResult {
    content: String,
    cost_usd: Option<f64>,
    failed: bool,
}

impl DebateRuntime {
    fn emit(&self, event: CanvasStreamEvent) {
        (self.emit)(event);
    }

    fn emit_complete(&self) {
        self.emit(CanvasStreamEvent::DebateComplete {
            session_id: self.session_id.clone(),
            debate_id: self.debate_id.clone(),
        });
    }

    fn emit_turn_error(&self, model_id: &str, round_number: u32, error: String) {
        self.emit(CanvasStreamEvent::DebateError {
            session_id: self.session_id.clone(),
            debate_id: self.debate_id.clone(),
            model_id: model_id.to_string(),
            error,
            round_number,
        });
    }

    /// Stream one speaker's turn to the UI and return the full text.
    async fn stream_turn(&self, model_id: &str, prompt: String, round_number: u32) -> TurnResult {
        self.emit(CanvasStreamEvent::DebateTurnStart {
            session_id: self.session_id.clone(),
            debate_id: self.debate_id.clone(),
            model_id: model_id.to_string(),
            round_number,
        });

        let mut result = TurnResult {
            content: String::new(),
            cost_usd: None,
            failed: false,
        };
        let request = OpenRouterChatRequest {
            model: model_id,
            messages: vec![ChatMessage {
                role: "user".to_string(),
                content: prompt,
            }],
            system_prompt: None,
            temperature: Some(0.7),
            max_tokens: None,
            reasoning_effort: Some(self.reasoning_effort.as_str()),
            web_search: false,
            web_search_max_results: 5,
        };
        match self.client.open_stream(request, &self.session_id).await {
            Ok(mut stream) => loop {
                match tokio::time::timeout(TURN_IDLE_TIMEOUT, stream.next()).await {
                    Ok(Some(Ok(update))) => {
                        if update.cost_usd.is_some() {
                            result.cost_usd = update.cost_usd;
                        }
                        if !update.content.is_empty() {
                            result.content.push_str(&update.content);
                            self.emit(CanvasStreamEvent::DebateChunk {
                                session_id: self.session_id.clone(),
                                debate_id: self.debate_id.clone(),
                                model_id: model_id.to_string(),
                                chunk: update.content,
                                round_number,
                            });
                        }
                    }
                    Ok(Some(Err(error))) => {
                        self.emit_turn_error(model_id, round_number, error.to_string());
                        result.failed = true;
                        break;
                    }
                    Ok(None) => break,
                    Err(_) => {
                        self.emit_turn_error(
                            model_id,
                            round_number,
                            "Stream idle timeout (60s)".to_string(),
                        );
                        result.failed = true;
                        break;
                    }
                }
            },
            Err(error) => {
                self.emit_turn_error(model_id, round_number, error.to_string());
                result.failed = true;
            }
        }

        self.emit(CanvasStreamEvent::ModelComplete {
            session_id: self.session_id.clone(),
            debate_id: self.debate_id.clone(),
            model_id: model_id.to_string(),
            round_number,
            cost_usd: result.cost_usd,
        });
        result
    }

    /// One non-streamed call to the moderator.
    async fn ask_chair(
        &self,
        prompt: String,
        max_tokens: u32,
        round_number: u32,
    ) -> Option<String> {
        let model = self.chair_model.clone()?;
        self.emit(CanvasStreamEvent::DebateModerating {
            session_id: self.session_id.clone(),
            debate_id: self.debate_id.clone(),
            round_number,
        });
        let result = self
            .client
            .complete(OpenRouterChatRequest {
                model: &model,
                messages: vec![ChatMessage {
                    role: "user".to_string(),
                    content: prompt,
                }],
                system_prompt: None,
                temperature: Some(0.3),
                max_tokens: Some(max_tokens),
                reasoning_effort: Some("none"),
                web_search: false,
                web_search_max_results: 0,
            })
            .await
            .map(|completion| completion.content);
        match result {
            Ok(text) if !text.trim().is_empty() => Some(text),
            Ok(_) => None,
            Err(error) => {
                log::warn!("Debate moderator call failed: {error}");
                None
            }
        }
    }

    /// Save the debate and push the new state to the UI. When the save failed,
    /// reports the error, ends the debate and returns false.
    async fn persist(&self, debate: &Debate, round_number: u32) -> bool {
        let saved = {
            let mut store = self.canvas_store.write().await;
            store.update_debate(&self.session_id, debate)
        };
        match saved {
            Ok(()) => {
                self.emit(CanvasStreamEvent::DebateUpdated {
                    session_id: self.session_id.clone(),
                    debate_id: self.debate_id.clone(),
                    debate: debate.clone(),
                });
                true
            }
            Err(error) => {
                self.emit_persist_error(debate, round_number, &error);
                // Every caller stops here, so the debate must not stay live in the
                // cached session either.
                let ended = Debate {
                    status: "completed".to_string(),
                    stop_reason: debate.stop_reason.clone().or(Some("error".to_string())),
                    ..debate.clone()
                };
                let _ = self
                    .canvas_store
                    .write()
                    .await
                    .update_debate(&self.session_id, &ended);
                self.emit_complete();
                false
            }
        }
    }

    /// Emits a `DebateError` per speaker in the last round so the UI has
    /// something concrete to render.
    fn emit_persist_error(&self, debate: &Debate, round_number: u32, error: &anyhow::Error) {
        log::error!(
            "Failed to persist debate '{}' round {} for session '{}': {}",
            self.debate_id,
            round_number,
            self.session_id,
            error
        );

        let model_ids: Vec<String> = debate
            .rounds
            .last()
            .map(|round| round.responses.iter().map(|r| r.model_id.clone()).collect())
            .unwrap_or_default();
        let message = format!("Failed to save debate round: {}", error);
        let targets = if model_ids.is_empty() {
            vec!["system".to_string()]
        } else {
            model_ids
        };
        for model_id in targets {
            self.emit_turn_error(&model_id, round_number, message.clone());
        }
    }

    /// The moderator frames the question and assigns sides. Falls back to
    /// generic for/against sides when the moderator is unavailable.
    async fn frame(&self, debate: &mut Debate, source_content: &str) -> Option<usize> {
        if debate.stances.is_empty() {
            debate.stances = logic::initial_stances(&debate.participating_models);
        }
        let prompt = logic::build_opening_moderator_prompt(source_content, &debate.stances);
        let raw = self.ask_chair(prompt, 600, 0).await?;
        let plan = logic::apply_opening(&raw, &mut debate.stances);
        if plan.question.is_some() {
            debate.question = plan.question;
        }
        plan.first_speaker
    }

    /// Run one round of turns. Returns each speaker's reported move, or
    /// `None` if every turn failed.
    async fn run_round(
        &self,
        debate: &mut Debate,
        round_number: u32,
        first_speaker: Option<usize>,
        moderator_question: Option<String>,
        steer: Option<&str>,
        source_content: &str,
    ) -> Option<Vec<PositionMove>> {
        self.emit(CanvasStreamEvent::RoundStart {
            session_id: self.session_id.clone(),
            debate_id: self.debate_id.clone(),
            round_number,
        });

        let order = logic::speaking_order(&debate.stances, first_speaker, round_number);
        let mut turns: Vec<DebateResponse> = Vec::new();
        let mut movements = Vec::new();

        for speaker in order {
            // A speaker can't take the floor after conceding earlier this round,
            // and there's no one left to argue with once only one side stands.
            if debate.stances[speaker].status != logic::STATUS_ACTIVE
                || logic::active_speakers(&debate.stances).len() < 2
            {
                continue;
            }
            let prompt = logic::build_turn_prompt(&TurnContext {
                question: debate.question.as_deref(),
                source_content,
                stances: &debate.stances,
                speaker,
                rounds: &debate.rounds,
                round_number,
                current_turns: &turns,
                moderator_question: moderator_question.as_deref(),
                steer,
            });
            let model_id = debate.stances[speaker].model_id.clone();
            let turn = self.stream_turn(&model_id, prompt, round_number).await;
            if turn.failed && turn.content.trim().is_empty() {
                continue;
            }

            let parsed = logic::parse_turn(&turn.content);
            let stance_before = debate.stances[speaker].stance.clone();
            logic::apply_turn(&mut debate.stances, speaker, &parsed.movement);
            turns.push(DebateResponse {
                model_id,
                model_name: debate.stances[speaker].model_name.clone(),
                content: parsed.body,
                stance: Some(stance_before),
                cost_usd: turn.cost_usd,
                position: Some(parsed.movement.label().to_string()),
            });
            movements.push(parsed.movement);
        }

        if turns.is_empty() {
            return None;
        }
        debate.rounds.push(DebateRound {
            round_number,
            topic: steer
                .map(str::to_string)
                .unwrap_or_else(|| format!("Round {}", round_number)),
            responses: turns,
            moderator: None,
            created_at: Utc::now(),
        });
        Some(movements)
    }

    /// Ask the moderator to read the latest round. Stores the note on the
    /// round and returns (first speaker next round, question).
    async fn moderate(
        &self,
        debate: &mut Debate,
        round_number: u32,
    ) -> (Option<usize>, Option<String>) {
        let prompt = logic::build_round_moderator_prompt(
            debate.question.as_deref(),
            &debate.stances,
            &debate.rounds,
        );
        let Some(raw) = self.ask_chair(prompt, 400, round_number).await else {
            return (None, None);
        };
        let note = logic::parse_moderator_note(&raw);
        if note.crux.is_some() {
            debate.crux = note.crux.clone();
        }
        let next = note
            .next_speaker
            .as_deref()
            .and_then(|name| logic::find_speaker(&debate.stances, name));
        let question = note.question.clone();
        if let Some(round) = debate.rounds.last_mut() {
            round.moderator = Some(note);
        }
        (next, question)
    }

    async fn write_recap(&self, debate: &mut Debate, source_content: &str) {
        let prompt = logic::build_recap_prompt(
            debate.question.as_deref(),
            source_content,
            &debate.stances,
            &debate.rounds,
            debate.crux.as_deref(),
        );
        let round_number = debate.rounds.last().map(|r| r.round_number).unwrap_or(0);
        // Well over 180 words: a recap that hits the limit is dropped.
        if let Some(recap) = self.ask_chair(prompt, 2000, round_number).await {
            let recap = recap.trim().to_string();
            debate.recap = Some(recap.clone());
            debate.recap_updated_at = Some(Utc::now());
            self.emit(CanvasStreamEvent::DebateRecapUpdated {
                session_id: self.session_id.clone(),
                debate_id: self.debate_id.clone(),
                recap,
            });
        }
    }

    /// Run rounds from `debate.rounds.len() + 1` until the stopping rule
    /// fires or `rounds_to_run` rounds have been played, then recap and
    /// complete.
    async fn run(
        self,
        mut debate: Debate,
        source_content: String,
        rounds_to_run: u32,
        mut first_speaker: Option<usize>,
        mut moderator_question: Option<String>,
        steer: Option<String>,
    ) {
        let start_round = debate.rounds.len() as u32 + 1;
        let last_allowed = start_round + rounds_to_run.saturating_sub(1);
        let mut stop_reason: Option<&'static str> = None;

        for round_number in start_round..=last_allowed {
            let steer_this_round = if round_number == start_round {
                steer.as_deref()
            } else {
                None
            };
            let Some(movements) = self
                .run_round(
                    &mut debate,
                    round_number,
                    first_speaker,
                    moderator_question.take(),
                    steer_this_round,
                    &source_content,
                )
                .await
            else {
                stop_reason = Some("error");
                break;
            };

            stop_reason =
                logic::stop_reason(round_number, last_allowed, &movements, &debate.stances);
            if stop_reason.is_none() {
                let (next, question) = self.moderate(&mut debate, round_number).await;
                first_speaker = next;
                moderator_question = question;
            }
            if !self.persist(&debate, round_number).await {
                return;
            }
            if stop_reason.is_some() {
                break;
            }
        }

        let final_round = debate.rounds.last().map(|r| r.round_number).unwrap_or(0);
        debate.stop_reason = stop_reason.map(str::to_string);
        if !debate.rounds.is_empty() {
            self.write_recap(&mut debate, &source_content).await;
        }
        debate.status = "completed".to_string();
        if self.persist(&debate, final_round).await {
            self.emit_complete();
        }
    }
}

/// Pick the moderator: the configured chair model for the debate's provider,
/// falling back to the first participant.
async fn resolve_chair_model(
    settings: &Arc<RwLock<SettingsService>>,
    provider: &ModelProviderRoute,
    participants: &[String],
) -> Option<String> {
    let settings = settings.read().await;
    let configured = match provider {
        ModelProviderRoute::Ollama => settings.get().ollama_model.trim().to_string(),
        ModelProviderRoute::OpenRouter => settings.get().llm_model.trim().to_string(),
    };
    if configured.is_empty() {
        participants.first().cloned()
    } else {
        Some(configured)
    }
}

/// Place a new debate to the right of every answer and debate on the canvas.
fn next_debate_position(session: &CanvasSession) -> TilePosition {
    let max_x = session
        .prompt_tiles
        .iter()
        .flat_map(|tile| tile.responses.values().map(|response| &response.position))
        .chain(session.debates.iter().map(|debate| &debate.position))
        .map(|position| position.x + position.width)
        .fold(0.0_f64, f64::max);
    TilePosition {
        x: max_x + 100.0,
        y: 100.0,
        width: 400.0,
        height: 300.0,
    }
}

/// Start a moderated, turn-taking debate between models. Streams via Tauri
/// events and returns the debate id immediately.
#[tauri::command]
pub async fn start_debate(
    window: tauri::Window,
    session_id: String,
    mut request: DebateStartRequest,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let session = {
        let mut store = state.canvas_store.write().await;
        store.get_session(&session_id).map_err(|e| e.to_string())?
    };

    let model_route = {
        let settings = state.settings_service.read().await;
        route_for_tiles(&session, &request.source_tile_ids, settings.get())?
    };
    let source_content = build_source_content(
        &session,
        &request.source_tile_ids,
        &request.participating_models,
    );
    request.participating_models = effective_model_ids(&model_route, &request.participating_models);
    if request.participating_models.len() < 2 {
        return Err(
            "A debate needs at least two different models (local Ollama mode runs a single model)"
                .to_string(),
        );
    }
    let max_rounds = logic::clamp_max_rounds(request.max_rounds);

    let debate = Debate {
        participating_models: request.participating_models.clone(),
        source_tile_ids: request.source_tile_ids.clone(),
        status: "active".to_string(),
        position: next_debate_position(&session),
        debate_mode: "auto".to_string(),
        reasoning_effort: request.reasoning_effort.clone(),
        format: logic::DEBATE_FORMAT_TURNS.to_string(),
        stances: logic::initial_stances(&request.participating_models),
        max_rounds,
        created_at: Utc::now(),
        ..Debate::default()
    };
    let debate_id = debate.id.clone();

    {
        let mut store = state.canvas_store.write().await;
        store
            .add_debate(&session_id, debate.clone())
            .map_err(|e| e.to_string())?;
    }

    append_canvas_trace(
        state.twin_store.clone(),
        &session_id,
        TraceEventType::DebateStarted,
        json!({
            "debate_id": debate.id.clone(),
            "source_tile_ids": debate.source_tile_ids.clone(),
            "participating_models": debate.participating_models.clone(),
            "debate_mode": debate.debate_mode.clone(),
            "format": logic::DEBATE_FORMAT_TURNS,
            "max_rounds": max_rounds,
        }),
    )
    .await;

    let emit = emit_to(window);
    emit(CanvasStreamEvent::DebateCreated {
        session_id: session_id.clone(),
        debate: debate.clone(),
    });

    let chair_model = resolve_chair_model(
        &state.settings_service,
        &model_route.provider,
        &debate.participating_models,
    )
    .await;
    let runtime = DebateRuntime {
        emit: Box::new(emit),
        session_id,
        debate_id: debate_id.clone(),
        client: ModelClient {
            provider: model_route.provider,
            openrouter: state.openrouter.clone(),
            ollama: state.ollama.clone(),
        },
        canvas_store: state.canvas_store.clone(),
        reasoning_effort: request.reasoning_effort.clone(),
        chair_model,
    };

    tauri::async_runtime::spawn(async move {
        let mut debate = debate;
        let first_speaker = runtime.frame(&mut debate, &source_content).await;
        if !runtime.persist(&debate, 0).await {
            return;
        }
        runtime
            .run(
                debate,
                source_content,
                max_rounds,
                first_speaker,
                None,
                None,
            )
            .await;
    });

    Ok(debate_id)
}

/// A saved debate with what another round needs: the runtime of its source
/// answers, the models that speak there, and those answers.
fn reopen_debate(
    session: &CanvasSession,
    debate_id: &str,
    settings: &UserSettings,
) -> Result<(Debate, ModelProviderRoute, Vec<String>, String), String> {
    let debate = session
        .debates
        .iter()
        .find(|d| d.id == debate_id)
        .ok_or_else(|| "Debate not found".to_string())?
        .clone();
    let route = route_for_tiles(session, &debate.source_tile_ids, settings)?;
    if debate.participating_models.iter().any(|id| route.model_for(id) != id) {
        return Err(
            "This debate ran on cloud models but quotes Private Local answers. Start a new debate with local models instead."
                .to_string(),
        );
    }
    let models = effective_model_ids(&route, &debate.participating_models);
    let source_content = build_source_content(session, &debate.source_tile_ids, &models);
    Ok((debate, route.provider, models, source_content))
}

/// Continue a debate for one more round, steered by the person's prompt.
#[tauri::command]
pub async fn continue_debate(
    window: tauri::Window,
    session_id: String,
    debate_id: String,
    request: DebateContinueRequest,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let session = {
        let mut store = state.canvas_store.write().await;
        store.get_session(&session_id).map_err(|e| e.to_string())?
    };
    let (mut debate, provider, models, source_content) = {
        let settings = state.settings_service.read().await;
        reopen_debate(&session, &debate_id, settings.get())?
    };

    append_canvas_trace(
        state.twin_store.clone(),
        &session_id,
        TraceEventType::DebateContinued,
        json!({
            "debate_id": debate_id.clone(),
            "prompt": request.prompt.clone(),
            "participating_models": debate.participating_models.clone(),
        }),
    )
    .await;

    let chair_model =
        resolve_chair_model(&state.settings_service, &provider, &models).await;
    let runtime = DebateRuntime {
        emit: Box::new(emit_to(window)),
        session_id,
        debate_id,
        client: ModelClient {
            provider,
            openrouter: state.openrouter.clone(),
            ollama: state.ollama.clone(),
        },
        canvas_store: state.canvas_store.clone(),
        reasoning_effort: request.reasoning_effort.clone(),
        chair_model,
    };

    // Legacy debates (everyone spoke at once) become turn-taking from here on.
    let needs_framing = debate.stances.is_empty();
    if needs_framing {
        debate.participating_models = models;
        debate.format = logic::DEBATE_FORMAT_TURNS.to_string();
    } else if logic::active_speakers(&debate.stances).len() < 2 {
        // The person asked for more, so everyone gets the floor again.
        for stance in &mut debate.stances {
            stance.status = logic::STATUS_ACTIVE.to_string();
        }
    }
    debate.status = "active".to_string();
    debate.stop_reason = None;

    let (last_next, last_question) = debate
        .rounds
        .last()
        .and_then(|round| round.moderator.clone())
        .map(|note| (note.next_speaker, note.question))
        .unwrap_or((None, None));

    tauri::async_runtime::spawn(async move {
        let mut debate = debate;
        let first_speaker = if needs_framing {
            runtime.frame(&mut debate, &source_content).await
        } else {
            last_next
                .as_deref()
                .and_then(|name| logic::find_speaker(&debate.stances, name))
        };
        let round_number = debate.rounds.len() as u32;
        if !runtime.persist(&debate, round_number).await {
            return;
        }
        runtime
            .run(
                debate,
                source_content,
                1,
                first_speaker,
                last_question,
                Some(request.prompt),
            )
            .await;
    });

    Ok(())
}

/// Record which side convinced the person, and why. Saved on the debate, as
/// a trace event, and for review: with a reason as a learned case, else as a twin record.
#[tauri::command]
pub async fn record_debate_verdict(
    session_id: String,
    debate_id: String,
    request: DebateVerdictRequest,
    state: State<'_, AppState>,
) -> Result<Debate, String> {
    save_verdict(state.inner(), session_id, debate_id, request).await
}

async fn save_verdict(
    state: &AppState,
    session_id: String,
    debate_id: String,
    request: DebateVerdictRequest,
) -> Result<Debate, String> {
    let session = {
        let mut store = state.canvas_store.write().await;
        store.get_session(&session_id).map_err(|e| e.to_string())?
    };
    let mut debate = session
        .debates
        .iter()
        .find(|d| d.id == debate_id)
        .cloned()
        .ok_or_else(|| "Debate not found".to_string())?;

    let rationale = request
        .rationale
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .map(str::to_string);
    let (winner_model_id, winner_name, winner_stance) =
        resolve_verdict_winner(&debate, request.winner_model_id.as_deref())?;
    if debate.rounds.is_empty() {
        return Err("Wait for the debate to finish before picking a side".to_string());
    }
    if debate.verdict.is_some() {
        return Err("A verdict is already recorded for this debate".to_string());
    }

    let sides: Vec<_> = if debate.stances.is_empty() {
        debate
            .participating_models
            .iter()
            .map(|id| json!({ "model_id": id }))
            .collect()
    } else {
        debate
            .stances
            .iter()
            .map(|s| {
                json!({
                    "model_id": s.model_id,
                    "model_name": s.model_name,
                    "stance": s.stance,
                    "opening_stance": s.opening_stance,
                    "status": s.status,
                })
            })
            .collect()
    };

    let trace_event = {
        let mut twin_store = state.twin_store.write().await;
        twin_store
            .append_trace_event(
                &session_id,
                TraceEventType::DebateVerdictRecorded,
                json!({
                    "debate_id": debate.id,
                    "question": debate.question,
                    "crux": debate.crux,
                    "sides": sides,
                    "winner_model_id": winner_model_id,
                    "winner_model_name": winner_name,
                    "winner_stance": winner_stance,
                    "rationale": rationale,
                    "stop_reason": debate.stop_reason,
                    "rounds": debate.rounds.len(),
                }),
            )
            .map_err(|e| e.to_string())?
    };

    let case_reason = rationale
        .clone()
        .filter(|_| !is_on_decision(&session, &debate));
    let record_id = if let Some(reason) = case_reason {
        let picked = winner_model_id.as_deref().zip(winner_stance.as_deref());
        let local_only = has_local_answers(&session, state.settings_service.read().await.get());
        let choice =
            choice_from_verdict(&session, &debate, &trace_event, picked, reason, local_only);
        // Before the verdict is saved, so that the user can pick again.
        let mut twin_store = state.twin_store.write().await;
        twin_store
            .record_choice(choice)
            .map_err(|error| error.to_string())?;
        None
    } else {
        let content = logic::verdict_record_content(
            debate.question.as_deref(),
            winner_stance.as_deref(),
            rationale.as_deref(),
        );
        let record = UserRecordCreate {
            kind: UserRecordKind::ReasoningPattern,
            content,
            evidence_refs: vec![EvidenceRef {
                trace_id: session_id.clone(),
                event_id: trace_event.id.clone(),
                session_id: session_id.clone(),
                tile_id: debate.source_tile_ids.first().cloned(),
                model_id: winner_model_id.clone(),
                note: rationale.clone(),
                source_type: Some("behavior".to_string()),
                source_id: Some(trace_event.id.clone()),
                source_label: Some("Debate verdict".to_string()),
                excerpt: rationale.clone(),
                speaker_role: Some("user".to_string()),
            }],
            confidence: 0.7,
            origin: RecordOrigin::User,
            promotion_state: Some(PromotionState::Candidate),
            valid_from: None,
            valid_until: None,
            links: Vec::new(),
            metadata: [
                ("debate_id".to_string(), json!(debate.id)),
                ("question".to_string(), json!(debate.question)),
                ("crux".to_string(), json!(debate.crux)),
                ("winner_model_id".to_string(), json!(winner_model_id)),
                ("winner_stance".to_string(), json!(winner_stance)),
                ("rationale".to_string(), json!(rationale)),
            ]
            .into_iter()
            .collect(),
        };
        let mut twin_store = state.twin_store.write().await;
        match twin_store.create_user_record(record) {
            Ok(record) => Some(record.id),
            Err(error) => {
                log::error!("Failed to save debate verdict record: {error}");
                None
            }
        }
    };

    debate.verdict = Some(DebateVerdict {
        winner_model_id,
        winner_stance,
        rationale,
        recorded_at: Utc::now(),
        trace_event_id: Some(trace_event.id),
        record_id,
    });
    {
        let mut store = state.canvas_store.write().await;
        store
            .update_debate(&session_id, &debate)
            .map_err(|e| e.to_string())?;
    }
    Ok(debate)
}

/// The pick as a case. `picked` is the model id and the side of the winner, `None` for "neither".
fn choice_from_verdict(
    session: &CanvasSession,
    debate: &Debate,
    event: &TraceEvent,
    picked: Option<(&str, &str)>,
    reason: String,
    local_only: bool,
) -> RecordedChoice {
    let by = |speaker: &str, text: &str| CaseQuote {
        text: text.to_string(),
        speaker: Some(speaker.to_string()),
        ..Default::default()
    };
    let mut situation = prompt_quotes(session, &debate.source_tile_ids);
    // The moderator's words, not the user's.
    situation.extend(debate.question.as_deref().map(|text| by("Moderator", text)));
    // The moderator writes a side, until the speaker moves from it. When it wrote none, the app's
    // own sentence stands there, which says nothing about this debate.
    let is_framed =
        |(index, side): &(usize, &DebateStance)| side.stance != logic::fallback_stance(*index);
    let sides = debate.stances.iter().enumerate().filter(is_framed);
    let sides = sides.map(|(_, side)| {
        let has_moved = side.stance != side.opening_stance;
        let speaker = if has_moved { side.model_name.as_str() } else { "Moderator" };
        (side.model_id.as_str(), by(speaker, &side.stance))
    });
    let sides = sides.collect::<Vec<_>>();
    let picked = picked.map(|(model_id, side)| {
        let framed = sides.iter().find(|(id, _)| *id == model_id);
        // Without a side, the last thing the model said is what convinced the user. A turn can
        // have only its position line, which is not in `content`.
        let turns = debate.rounds.iter().rev().flat_map(|round| round.responses.iter().rev());
        let turns = turns.filter(|turn| turn.model_id == model_id && !turn.content.is_empty());
        let last_turn = || turns.clone().next();
        framed
            .map(|(_, quote)| quote.clone())
            .or_else(|| last_turn().map(|turn| by(&turn.model_name, &excerpt(&turn.content))))
            .unwrap_or_else(|| by("Moderator", side))
    });
    RecordedChoice {
        pick: RecordedPick::DebateSide,
        situation,
        options: sides.into_iter().map(|(_, quote)| quote).collect(),
        picked: picked.into_iter().collect(),
        reason,
        session_id: session.id.clone(),
        tile_ids: debate.source_tile_ids.clone(),
        event: event.clone(),
        local_only,
    }
}

/// Decision tiles are saved as decisions already, so only other debates make a case.
fn is_on_decision(session: &CanvasSession, debate: &Debate) -> bool {
    session.prompt_tiles.iter().any(|tile| {
        tile.prompt_type == PromptType::Decision && debate.source_tile_ids.contains(&tile.id)
    })
}

/// (model id, display name, side) of the picked winner; all `None` for "neither".
type VerdictWinner = (Option<String>, Option<String>, Option<String>);

/// Validate the picked winner.
fn resolve_verdict_winner(
    debate: &Debate,
    winner_model_id: Option<&str>,
) -> Result<VerdictWinner, String> {
    let Some(winner) = winner_model_id.map(str::trim).filter(|w| !w.is_empty()) else {
        return Ok((None, None, None));
    };
    if let Some(stance) = debate.stances.iter().find(|s| s.model_id == winner) {
        return Ok((
            Some(stance.model_id.clone()),
            Some(stance.model_name.clone()),
            Some(stance.stance.clone()),
        ));
    }
    if debate.participating_models.iter().any(|m| m == winner) {
        let name = winner.rsplit('/').next().unwrap_or(winner).to_string();
        return Ok((
            Some(winner.to_string()),
            Some(name.clone()),
            Some(format!("{}'s side", name)),
        ));
    }
    Err("That model was not in this debate".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::canvas::test_support::{build_tile, ollama_client};
    use crate::commands::commit_note_write_tests::build_test_state;
    use crate::models::canvas::{ContextMode, SessionCreate};

    fn debate_with_stances() -> Debate {
        Debate {
            participating_models: vec!["a/one".into(), "b/two".into()],
            stances: vec![DebateStance {
                model_id: "a/one".into(),
                model_name: "one".into(),
                stance: "Stay put".into(),
                opening_stance: "Stay put".into(),
                status: "active".into(),
            }],
            ..Debate::default()
        }
    }

    fn source_session(tiles: &[(&str, ContextMode, Option<&str>)]) -> (CanvasSession, Vec<String>) {
        let prompt_tiles: Vec<_> = tiles
            .iter()
            .map(|(id, mode, provider)| {
                let mut tile = build_tile(id, "Prompt", "model", "Answer", None, None);
                tile.context_mode = mode.clone();
                tile.twin_llm_provider = provider.map(str::to_string);
                tile
            })
            .collect();
        let ids = prompt_tiles.iter().map(|tile| tile.id.clone()).collect();
        let session = CanvasSession {
            prompt_tiles,
            ..Default::default()
        };
        (session, ids)
    }

    fn settings_on(provider: &str) -> UserSettings {
        UserSettings {
            twin_llm_provider: provider.to_string(),
            ollama_model: "llama3.1:8b".to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn a_verdict_case_marks_every_word_that_is_not_the_users() {
        let (session, ids) = source_session(&[("a", ContextMode::None, None)]);
        let mut debate = Debate {
            source_tile_ids: ids,
            question: Some("Stay or move?".into()),
            ..debate_with_stances()
        };
        let event = TraceEvent {
            id: "event-1".into(),
            event_type: TraceEventType::DebateVerdictRecorded,
            created_at: Utc::now(),
            payload: json!({}),
        };
        let case = |debate: &Debate, picked| {
            choice_from_verdict(&session, debate, &event, picked, "Rent.".into(), false)
        };
        let by = |speaker: Option<&str>, text: &str| CaseQuote {
            text: text.into(),
            speaker: speaker.map(str::to_string),
            ..Default::default()
        };

        // The moderator wrote the opening side.
        let choice = case(&debate, Some(("a/one", "Stay put")));
        assert_eq!(
            choice.situation,
            [by(None, "Prompt"), by(Some("Moderator"), "Stay or move?")]
        );
        assert_eq!(choice.options, [by(Some("Moderator"), "Stay put")]);
        assert_eq!(choice.picked, choice.options);
        assert_eq!(choice.reason, "Rent.");
        assert!(case(&debate, None).picked.is_empty());

        debate.stances[0].stance = "Stay one more year".into();
        let choice = case(&debate, Some(("a/one", "Stay one more year")));
        assert_eq!(choice.options, [by(Some("one"), "Stay one more year")]);
        assert_eq!(choice.picked, choice.options);

        // The app's own sentence is no side, and an old debate has none.
        let turn = |content: &str| DebateResponse {
            model_id: "a/one".into(),
            model_name: "one".into(),
            content: content.into(),
            stance: None,
            cost_usd: None,
            position: None,
        };
        let round = |content| DebateRound {
            round_number: 1,
            topic: String::new(),
            responses: vec![turn(content)],
            moderator: None,
            created_at: Utc::now(),
        };
        // The last turn had only its position line.
        debate.rounds = vec![round("Rents rise."), round("Moving costs more."), round("")];
        debate.stances[0].stance = logic::fallback_stance(0);
        for stances in [debate.stances.clone(), Vec::new()] {
            debate.stances = stances;
            let choice = case(&debate, Some(("a/one", "one's side")));
            assert!(choice.options.is_empty());
            assert_eq!(choice.picked, [by(Some("one"), "Moving costs more.")]);
        }
    }

    #[tokio::test]
    async fn a_verdict_whose_case_cannot_be_saved_can_be_given_again() {
        let (state, _vault, data) = build_test_state();
        let (mut session, ids) = source_session(&[("a", ContextMode::None, None)]);
        session.id = "chat".into();
        session.debates.push(Debate {
            id: "debate".into(),
            source_tile_ids: ids,
            rounds: vec![DebateRound {
                round_number: 1,
                topic: String::new(),
                responses: Vec::new(),
                moderator: None,
                created_at: Utc::now(),
            }],
            ..debate_with_stances()
        });
        state
            .canvas_store
            .write()
            .await
            .save_session(&session)
            .unwrap();
        let pick = || {
            let request = DebateVerdictRequest {
                winner_model_id: Some("a/one".into()),
                rationale: Some("Rents rise.".into()),
            };
            save_verdict(&state, "chat".into(), "debate".into(), request)
        };
        let cases = data.path().join("twin").join("cases");
        let _ = std::fs::remove_dir(&cases);
        std::fs::write(&cases, "in the way").unwrap();
        assert!(pick().await.is_err());
        std::fs::remove_file(&cases).unwrap();
        std::fs::create_dir(&cases).unwrap();

        assert!(pick().await.unwrap().verdict.is_some());
        let mut store = state.twin_store.write().await;
        assert_eq!(store.list_cases_for_review().unwrap().len(), 1);
        assert!(store.list_user_records().unwrap().is_empty());
    }

    #[test]
    fn debate_runs_where_its_source_answers_ran() {
        let (plain, ids) = source_session(&[
            ("a", ContextMode::None, None),
            ("b", ContextMode::None, None),
        ]);
        let route = route_for_tiles(&plain, &ids, &settings_on("ollama")).unwrap();
        assert_eq!(route.provider, ModelProviderRoute::OpenRouter);

        let (local, ids) = source_session(&[
            ("a", ContextMode::Twin, Some("ollama")),
            ("b", ContextMode::FullHistory, Some("ollama")),
        ]);
        let route = route_for_tiles(&local, &ids, &settings_on("openrouter")).unwrap();
        assert_eq!(route.provider, ModelProviderRoute::Ollama);

        // Deleted sources leave only the setting to go by.
        let route = route_for_tiles(&local, &["gone".to_string()], &settings_on("ollama")).unwrap();
        assert_eq!(route.provider, ModelProviderRoute::Ollama);
    }

    #[test]
    fn debate_refuses_to_mix_local_and_cloud_answers() {
        for sources in [
            [
                ("a", ContextMode::Twin, Some("openrouter")),
                ("b", ContextMode::Twin, Some("ollama")),
            ],
            [
                ("a", ContextMode::Twin, Some("ollama")),
                ("b", ContextMode::None, None),
            ],
        ] {
            let (session, ids) = source_session(&sources);
            let error = route_for_tiles(&session, &ids, &settings_on("openrouter")).unwrap_err();
            assert!(error.contains("one runtime"), "{error}");
        }
    }

    #[test]
    fn a_continued_debate_stays_with_its_source_answers() {
        let (mut session, ids) = source_session(&[("a", ContextMode::Twin, Some("ollama"))]);
        session.debates.push(Debate {
            id: "debate".to_string(),
            source_tile_ids: ids,
            participating_models: vec!["model".to_string()],
            ..Debate::default()
        });

        let (_, provider, models, source_content) =
            reopen_debate(&session, "debate", &settings_on("openrouter")).unwrap();

        assert_eq!(provider, ModelProviderRoute::Ollama);
        assert_eq!(models, ["model"]);
        assert!(source_content.contains("model answered: Answer"));
    }

    #[test]
    fn a_cloud_debate_over_local_answers_is_not_continued() {
        let (mut session, ids) = source_session(&[("a", ContextMode::Twin, Some("ollama"))]);
        session.debates.push(Debate {
            id: "debate".to_string(),
            source_tile_ids: ids,
            participating_models: vec!["openai/gpt-4o".to_string(), "qwen3:14b".to_string()],
            ..Debate::default()
        });

        let reopened = reopen_debate(&session, "debate", &settings_on("openrouter"));

        let error = reopened.map(|_| ()).unwrap_err();
        assert!(error.contains("cloud models"), "{error}");
    }

    #[test]
    fn a_second_debate_does_not_cover_the_first() {
        let (mut session, _) = source_session(&[("a", ContextMode::None, None)]);
        let first = next_debate_position(&session);
        session.debates.push(Debate {
            position: first.clone(),
            ..Debate::default()
        });

        let second = next_debate_position(&session);

        assert!(second.x >= first.x + first.width, "{second:?}");
    }

    #[test]
    fn verdict_winner_uses_the_current_side() {
        let debate = debate_with_stances();
        let (id, name, stance) = resolve_verdict_winner(&debate, Some("a/one")).unwrap();
        assert_eq!(id.as_deref(), Some("a/one"));
        assert_eq!(name.as_deref(), Some("one"));
        assert_eq!(stance.as_deref(), Some("Stay put"));
    }

    #[test]
    fn verdict_winner_allows_none_and_legacy_participants() {
        let debate = debate_with_stances();
        assert_eq!(
            resolve_verdict_winner(&debate, None).unwrap(),
            (None, None, None)
        );
        let (_, _, stance) = resolve_verdict_winner(&debate, Some("b/two")).unwrap();
        assert_eq!(stance.as_deref(), Some("two's side"));
        assert!(resolve_verdict_winner(&debate, Some("c/three")).is_err());
    }

    #[tokio::test]
    async fn failed_save_ends_the_debate_for_the_ui() {
        let dir = tempfile::tempdir().unwrap();
        let data_path = dir.path().join("canvas");
        let mut store = CanvasStore::new(data_path.clone());
        let session = store
            .create_session(SessionCreate {
                title: "Session".to_string(),
                description: None,
                tags: Vec::new(),
            })
            .unwrap();
        let debate = debate_with_stances();
        store.add_debate(&session.id, debate.clone()).unwrap();
        // A file where the data folder was makes every write fail.
        std::fs::remove_dir_all(&data_path).unwrap();
        std::fs::write(&data_path, "").unwrap();
        let events = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = events.clone();
        let runtime = DebateRuntime {
            emit: Box::new(move |event| sink.lock().unwrap().push(event)),
            session_id: session.id.clone(),
            debate_id: debate.id.clone(),
            client: ollama_client(String::new()),
            canvas_store: Arc::new(RwLock::new(store)),
            reasoning_effort: "none".to_string(),
            chair_model: None,
        };

        assert!(!runtime.persist(&debate, 1).await);

        assert!(matches!(
            events.lock().unwrap().as_slice(),
            [
                CanvasStreamEvent::DebateError { .. },
                CanvasStreamEvent::DebateComplete { .. }
            ]
        ));
        let session = runtime
            .canvas_store
            .write()
            .await
            .get_session(&session.id)
            .unwrap();
        assert_eq!(session.debates[0].status, "completed");
        assert_eq!(session.debates[0].stop_reason.as_deref(), Some("error"));
    }

    #[test]
    fn a_debate_is_on_a_decision_when_one_of_its_answers_is() {
        let (mut session, ids) = source_session(&[
            ("a", ContextMode::None, None),
            ("b", ContextMode::None, None),
        ]);
        session.prompt_tiles[1].prompt_type = PromptType::Decision;
        let debate = |tile_ids: &[String]| Debate {
            source_tile_ids: tile_ids.to_vec(),
            ..Debate::default()
        };
        assert!(!is_on_decision(&session, &debate(&ids[..1])));
        assert!(is_on_decision(&session, &debate(&ids)));
    }
}
