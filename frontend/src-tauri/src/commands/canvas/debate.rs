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
    append_canvas_trace, effective_model_ids, resolve_model_route, source_tile_context_provider,
    ModelProviderRoute,
};
use crate::models::canvas::{
    CanvasSession, CanvasStreamEvent, ContextMode, Debate, DebateContinueRequest, DebateResponse,
    DebateRound, DebateStartRequest, DebateVerdict, DebateVerdictRequest, PromptType, TilePosition,
};
use crate::models::twin::{
    EvidenceRef, PromotionState, RecordOrigin, TraceEventType, UserRecordCreate, UserRecordKind,
};
use crate::services::canvas_store::CanvasStore;
use crate::services::debate::{self as logic, PositionMove, TurnContext};
use crate::services::ollama::OllamaService;
use crate::services::openrouter::{
    ChatMessage, OpenRouterChatRequest, OpenRouterService, StreamUpdate,
};
use crate::services::settings::SettingsService;
use crate::services::twin::TwinStore;
use crate::AppState;
use chrono::Utc;
use futures::StreamExt;
use serde_json::json;
use std::collections::HashSet;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use tauri::Emitter;
use tauri::State;
use tokio::sync::RwLock;

type UpdateStream = Pin<Box<dyn futures::Stream<Item = anyhow::Result<StreamUpdate>> + Send>>;

const TURN_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

fn no_cost_stream<S>(stream: S) -> UpdateStream
where
    S: futures::Stream<Item = anyhow::Result<String>> + Send + 'static,
{
    Box::pin(stream.map(|result| {
        result.map(|content| StreamUpdate {
            content,
            cost_usd: None,
        })
    }))
}

/// Model calls a debate makes. [`LiveDebateModels`] talks to OpenRouter or
/// Ollama. Tests supply a scripted client so the round loop can run without
/// a network call.
trait DebateModelClient: Send + Sync {
    fn open_stream(
        &self,
        model_id: &str,
        prompt: String,
    ) -> impl std::future::Future<Output = anyhow::Result<UpdateStream>> + Send;

    fn complete(
        &self,
        model_id: &str,
        prompt: String,
        max_tokens: u32,
    ) -> impl std::future::Future<Output = anyhow::Result<String>> + Send;
}

/// Where `canvas-stream` events go. Production emits them on the Tauri window.
trait DebateEmitter: Send + Sync {
    fn emit(&self, event: CanvasStreamEvent);
}

struct WindowEmitter {
    window: tauri::Window,
}

impl DebateEmitter for WindowEmitter {
    fn emit(&self, event: CanvasStreamEvent) {
        let _ = self.window.emit("canvas-stream", event);
    }
}

#[derive(Clone)]
struct LiveDebateModels {
    openrouter: Arc<RwLock<OpenRouterService>>,
    ollama: Arc<RwLock<OllamaService>>,
    provider: ModelProviderRoute,
    reasoning_effort: String,
    session_id: String,
}

impl DebateModelClient for LiveDebateModels {
    async fn open_stream(&self, model_id: &str, prompt: String) -> anyhow::Result<UpdateStream> {
        let messages = vec![ChatMessage {
            role: "user".to_string(),
            content: prompt,
        }];
        match self.provider {
            ModelProviderRoute::Ollama => {
                let ollama = self.ollama.read().await;
                let result = ollama
                    .chat_stream(model_id, messages, None, Some(0.7))
                    .await;
                drop(ollama);
                result.map(no_cost_stream)
            }
            ModelProviderRoute::OpenRouter => {
                let openrouter = self.openrouter.read().await;
                let result = openrouter
                    .chat_stream(
                        OpenRouterChatRequest {
                            model: model_id,
                            messages,
                            system_prompt: None,
                            temperature: Some(0.7),
                            max_tokens: None,
                            reasoning_effort: Some(self.reasoning_effort.as_str()),
                            web_search: false,
                            web_search_max_results: 5,
                        },
                        Some(&format!("canvas:{}:{model_id}", self.session_id)),
                    )
                    .await;
                drop(openrouter);
                result.map(|stream| Box::pin(stream) as UpdateStream)
            }
        }
    }

    async fn complete(
        &self,
        model_id: &str,
        prompt: String,
        max_tokens: u32,
    ) -> anyhow::Result<String> {
        let messages = vec![ChatMessage {
            role: "user".to_string(),
            content: prompt,
        }];
        match self.provider {
            ModelProviderRoute::Ollama => {
                let ollama = self.ollama.read().await;
                // Ollama's chat API has no max-token argument. The cap is sent
                // on the OpenRouter chair call only, as before.
                ollama.chat(model_id, messages, None, Some(0.3)).await
            }
            ModelProviderRoute::OpenRouter => {
                let openrouter = self.openrouter.read().await;
                openrouter
                    .chat(OpenRouterChatRequest {
                        model: model_id,
                        messages,
                        system_prompt: None,
                        temperature: Some(0.3),
                        max_tokens: Some(max_tokens),
                        reasoning_effort: Some("none"),
                        web_search: false,
                        web_search_max_results: 0,
                    })
                    .await
            }
        }
    }
}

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
#[derive(Clone)]
struct DebateRuntime<C, E> {
    models: C,
    events: E,
    session_id: String,
    debate_id: String,
    canvas_store: Arc<RwLock<CanvasStore>>,
    /// The moderator. `None` when no chair model is configured; the debate
    /// then runs on fallback sides with no moderator notes.
    chair_model: Option<String>,
    /// Idle wait before a speaker stream is cancelled. Production uses
    /// [`TURN_IDLE_TIMEOUT`]; tests shorten it.
    turn_idle_timeout: Duration,
}

struct TurnResult {
    content: String,
    cost_usd: Option<f64>,
    failed: bool,
}

impl<C, E> DebateRuntime<C, E>
where
    C: DebateModelClient,
    E: DebateEmitter,
{
    fn emit(&self, event: CanvasStreamEvent) {
        self.events.emit(event);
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
        match self.models.open_stream(model_id, prompt).await {
            Ok(mut stream) => loop {
                match tokio::time::timeout(self.turn_idle_timeout, stream.next()).await {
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
                        let idle_secs = self.turn_idle_timeout.as_secs();
                        self.emit_turn_error(
                            model_id,
                            round_number,
                            format!("Stream idle timeout ({idle_secs}s)"),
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

        // A blank completion is not a position. Streaming prompts already
        // reject this; storing it as `held` would settle a debate that never
        // happened.
        if !result.failed && result.content.trim().is_empty() {
            self.emit_turn_error(
                model_id,
                round_number,
                "No response returned from model".to_string(),
            );
            result.failed = true;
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
        match self.models.complete(&model, prompt, max_tokens).await {
            Ok(text) if !text.trim().is_empty() => Some(text),
            Ok(_) => None,
            Err(error) => {
                log::warn!("Debate moderator call failed: {error}");
                None
            }
        }
    }

    /// Save the debate and push the new state to the UI. Returns false (and
    /// reports the error) when the save failed.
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
                emit_debate_persist_error(
                    &self.events,
                    &self.session_id,
                    &self.debate_id,
                    round_number,
                    debate,
                    &error,
                );
                false
            }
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
            if turn.content.trim().is_empty() {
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
        if let Some(recap) = self.ask_chair(prompt, 700, round_number).await {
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
            self.emit(CanvasStreamEvent::DebateComplete {
                session_id: self.session_id.clone(),
                debate_id: self.debate_id.clone(),
            });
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

async fn route_for_tiles(
    state: &State<'_, AppState>,
    session: &CanvasSession,
    tile_ids: &[String],
) -> Result<super::shared::ModelRoute, String> {
    let (source_has_vault_context, source_twin_provider) =
        source_tile_context_provider(session, tile_ids);
    let settings = state.settings_service.read().await;
    if source_has_vault_context {
        resolve_model_route(
            &PromptType::Decision,
            &ContextMode::Twin,
            source_twin_provider.as_deref(),
            settings.get(),
        )
    } else {
        resolve_model_route(
            &PromptType::Standard,
            &ContextMode::KnowledgeSearch,
            None,
            settings.get(),
        )
    }
}

fn normalize_participants(models: Vec<String>) -> Result<Vec<String>, String> {
    let mut seen = HashSet::new();
    let mut models = models;
    models.retain(|model| seen.insert(model.clone()));
    if models.len() < 2 {
        return Err(
            "A debate needs at least two different models (local Ollama mode runs a single model)"
                .to_string(),
        );
    }
    Ok(models)
}

#[derive(Debug)]
struct PreparedDebate {
    debate: Debate,
    source_content: String,
    max_rounds: u32,
}

/// Build the debate record `start_debate` persists before the task runs.
fn prepare_new_debate(
    session: &CanvasSession,
    mut request: DebateStartRequest,
) -> Result<PreparedDebate, String> {
    request.participating_models = normalize_participants(request.participating_models)?;
    let max_rounds = logic::clamp_max_rounds(request.max_rounds);
    let source_content = build_source_content(
        session,
        &request.source_tile_ids,
        &request.participating_models,
    );
    let max_x = session
        .prompt_tiles
        .iter()
        .flat_map(|tile| {
            tile.responses
                .values()
                .map(|response| response.position.x + response.position.width)
        })
        .fold(0.0_f64, f64::max);

    let debate = Debate {
        participating_models: request.participating_models.clone(),
        source_tile_ids: request.source_tile_ids.clone(),
        status: "active".to_string(),
        position: TilePosition {
            x: max_x + 100.0,
            y: 100.0,
            width: 400.0,
            height: 300.0,
        },
        debate_mode: request.debate_mode.clone(),
        reasoning_effort: request.reasoning_effort.clone(),
        format: logic::DEBATE_FORMAT_TURNS.to_string(),
        stances: logic::initial_stances(&request.participating_models),
        max_rounds,
        created_at: Utc::now(),
        ..Debate::default()
    };
    Ok(PreparedDebate {
        debate,
        source_content,
        max_rounds,
    })
}

/// Returns whether the moderator still has to assign sides.
fn reopen_for_continuation(debate: &mut Debate, models: Vec<String>) -> bool {
    let needs_framing = debate.stances.is_empty();
    if needs_framing {
        debate.participating_models = models;
        debate.format = logic::DEBATE_FORMAT_TURNS.to_string();
    } else if logic::active_speakers(&debate.stances).len() < 2 {
        for stance in &mut debate.stances {
            stance.status = logic::STATUS_ACTIVE.to_string();
        }
    }
    debate.status = "active".to_string();
    debate.stop_reason = None;
    needs_framing
}

/// Speaker name and question stored on the latest round, when that round has
/// a moderator note.
fn continuation_handoff(debate: &Debate) -> (Option<String>, Option<String>) {
    debate
        .rounds
        .last()
        .and_then(|round| round.moderator.clone())
        .map(|note| (note.next_speaker, note.question))
        .unwrap_or((None, None))
}

fn live_runtime(
    window: tauri::Window,
    session_id: String,
    debate_id: String,
    state: &AppState,
    provider: ModelProviderRoute,
    reasoning_effort: String,
    chair_model: Option<String>,
) -> DebateRuntime<LiveDebateModels, WindowEmitter> {
    DebateRuntime {
        models: LiveDebateModels {
            openrouter: state.openrouter.clone(),
            ollama: state.ollama.clone(),
            provider,
            reasoning_effort,
            session_id: session_id.clone(),
        },
        events: WindowEmitter { window },
        session_id,
        debate_id,
        canvas_store: state.canvas_store.clone(),
        chair_model,
        turn_idle_timeout: TURN_IDLE_TIMEOUT,
    }
}

async fn run_started_debate<C, E>(
    runtime: DebateRuntime<C, E>,
    mut debate: Debate,
    source_content: String,
    rounds_to_run: u32,
) where
    C: DebateModelClient,
    E: DebateEmitter,
{
    let first_speaker = runtime.frame(&mut debate, &source_content).await;
    if !runtime.persist(&debate, 0).await {
        return;
    }
    runtime
        .run(
            debate,
            source_content,
            rounds_to_run,
            first_speaker,
            None,
            None,
        )
        .await;
}

async fn run_continued_debate<C, E>(
    runtime: DebateRuntime<C, E>,
    mut debate: Debate,
    source_content: String,
    needs_framing: bool,
    steer: String,
    last_next: Option<String>,
    last_question: Option<String>,
) where
    C: DebateModelClient,
    E: DebateEmitter,
{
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
            Some(steer),
        )
        .await;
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

    let model_route = route_for_tiles(&state, &session, &request.source_tile_ids).await?;
    request.participating_models = effective_model_ids(&model_route, &request.participating_models);
    let reasoning_effort = request.reasoning_effort.clone();
    let PreparedDebate {
        debate,
        source_content,
        max_rounds,
    } = prepare_new_debate(&session, request)?;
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

    let _ = window.emit(
        "canvas-stream",
        CanvasStreamEvent::DebateCreated {
            session_id: session_id.clone(),
            debate: debate.clone(),
        },
    );

    let chair_model = resolve_chair_model(
        &state.settings_service,
        &model_route.provider,
        &debate.participating_models,
    )
    .await;
    let runtime = live_runtime(
        window,
        session_id,
        debate_id.clone(),
        &state,
        model_route.provider.clone(),
        reasoning_effort,
        chair_model,
    );

    tauri::async_runtime::spawn(async move {
        run_started_debate(runtime, debate, source_content, max_rounds).await;
    });

    Ok(debate_id)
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
    let mut debate = session
        .debates
        .iter()
        .find(|d| d.id == debate_id)
        .ok_or_else(|| "Debate not found".to_string())?
        .clone();
    let model_route = route_for_tiles(&state, &session, &debate.source_tile_ids).await?;
    let models = effective_model_ids(&model_route, &debate.participating_models);
    let source_content = build_source_content(&session, &debate.source_tile_ids, &models);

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
        resolve_chair_model(&state.settings_service, &model_route.provider, &models).await;
    let DebateContinueRequest {
        prompt,
        reasoning_effort,
    } = request;
    let runtime = live_runtime(
        window,
        session_id,
        debate_id,
        &state,
        model_route.provider,
        reasoning_effort,
        chair_model,
    );

    // Legacy debates (everyone spoke at once) become turn-taking from here on.
    let needs_framing = reopen_for_continuation(&mut debate, models);
    let (last_next, last_question) = continuation_handoff(&debate);

    tauri::async_runtime::spawn(async move {
        run_continued_debate(
            runtime,
            debate,
            source_content,
            needs_framing,
            prompt,
            last_next,
            last_question,
        )
        .await;
    });

    Ok(())
}

/// Record which side convinced the person, and why. Saved on the debate, as
/// a trace event, and as a candidate twin record awaiting review.
#[tauri::command]
pub async fn record_debate_verdict(
    session_id: String,
    debate_id: String,
    request: DebateVerdictRequest,
    state: State<'_, AppState>,
) -> Result<Debate, String> {
    record_debate_verdict_with(
        &state.canvas_store,
        &state.twin_store,
        &session_id,
        &debate_id,
        request,
    )
    .await
}

async fn record_debate_verdict_with(
    canvas_store: &Arc<RwLock<CanvasStore>>,
    twin_store: &Arc<RwLock<TwinStore>>,
    session_id: &str,
    debate_id: &str,
    request: DebateVerdictRequest,
) -> Result<Debate, String> {
    let session = {
        let mut store = canvas_store.write().await;
        store.get_session(session_id).map_err(|e| e.to_string())?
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
        let mut twin_store = twin_store.write().await;
        twin_store
            .append_trace_event(
                session_id,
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

    let content = logic::verdict_record_content(
        debate.question.as_deref(),
        winner_stance.as_deref(),
        rationale.as_deref(),
    );
    let record = UserRecordCreate {
        kind: UserRecordKind::ReasoningPattern,
        content,
        evidence_refs: vec![EvidenceRef {
            trace_id: session_id.to_string(),
            event_id: trace_event.id.clone(),
            session_id: session_id.to_string(),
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
    let record_id = {
        let mut twin_store = twin_store.write().await;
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
        let mut store = canvas_store.write().await;
        store
            .update_debate(session_id, &debate)
            .map_err(|e| e.to_string())?;
    }
    Ok(debate)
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

/// Same contract as `emit_persistence_error` but for debates. Emits a
/// `DebateError` per speaker in the last round so the UI has something
/// concrete to render.
fn emit_debate_persist_error<E: DebateEmitter>(
    events: &E,
    session_id: &str,
    debate_id: &str,
    round_number: u32,
    debate_state: &Debate,
    error: &anyhow::Error,
) {
    log::error!(
        "Failed to persist debate '{}' round {} for session '{}': {}",
        debate_id,
        round_number,
        session_id,
        error
    );

    let model_ids: Vec<String> = debate_state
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
        events.emit(CanvasStreamEvent::DebateError {
            session_id: session_id.to_string(),
            debate_id: debate_id.to_string(),
            model_id,
            error: message.clone(),
            round_number,
        });
    }
}

#[cfg(test)]
#[path = "debate_tests.rs"]
mod tests;
