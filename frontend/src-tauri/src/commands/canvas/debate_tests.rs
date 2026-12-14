//! Behavioral tests for the debate command loop.
//!
//! A scripted model client stands in for OpenRouter/Ollama. The tests drive
//! `run_started_debate` / `run_continued_debate` / `record_debate_verdict_with`,
//! which are the functions the Tauri commands spawn or delegate to.

use super::{
    continuation_handoff, prepare_new_debate, record_debate_verdict_with, reopen_for_continuation,
    resolve_verdict_winner, run_continued_debate, run_started_debate, DebateEmitter,
    DebateModelClient, DebateRuntime, TURN_IDLE_TIMEOUT,
};
use crate::commands::canvas::test_support::{build_response, build_tile};
use crate::models::canvas::{
    CanvasSession, CanvasStreamEvent, Debate, DebateModeratorNote, DebateResponse, DebateRound,
    DebateStartRequest, DebateVerdictRequest, SessionCreate,
};
use crate::models::twin::{PromotionState, TraceEventType, UserRecordKind};
use crate::services::canvas_store::CanvasStore;
use crate::services::debate::{self as logic, DEBATE_FORMAT_TURNS};
use crate::services::openrouter::StreamUpdate;
use crate::services::twin::TwinStore;
use anyhow::anyhow;
use futures::stream::{self, Stream};
use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;
use tempfile::TempDir;
use tokio::sync::RwLock;

const ALPHA: &str = "openai/alpha";
const BETA: &str = "anthropic/beta";
const CHAIR: &str = "openrouter/chair";
const DEBATE_ID: &str = "debate-1";

fn source() -> String {
    "Prompt: Ship the patch?\nalpha answered: ship it\nbeta answered: wait\n".to_string()
}

fn opening(first_speaker: &str) -> String {
    format!(
        r#"{{"question":"Ship the patch?","stances":[{{"speaker":"alpha","stance":"Ship now"}},{{"speaker":"beta","stance":"Wait for tests"}}],"first_speaker":"{first_speaker}"}}"#
    )
}

fn held(body: &str) -> String {
    format!("{body}\nPOSITION: held")
}

fn moved(body: &str, side: &str) -> String {
    format!("{body}\nPOSITION: moved - {side}")
}

fn conceded(body: &str) -> String {
    format!("{body}\nPOSITION: conceded")
}

fn started_debate(max_rounds: u32) -> Debate {
    Debate {
        id: DEBATE_ID.to_string(),
        participating_models: vec![ALPHA.to_string(), BETA.to_string()],
        stances: logic::initial_stances(&[ALPHA.to_string(), BETA.to_string()]),
        format: DEBATE_FORMAT_TURNS.to_string(),
        max_rounds,
        status: "active".to_string(),
        reasoning_effort: "none".to_string(),
        ..Debate::default()
    }
}

#[derive(Clone)]
struct ModelCall {
    kind: &'static str,
    model_id: String,
    prompt: String,
    max_tokens: Option<u32>,
}

enum PlannedStream {
    Chunks {
        model_id: String,
        chunks: Vec<(String, Option<f64>)>,
    },
    Hang {
        model_id: String,
        first: String,
        dropped: Arc<AtomicBool>,
    },
    Fail {
        model_id: String,
        message: String,
    },
    ErrorAfter {
        model_id: String,
        chunks: Vec<String>,
        message: String,
    },
}

impl PlannedStream {
    fn model_id(&self) -> &str {
        match self {
            PlannedStream::Chunks { model_id, .. }
            | PlannedStream::Hang { model_id, .. }
            | PlannedStream::Fail { model_id, .. }
            | PlannedStream::ErrorAfter { model_id, .. } => model_id,
        }
    }

    fn into_stream(self) -> anyhow::Result<super::UpdateStream> {
        match self {
            PlannedStream::Chunks { chunks, .. } => {
                let updates = chunks.into_iter().map(|(text, cost_usd)| {
                    Ok(StreamUpdate {
                        content: text,
                        cost_usd,
                    })
                });
                Ok(Box::pin(stream::iter(updates)))
            }
            PlannedStream::Hang { first, dropped, .. } => Ok(Box::pin(HungStream {
                dropped,
                first: Some(StreamUpdate {
                    content: first,
                    cost_usd: None,
                }),
            })),
            PlannedStream::Fail { message, .. } => Err(anyhow!(message)),
            PlannedStream::ErrorAfter {
                chunks, message, ..
            } => {
                let mut updates: Vec<anyhow::Result<StreamUpdate>> = chunks
                    .into_iter()
                    .map(|text| {
                        Ok(StreamUpdate {
                            content: text,
                            cost_usd: None,
                        })
                    })
                    .collect();
                updates.push(Err(anyhow!(message)));
                Ok(Box::pin(stream::iter(updates)))
            }
        }
    }
}

struct HungStream {
    dropped: Arc<AtomicBool>,
    first: Option<StreamUpdate>,
}

impl Drop for HungStream {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::SeqCst);
    }
}

impl Stream for HungStream {
    type Item = anyhow::Result<StreamUpdate>;

    fn poll_next(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        if let Some(update) = this.first.take() {
            Poll::Ready(Some(Ok(update)))
        } else {
            Poll::Pending
        }
    }
}

enum PlannedChair {
    Text(String),
    Fail(String),
}

struct ScriptState {
    streams: VecDeque<PlannedStream>,
    chairs: VecDeque<PlannedChair>,
    calls: Vec<ModelCall>,
}

#[derive(Clone)]
struct ScriptedModels {
    inner: Arc<Mutex<ScriptState>>,
}

impl ScriptedModels {
    fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(ScriptState {
                streams: VecDeque::new(),
                chairs: VecDeque::new(),
                calls: Vec::new(),
            })),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ScriptState> {
        self.inner.lock().expect("script lock")
    }

    fn stream_chunks(&self, model_id: &str, chunks: Vec<(String, Option<f64>)>) {
        self.lock().streams.push_back(PlannedStream::Chunks {
            model_id: model_id.to_string(),
            chunks,
        });
    }

    fn stream_text(&self, model_id: &str, text: &str) {
        self.stream_chunks(model_id, vec![(text.to_string(), None)]);
    }

    fn stream_hang(&self, model_id: &str, first: &str, dropped: Arc<AtomicBool>) {
        self.lock().streams.push_back(PlannedStream::Hang {
            model_id: model_id.to_string(),
            first: first.to_string(),
            dropped,
        });
    }

    fn stream_fail(&self, model_id: &str, message: &str) {
        self.lock().streams.push_back(PlannedStream::Fail {
            model_id: model_id.to_string(),
            message: message.to_string(),
        });
    }

    fn stream_error_after(&self, model_id: &str, chunks: Vec<&str>, message: &str) {
        self.lock().streams.push_back(PlannedStream::ErrorAfter {
            model_id: model_id.to_string(),
            chunks: chunks.into_iter().map(str::to_string).collect(),
            message: message.to_string(),
        });
    }

    fn chair_text(&self, text: &str) {
        self.lock()
            .chairs
            .push_back(PlannedChair::Text(text.to_string()));
    }

    fn chair_fail(&self, message: &str) {
        self.lock()
            .chairs
            .push_back(PlannedChair::Fail(message.to_string()));
    }

    fn calls(&self) -> Vec<ModelCall> {
        self.lock().calls.clone()
    }
}

impl DebateModelClient for ScriptedModels {
    async fn open_stream(
        &self,
        model_id: &str,
        prompt: String,
    ) -> anyhow::Result<super::UpdateStream> {
        let planned = {
            let mut state = self.lock();
            state.calls.push(ModelCall {
                kind: "stream",
                model_id: model_id.to_string(),
                prompt: prompt.clone(),
                max_tokens: None,
            });
            let planned = state.streams.pop_front().unwrap_or_else(|| {
                panic!("no scripted stream left for {model_id}");
            });
            assert_eq!(
                planned.model_id(),
                model_id,
                "stream called {model_id}, script had {}",
                planned.model_id()
            );
            planned
        };
        planned.into_stream()
    }

    async fn complete(
        &self,
        model_id: &str,
        prompt: String,
        max_tokens: u32,
    ) -> anyhow::Result<String> {
        let planned = {
            let mut state = self.lock();
            state.calls.push(ModelCall {
                kind: "chair",
                model_id: model_id.to_string(),
                prompt,
                max_tokens: Some(max_tokens),
            });
            state
                .chairs
                .pop_front()
                .unwrap_or_else(|| panic!("no scripted chair reply left for {model_id}"))
        };
        assert_eq!(model_id, CHAIR, "chair call used {model_id}");
        match planned {
            PlannedChair::Text(text) => Ok(text),
            PlannedChair::Fail(message) => Err(anyhow!(message)),
        }
    }
}

#[derive(Clone, Default)]
struct EventLog {
    events: Arc<Mutex<Vec<CanvasStreamEvent>>>,
}

impl DebateEmitter for EventLog {
    fn emit(&self, event: CanvasStreamEvent) {
        self.events.lock().expect("event log").push(event);
    }
}

impl EventLog {
    fn snapshot(&self) -> Vec<CanvasStreamEvent> {
        self.events.lock().expect("event log").clone()
    }
}

struct Fixture {
    _dir: TempDir,
    canvas_dir: std::path::PathBuf,
    store: Arc<RwLock<CanvasStore>>,
    twin: Arc<RwLock<TwinStore>>,
    session_id: String,
    models: ScriptedModels,
    events: EventLog,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let canvas_dir = dir.path().join("canvas");
        let mut store = CanvasStore::new(canvas_dir.clone());
        let session = store
            .create_session(SessionCreate {
                title: "Debate".to_string(),
                description: None,
                tags: Vec::new(),
            })
            .expect("session");
        let twin_dir = dir.path().join("twin");
        Self {
            session_id: session.id,
            store: Arc::new(RwLock::new(store)),
            twin: Arc::new(RwLock::new(TwinStore::new(twin_dir))),
            models: ScriptedModels::new(),
            events: EventLog::default(),
            canvas_dir,
            _dir: dir,
        }
    }

    fn runtime(&self) -> DebateRuntime<ScriptedModels, EventLog> {
        DebateRuntime {
            models: self.models.clone(),
            events: self.events.clone(),
            session_id: self.session_id.clone(),
            debate_id: DEBATE_ID.to_string(),
            canvas_store: Arc::clone(&self.store),
            chair_model: Some(CHAIR.to_string()),
            turn_idle_timeout: Duration::from_millis(100),
        }
    }

    async fn seed(&self, debate: &Debate) {
        self.store
            .write()
            .await
            .add_debate(&self.session_id, debate.clone())
            .expect("seed debate");
    }

    /// Read the debate back from disk, not from the in-memory cache.
    async fn reload(&self) -> Debate {
        let mut store = CanvasStore::new(self.canvas_dir.clone());
        store
            .get_session(&self.session_id)
            .expect("reload session")
            .debates
            .into_iter()
            .find(|debate| debate.id == DEBATE_ID)
            .expect("reloaded debate")
    }
}

fn event_name(event: &CanvasStreamEvent) -> &'static str {
    match event {
        CanvasStreamEvent::TileCreated { .. } => "tile_created",
        CanvasStreamEvent::Chunk { .. } => "chunk",
        CanvasStreamEvent::Complete { .. } => "complete",
        CanvasStreamEvent::Error { .. } => "error",
        CanvasStreamEvent::ModelsAdded { .. } => "models_added",
        CanvasStreamEvent::ContextNotes { .. } => "context_notes",
        CanvasStreamEvent::SessionSaved { .. } => "session_saved",
        CanvasStreamEvent::WorkingMemoryUpdated { .. } => "working_memory_updated",
        CanvasStreamEvent::DebateCreated { .. } => "debate_created",
        CanvasStreamEvent::RoundStart { .. } => "round_start",
        CanvasStreamEvent::DebateChunk { .. } => "debate_chunk",
        CanvasStreamEvent::ModelComplete { .. } => "model_complete",
        CanvasStreamEvent::DebateError { .. } => "debate_error",
        CanvasStreamEvent::DebateComplete { .. } => "debate_complete",
        CanvasStreamEvent::DebateRecapUpdated { .. } => "debate_recap_updated",
        CanvasStreamEvent::DebateUpdated { .. } => "debate_updated",
        CanvasStreamEvent::DebateTurnStart { .. } => "debate_turn_start",
        CanvasStreamEvent::DebateModerating { .. } => "debate_moderating",
    }
}

fn assert_frontend_contract(events: &[CanvasStreamEvent], session_id: &str) {
    for event in events {
        let value = serde_json::to_value(event).expect("event json");
        assert_eq!(value["type"], event_name(event));
        assert_eq!(value["session_id"], session_id);
        assert_eq!(value["debate_id"], DEBATE_ID);
    }
}

fn skeleton(events: &[CanvasStreamEvent]) -> Vec<&'static str> {
    let mut names: Vec<&str> = events.iter().map(event_name).collect();
    names.dedup();
    names
}

fn stream_prompts<'a>(calls: &'a [ModelCall], model_id: &str) -> Vec<&'a str> {
    calls
        .iter()
        .filter(|call| call.kind == "stream" && call.model_id == model_id)
        .map(|call| call.prompt.as_str())
        .collect()
}

fn chair_caps(calls: &[ModelCall]) -> Vec<u32> {
    calls
        .iter()
        .filter(|call| call.kind == "chair")
        .map(|call| call.max_tokens.expect("chair call records max_tokens"))
        .collect()
}

fn debate_with_stances() -> Debate {
    use crate::models::canvas::DebateStance;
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

#[test]
fn speaker_idle_timeout_stays_sixty_seconds() {
    assert_eq!(TURN_IDLE_TIMEOUT, Duration::from_secs(60));
}

#[test]
fn prepare_rejects_one_model_dedupes_and_caps_openings() {
    let long = "a".repeat(logic::OPENING_ANSWER_CHAR_CAP + 80);
    let mut tile = build_tile("tile-1", "Ship the patch?", ALPHA, &long, None, None);
    let mut beta = build_response(BETA, "short answer");
    beta.position.x = 900.0;
    beta.position.width = 100.0;
    tile.responses.get_mut(ALPHA).expect("alpha").position.width = 400.0;
    tile.responses.insert(BETA.to_string(), beta);
    let session = CanvasSession {
        prompt_tiles: vec![tile],
        ..CanvasSession::default()
    };

    let err = prepare_new_debate(
        &session,
        DebateStartRequest {
            source_tile_ids: vec!["tile-1".to_string()],
            participating_models: vec![ALPHA.to_string()],
            debate_mode: "auto".to_string(),
            max_rounds: 4,
            reasoning_effort: "none".to_string(),
        },
    )
    .expect_err("one model");
    assert!(err.contains("at least two"));

    let prepared = prepare_new_debate(
        &session,
        DebateStartRequest {
            source_tile_ids: vec!["tile-1".to_string()],
            participating_models: vec![BETA.to_string(), ALPHA.to_string(), BETA.to_string()],
            debate_mode: "auto".to_string(),
            max_rounds: 99,
            reasoning_effort: "low".to_string(),
        },
    )
    .expect("two models");
    assert_eq!(
        prepared.debate.participating_models,
        vec![BETA.to_string(), ALPHA.to_string()]
    );
    assert_eq!(prepared.max_rounds, logic::HARD_MAX_ROUNDS);
    assert_eq!(prepared.debate.max_rounds, logic::HARD_MAX_ROUNDS);
    assert_eq!(prepared.debate.format, DEBATE_FORMAT_TURNS);
    assert_eq!(prepared.debate.status, "active");
    assert_eq!(prepared.debate.position.x, 1100.0);
    assert!(prepared.source_content.contains("Prompt: Ship the patch?"));
    assert!(prepared.source_content.contains(" […]"));
    assert!(!prepared.source_content.contains(&long));
    assert!(prepared.source_content.contains("short answer"));

    let defaults = prepare_new_debate(
        &session,
        DebateStartRequest {
            source_tile_ids: vec!["tile-1".to_string()],
            participating_models: vec![ALPHA.to_string(), BETA.to_string()],
            debate_mode: "auto".to_string(),
            max_rounds: 0,
            reasoning_effort: "none".to_string(),
        },
    )
    .expect("default rounds");
    assert_eq!(defaults.max_rounds, logic::DEFAULT_MAX_ROUNDS);
}

#[test]
fn continuation_reopens_conceded_sides_and_frames_legacy_debates() {
    let mut debate = started_debate(4);
    debate.stances[1].status = logic::STATUS_CONCEDED.to_string();
    debate.status = "completed".to_string();
    debate.stop_reason = Some(logic::STOP_CONCESSION.to_string());
    assert!(!reopen_for_continuation(
        &mut debate,
        vec![ALPHA.to_string(), BETA.to_string()]
    ));
    assert!(debate
        .stances
        .iter()
        .all(|stance| stance.status == logic::STATUS_ACTIVE));
    assert_eq!(debate.status, "active");
    assert!(debate.stop_reason.is_none());

    let mut legacy = Debate {
        participating_models: vec!["old".to_string()],
        format: String::new(),
        ..Debate::default()
    };
    assert!(reopen_for_continuation(
        &mut legacy,
        vec![ALPHA.to_string(), BETA.to_string()]
    ));
    assert_eq!(legacy.format, DEBATE_FORMAT_TURNS);
    assert_eq!(
        legacy.participating_models,
        vec![ALPHA.to_string(), BETA.to_string()]
    );
}

#[test]
fn continuation_handoff_reads_only_the_last_round() {
    let mut debate = started_debate(4);
    debate.rounds = vec![
        DebateRound {
            round_number: 1,
            topic: "Round 1".to_string(),
            responses: Vec::new(),
            moderator: Some(DebateModeratorNote {
                crux: Some("rent".to_string()),
                question: Some("earlier question".to_string()),
                next_speaker: Some("beta".to_string()),
            }),
            created_at: chrono::Utc::now(),
        },
        DebateRound {
            round_number: 2,
            topic: "Round 2".to_string(),
            responses: Vec::new(),
            moderator: None,
            created_at: chrono::Utc::now(),
        },
    ];
    assert_eq!(continuation_handoff(&debate), (None, None));
}

#[tokio::test]
async fn rounds_follow_moderator_order_and_carry_context() {
    let fixture = Fixture::new();
    let beta_cost = 0.04;
    fixture.models.chair_text(&opening("beta"));
    fixture.models.stream_chunks(
        BETA,
        vec![
            (
                "alpha, you said \"ship it\" but the suite is red.\n".to_string(),
                None,
            ),
            ("POSITION: held".to_string(), Some(0.02)),
            (String::new(), Some(beta_cost)),
        ],
    );
    fixture.models.stream_text(
        ALPHA,
        &moved(
            "beta, \"the suite is red\" is yesterday.",
            "Ship behind a flag",
        ),
    );
    fixture.models.chair_text(
        r#"{"crux":"Whether red tests block the patch","question":"beta, which test is still red?","next_speaker":"alpha"}"#,
    );
    fixture
        .models
        .stream_text(ALPHA, &held("beta, \"the suite is red\" names no test."));
    fixture.models.stream_text(
        BETA,
        &held("alpha, the flag does not fix \"the suite is red\"."),
    );
    fixture
        .models
        .chair_text("  Both sides held. The crux is the red suite.  ");

    let debate = started_debate(4);
    fixture.seed(&debate).await;
    run_started_debate(fixture.runtime(), debate, source(), 4).await;

    let saved = fixture.reload().await;
    assert_eq!(saved.status, "completed");
    assert_eq!(saved.stop_reason.as_deref(), Some(logic::STOP_SETTLED));
    assert_eq!(saved.question.as_deref(), Some("Ship the patch?"));
    assert_eq!(
        saved.crux.as_deref(),
        Some("Whether red tests block the patch")
    );
    assert_eq!(
        saved.recap.as_deref(),
        Some("Both sides held. The crux is the red suite.")
    );
    assert_eq!(saved.rounds.len(), 2);
    assert_eq!(
        saved.rounds[0]
            .responses
            .iter()
            .map(|response| response.model_id.as_str())
            .collect::<Vec<_>>(),
        vec![BETA, ALPHA]
    );
    assert_eq!(
        saved.rounds[1]
            .responses
            .iter()
            .map(|response| response.model_id.as_str())
            .collect::<Vec<_>>(),
        vec![ALPHA, BETA]
    );
    let beta_turn = &saved.rounds[0].responses[0];
    assert_eq!(
        beta_turn.content,
        "alpha, you said \"ship it\" but the suite is red."
    );
    assert!(!beta_turn.content.contains("POSITION"));
    assert_eq!(beta_turn.position.as_deref(), Some("held"));
    assert_eq!(beta_turn.cost_usd, Some(beta_cost));
    let alpha_turn = &saved.rounds[0].responses[1];
    assert_eq!(alpha_turn.position.as_deref(), Some("moved"));
    assert_eq!(alpha_turn.stance.as_deref(), Some("Ship now"));
    assert_eq!(saved.stances[0].stance, "Ship behind a flag");
    assert_eq!(
        saved.rounds[1].responses[0].stance.as_deref(),
        Some("Ship behind a flag")
    );
    assert_eq!(
        saved.rounds[0]
            .moderator
            .as_ref()
            .and_then(|note| note.next_speaker.as_deref()),
        Some("alpha")
    );
    assert!(saved.rounds[1].moderator.is_none());

    let calls = fixture.models.calls();
    assert_eq!(chair_caps(&calls), vec![600, 400, 700]);
    let beta_prompts = stream_prompts(&calls, BETA);
    let alpha_prompts = stream_prompts(&calls, ALPHA);
    assert_eq!(beta_prompts.len(), 2);
    assert_eq!(alpha_prompts.len(), 2);
    assert!(beta_prompts[0].contains("You open it"));
    assert!(beta_prompts[0].contains("The question: Ship the patch?"));
    assert!(!beta_prompts[0].contains("[Round 1, so far]"));
    assert!(alpha_prompts[0].contains("[Round 1, so far]"));
    assert!(alpha_prompts[0].contains("the suite is red"));
    assert!(alpha_prompts[0].contains("Your side: Ship now"));
    assert!(beta_prompts[1].contains("Ship behind a flag"));
    assert!(beta_prompts[1].contains("[Round 1]"));
    assert!(beta_prompts[1].contains("The moderator's question: beta, which test is still red?"));
    assert!(calls.iter().any(|call| {
        call.kind == "chair" && call.max_tokens == Some(700) && call.prompt.contains("suite is red")
    }));

    let events = fixture.events.snapshot();
    assert_frontend_contract(&events, &fixture.session_id);
    assert_eq!(
        skeleton(&events),
        vec![
            "debate_moderating",
            "debate_updated",
            "round_start",
            "debate_turn_start",
            "debate_chunk",
            "model_complete",
            "debate_turn_start",
            "debate_chunk",
            "model_complete",
            "debate_moderating",
            "debate_updated",
            "round_start",
            "debate_turn_start",
            "debate_chunk",
            "model_complete",
            "debate_turn_start",
            "debate_chunk",
            "model_complete",
            "debate_updated",
            "debate_moderating",
            "debate_recap_updated",
            "debate_updated",
            "debate_complete",
        ]
    );
    let speakers: Vec<&str> = events
        .iter()
        .filter_map(|event| match event {
            CanvasStreamEvent::DebateTurnStart { model_id, .. } => Some(model_id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(speakers, vec![BETA, ALPHA, ALPHA, BETA]);
    let beta_chunks: String = events
        .iter()
        .filter_map(|event| match event {
            CanvasStreamEvent::DebateChunk {
                model_id,
                chunk,
                round_number,
                ..
            } if model_id == BETA && *round_number == 1 => Some(chunk.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        beta_chunks,
        "alpha, you said \"ship it\" but the suite is red.\nPOSITION: held"
    );
    assert!(events.iter().any(|event| matches!(
        event,
        CanvasStreamEvent::ModelComplete {
            model_id,
            round_number: 1,
            cost_usd: Some(cost),
            ..
        } if model_id == BETA && *cost == beta_cost
    )));
}

#[tokio::test]
async fn concession_stops_after_the_position_line_is_parsed() {
    let fixture = Fixture::new();
    fixture.models.chair_text(&opening("beta"));
    fixture
        .models
        .stream_text(BETA, &held("alpha, \"ship it\" ignores the red suite."));
    fixture
        .models
        .stream_text(ALPHA, &conceded("beta, the red suite is decisive."));
    fixture.models.chair_text("Alpha conceded.");

    let debate = started_debate(4);
    fixture.seed(&debate).await;
    run_started_debate(fixture.runtime(), debate, source(), 4).await;

    let saved = fixture.reload().await;
    assert_eq!(saved.stop_reason.as_deref(), Some(logic::STOP_CONCESSION));
    assert_eq!(saved.rounds.len(), 1);
    assert_eq!(saved.stances[0].status, logic::STATUS_CONCEDED);
    assert_eq!(saved.stances[1].status, logic::STATUS_ACTIVE);
    assert_eq!(
        saved.rounds[0].responses[1].position.as_deref(),
        Some("conceded")
    );
    assert!(!saved.rounds[0].responses[1].content.contains("POSITION"));
    let calls = fixture.models.calls();
    assert_eq!(stream_prompts(&calls, ALPHA).len(), 1);
    assert!(stream_prompts(&calls, ALPHA)[0].contains("red suite"));
    assert_eq!(chair_caps(&calls), vec![600, 700]);
}

#[tokio::test]
async fn idle_timeout_cancels_a_hung_stream_and_the_other_speaker_continues() {
    let fixture = Fixture::new();
    let dropped = Arc::new(AtomicBool::new(false));
    fixture.models.chair_text(&opening("alpha"));
    fixture
        .models
        .stream_hang(ALPHA, "beta, \"wait\" is ", Arc::clone(&dropped));
    fixture
        .models
        .stream_text(BETA, &held("alpha stopped mid-sentence."));
    fixture
        .models
        .chair_text(r#"{"crux":"hang","question":"go on","next_speaker":"beta"}"#);
    fixture.models.stream_text(BETA, &held("still waiting."));
    fixture.models.stream_text(ALPHA, &held("continuing."));
    fixture.models.chair_text("Recap after the timeout.");

    let debate = started_debate(4);
    fixture.seed(&debate).await;
    run_started_debate(fixture.runtime(), debate, source(), 4).await;

    assert!(
        dropped.load(Ordering::SeqCst),
        "the hung stream was not dropped"
    );
    let saved = fixture.reload().await;
    assert_eq!(saved.status, "completed");
    assert_eq!(saved.rounds.len(), 2);
    assert_eq!(saved.rounds[0].responses[0].model_id, ALPHA);
    assert_eq!(saved.rounds[0].responses[0].content, "beta, \"wait\" is");
    assert_eq!(saved.rounds[0].responses[1].model_id, BETA);
    let events = fixture.events.snapshot();
    let timeout_errors: Vec<&str> = events
        .iter()
        .filter_map(|event| match event {
            CanvasStreamEvent::DebateError {
                model_id, error, ..
            } if model_id == ALPHA => Some(error.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        timeout_errors
            .iter()
            .any(|error| error.starts_with("Stream idle timeout")),
        "errors: {timeout_errors:?}"
    );
    let calls = fixture.models.calls();
    let stream_order: Vec<&str> = calls
        .iter()
        .filter(|call| call.kind == "stream")
        .map(|call| call.model_id.as_str())
        .collect();
    assert_eq!(stream_order, vec![ALPHA, BETA, BETA, ALPHA]);
}

#[tokio::test]
async fn partial_stream_error_is_kept_and_a_failed_open_is_skipped() {
    let fixture = Fixture::new();
    fixture.models.chair_text(&opening("alpha"));
    fixture.models.stream_error_after(
        ALPHA,
        vec!["beta said \"wait\".\n", "POSITION: held"],
        "provider exploded",
    );
    fixture
        .models
        .stream_text(BETA, &held("alpha, that quote is incomplete."));
    fixture
        .models
        .chair_text(r#"{"crux":"errors","question":"again","next_speaker":"beta"}"#);
    fixture.models.stream_fail(BETA, "connection reset");
    fixture
        .models
        .stream_text(ALPHA, &held("beta never connected."));
    fixture.models.chair_text("Recap.");

    let debate = started_debate(4);
    fixture.seed(&debate).await;
    run_started_debate(fixture.runtime(), debate, source(), 4).await;

    let saved = fixture.reload().await;
    assert_eq!(saved.stop_reason.as_deref(), Some(logic::STOP_SETTLED));
    assert_eq!(saved.rounds[0].responses.len(), 2);
    assert_eq!(saved.rounds[0].responses[0].content, "beta said \"wait\".");
    assert_eq!(
        saved.rounds[0].responses[0].position.as_deref(),
        Some("held")
    );
    assert_eq!(saved.rounds[1].responses.len(), 1);
    assert_eq!(saved.rounds[1].responses[0].model_id, ALPHA);
    let events = fixture.events.snapshot();
    assert!(events.iter().any(|event| matches!(
        event,
        CanvasStreamEvent::DebateError { model_id, error, round_number: 1, .. }
            if model_id == ALPHA && error == "provider exploded"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        CanvasStreamEvent::DebateError { model_id, error, round_number: 2, .. }
            if model_id == BETA && error == "connection reset"
    )));
}

#[tokio::test]
async fn empty_response_is_not_stored_as_a_held_turn() {
    let fixture = Fixture::new();
    fixture.models.chair_text(&opening("alpha"));
    fixture
        .models
        .stream_chunks(ALPHA, vec![("  \n".to_string(), None)]);
    fixture.models.stream_text(
        BETA,
        &held("alpha said nothing, so the suite still blocks it."),
    );
    fixture
        .models
        .chair_text(r#"{"crux":"silence","question":"alpha?","next_speaker":"alpha"}"#);
    fixture.models.stream_text(ALPHA, &held("answering now."));
    fixture.models.stream_text(BETA, &held("still holding."));
    fixture.models.chair_text("Recap.");

    let debate = started_debate(4);
    fixture.seed(&debate).await;
    run_started_debate(fixture.runtime(), debate, source(), 4).await;

    let saved = fixture.reload().await;
    assert_eq!(saved.status, "completed");
    assert!(
        saved.rounds[0]
            .responses
            .iter()
            .all(|response| response.model_id != ALPHA),
        "empty response was stored: {:?}",
        saved.rounds[0]
            .responses
            .iter()
            .map(|response| (&response.model_id, &response.content, &response.position))
            .collect::<Vec<_>>()
    );
    assert_eq!(saved.rounds[0].responses[0].model_id, BETA);
    let events = fixture.events.snapshot();
    assert!(events.iter().any(|event| matches!(
        event,
        CanvasStreamEvent::DebateError { model_id, error, .. }
            if model_id == ALPHA && error == "No response returned from model"
    )));
}

#[tokio::test]
async fn round_cap_and_chair_token_caps_stop_a_debate_that_keeps_moving() {
    let fixture = Fixture::new();
    fixture.models.chair_text(&opening("alpha"));
    for round in 1..=3 {
        fixture.models.stream_text(
            ALPHA,
            &moved(
                &format!("round {round} alpha"),
                &format!("alpha side {round}"),
            ),
        );
        fixture.models.stream_text(
            BETA,
            &moved(
                &format!("round {round} beta"),
                &format!("beta side {round}"),
            ),
        );
        if round < 3 {
            fixture
                .models
                .chair_text(r#"{"crux":"still moving","question":"next?","next_speaker":"alpha"}"#);
        }
    }
    fixture.models.chair_text("Hit the cap.");

    let debate = started_debate(3);
    fixture.seed(&debate).await;
    run_started_debate(fixture.runtime(), debate, source(), 3).await;

    let saved = fixture.reload().await;
    assert_eq!(saved.rounds.len(), 3);
    assert_eq!(saved.stop_reason.as_deref(), Some(logic::STOP_ROUND_LIMIT));
    assert_eq!(saved.status, "completed");
    assert_eq!(
        chair_caps(&fixture.models.calls()),
        vec![600, 400, 400, 700]
    );
    let stream_count = fixture
        .models
        .calls()
        .iter()
        .filter(|call| call.kind == "stream")
        .count();
    assert_eq!(stream_count, 6);
}

#[tokio::test]
async fn every_speaker_failing_cancels_later_rounds() {
    let fixture = Fixture::new();
    fixture.models.chair_text(&opening("alpha"));
    fixture.models.stream_fail(ALPHA, "alpha down");
    fixture.models.stream_fail(BETA, "beta down");

    let debate = started_debate(4);
    fixture.seed(&debate).await;
    run_started_debate(fixture.runtime(), debate, source(), 4).await;

    let saved = fixture.reload().await;
    assert_eq!(saved.status, "completed");
    assert_eq!(saved.stop_reason.as_deref(), Some("error"));
    assert!(saved.rounds.is_empty());
    assert!(saved.recap.is_none());
    let calls = fixture.models.calls();
    assert_eq!(chair_caps(&calls), vec![600]);
    assert_eq!(calls.iter().filter(|call| call.kind == "stream").count(), 2);
    let events = fixture.events.snapshot();
    assert_frontend_contract(&events, &fixture.session_id);
    assert!(events
        .iter()
        .any(|event| matches!(event, CanvasStreamEvent::DebateComplete { .. })));
    let error_models: Vec<&str> = events
        .iter()
        .filter_map(|event| match event {
            CanvasStreamEvent::DebateError { model_id, .. } => Some(model_id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(error_models, vec![ALPHA, BETA]);
}

#[tokio::test]
async fn moderator_errors_fall_back_and_do_not_abort_the_rounds() {
    let fixture = Fixture::new();
    fixture.models.chair_fail("chair down");
    fixture
        .models
        .stream_text(ALPHA, &held("opening for the fallback side."));
    fixture.models.stream_text(BETA, &held("opening against."));
    fixture.models.chair_fail("moderator down");
    fixture.models.stream_text(BETA, &held("still against."));
    fixture.models.stream_text(ALPHA, &held("still for."));
    fixture.models.chair_fail("recap down");

    let debate = started_debate(4);
    fixture.seed(&debate).await;
    run_started_debate(fixture.runtime(), debate, source(), 4).await;

    let saved = fixture.reload().await;
    assert_eq!(saved.status, "completed");
    assert_eq!(saved.stop_reason.as_deref(), Some(logic::STOP_SETTLED));
    assert!(saved.question.is_none());
    assert!(saved.recap.is_none());
    assert!(saved.stances[0].stance.starts_with("For"));
    assert!(saved.stances[1].stance.starts_with("Against"));
    assert_eq!(saved.rounds.len(), 2);
    let calls = fixture.models.calls();
    let alpha_prompts = stream_prompts(&calls, ALPHA);
    assert!(alpha_prompts[0].contains("You open it"));
    assert!(alpha_prompts[0].contains("Your side: For"));
    assert!(!alpha_prompts[0].contains("The question:"));
}

#[tokio::test]
async fn continuation_passes_steer_prior_transcript_and_reopens_a_side() {
    let fixture = Fixture::new();
    let mut debate = started_debate(4);
    debate.status = "completed".to_string();
    debate.stop_reason = Some(logic::STOP_CONCESSION.to_string());
    debate.question = Some("Ship the patch?".to_string());
    debate.stances[0].stance = "Ship now".to_string();
    debate.stances[1].status = logic::STATUS_CONCEDED.to_string();
    debate.rounds = vec![DebateRound {
        round_number: 1,
        topic: "Round 1".to_string(),
        responses: vec![DebateResponse {
            model_id: BETA.to_string(),
            model_name: "beta".to_string(),
            content: "rent is fine".to_string(),
            stance: Some("Wait for tests".to_string()),
            cost_usd: None,
            position: Some("held".to_string()),
        }],
        moderator: Some(DebateModeratorNote {
            crux: Some("deadline".to_string()),
            question: Some("what about the deadline?".to_string()),
            next_speaker: Some("beta".to_string()),
        }),
        created_at: chrono::Utc::now(),
    }];
    let participants = debate.participating_models.clone();
    let needs_framing = reopen_for_continuation(&mut debate, participants);
    let (last_next, last_question) = continuation_handoff(&debate);
    assert!(!needs_framing);
    assert!(debate
        .stances
        .iter()
        .all(|stance| stance.status == "active"));

    fixture
        .models
        .stream_text(BETA, &held("the deadline still slips."));
    fixture
        .models
        .stream_text(ALPHA, &held("the deadline is the point."));
    fixture.models.chair_text("Continued recap.");

    fixture.seed(&debate).await;
    run_continued_debate(
        fixture.runtime(),
        debate,
        source(),
        needs_framing,
        "Focus on the deadline".to_string(),
        last_next,
        last_question,
    )
    .await;

    let saved = fixture.reload().await;
    assert_eq!(saved.rounds.len(), 2);
    assert_eq!(saved.rounds[1].responses[0].model_id, BETA);
    assert_eq!(saved.rounds[1].topic, "Focus on the deadline");
    assert_eq!(saved.stop_reason.as_deref(), Some(logic::STOP_SETTLED));
    let calls = fixture.models.calls();
    let beta_prompt = stream_prompts(&calls, BETA)[0];
    let alpha_prompt = stream_prompts(&calls, ALPHA)[0];
    assert!(beta_prompt.contains("wants this addressed: Focus on the deadline"));
    assert!(beta_prompt.contains("The moderator's question: what about the deadline?"));
    assert!(beta_prompt.contains("rent is fine"));
    assert!(alpha_prompt.contains("Focus on the deadline"));
    assert!(alpha_prompt.contains("[Round 2, so far]"));
    assert!(alpha_prompt.contains("the deadline still slips"));
    assert_eq!(chair_caps(&calls), vec![700]);
}

#[tokio::test]
async fn verdict_persists_the_parsed_winner_trace_and_candidate_record() {
    let fixture = Fixture::new();
    let mut debate = started_debate(4);
    debate.status = "completed".to_string();
    debate.question = Some("Ship the patch?".to_string());
    debate.crux = Some("the red suite".to_string());
    debate.source_tile_ids = vec!["tile-1".to_string()];
    debate.stances[0].stance = "Ship now".to_string();
    debate.stances[0].opening_stance = "For: make the strongest case in favour".to_string();
    debate.rounds = vec![DebateRound {
        round_number: 1,
        topic: "Round 1".to_string(),
        responses: Vec::new(),
        moderator: None,
        created_at: chrono::Utc::now(),
    }];
    debate.stop_reason = Some(logic::STOP_SETTLED.to_string());
    fixture.seed(&debate).await;

    let saved = record_debate_verdict_with(
        &fixture.store,
        &fixture.twin,
        &fixture.session_id,
        DEBATE_ID,
        DebateVerdictRequest {
            winner_model_id: Some(ALPHA.to_string()),
            rationale: Some("  the tests were red  ".to_string()),
        },
    )
    .await
    .expect("verdict");

    let verdict = saved.verdict.expect("verdict stored");
    assert_eq!(verdict.winner_model_id.as_deref(), Some(ALPHA));
    assert_eq!(verdict.winner_stance.as_deref(), Some("Ship now"));
    assert_eq!(verdict.rationale.as_deref(), Some("the tests were red"));
    let reloaded = fixture.reload().await;
    assert_eq!(
        reloaded
            .verdict
            .as_ref()
            .and_then(|item| item.winner_stance.as_deref()),
        Some("Ship now")
    );

    let mut twin = fixture.twin.write().await;
    let trace = twin.get_session_trace(&fixture.session_id).expect("trace");
    assert_eq!(trace.events.len(), 1);
    assert_eq!(
        trace.events[0].event_type,
        TraceEventType::DebateVerdictRecorded
    );
    assert_eq!(trace.events[0].payload["winner_model_id"], ALPHA);
    assert_eq!(trace.events[0].payload["winner_stance"], "Ship now");
    assert_eq!(trace.events[0].payload["rounds"], 1);

    let records = twin.list_user_records().expect("records");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].kind, UserRecordKind::ReasoningPattern);
    assert_eq!(records[0].promotion_state, PromotionState::Candidate);
    assert!(records[0].content.contains("Ship now"));
    assert!(records[0].content.contains("Why: the tests were red"));
    assert!(!records[0].content.contains("strongest case"));
    assert_eq!(records[0].metadata["winner_model_id"], ALPHA);
    assert_eq!(verdict.record_id.as_deref(), Some(records[0].id.as_str()));
    assert_eq!(
        records[0].evidence_refs[0].tile_id.as_deref(),
        Some("tile-1")
    );
}

#[tokio::test]
async fn verdict_rejects_unknown_models_empty_debates_and_a_second_pick() {
    let fixture = Fixture::new();
    let mut debate = started_debate(4);
    debate.rounds = vec![DebateRound {
        round_number: 1,
        topic: "Round 1".to_string(),
        responses: Vec::new(),
        moderator: None,
        created_at: chrono::Utc::now(),
    }];
    fixture.seed(&debate).await;

    let unknown = record_debate_verdict_with(
        &fixture.store,
        &fixture.twin,
        &fixture.session_id,
        DEBATE_ID,
        DebateVerdictRequest {
            winner_model_id: Some("other/model".to_string()),
            rationale: None,
        },
    )
    .await
    .expect_err("unknown model");
    assert!(unknown.contains("not in this debate"));

    let neither = record_debate_verdict_with(
        &fixture.store,
        &fixture.twin,
        &fixture.session_id,
        DEBATE_ID,
        DebateVerdictRequest {
            winner_model_id: None,
            rationale: Some("   ".to_string()),
        },
    )
    .await
    .expect("neither");
    assert!(neither.verdict.as_ref().unwrap().winner_model_id.is_none());
    assert!(neither.verdict.as_ref().unwrap().rationale.is_none());
    let records = fixture
        .twin
        .write()
        .await
        .list_user_records()
        .expect("records");
    assert!(records[0].content.contains("no side was convincing"));
    assert!(!records[0].content.contains("Why:"));

    let again = record_debate_verdict_with(
        &fixture.store,
        &fixture.twin,
        &fixture.session_id,
        DEBATE_ID,
        DebateVerdictRequest {
            winner_model_id: Some(BETA.to_string()),
            rationale: None,
        },
    )
    .await
    .expect_err("second verdict");
    assert!(again.contains("already recorded"));

    let mut empty = started_debate(4);
    empty.id = "debate-empty".to_string();
    fixture.seed(&empty).await;
    let too_soon = record_debate_verdict_with(
        &fixture.store,
        &fixture.twin,
        &fixture.session_id,
        "debate-empty",
        DebateVerdictRequest {
            winner_model_id: Some(ALPHA.to_string()),
            rationale: None,
        },
    )
    .await
    .expect_err("no rounds");
    assert!(too_soon.contains("Wait for the debate to finish"));
}
