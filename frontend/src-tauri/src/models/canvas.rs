use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::models::twin::TwinContextRecord;

/// Canvas session containing prompts and model responses
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CanvasSession {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub prompt_tiles: Vec<PromptTile>,
    #[serde(default)]
    pub debates: Vec<Debate>,
    #[serde(default)]
    pub viewport: CanvasViewport,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default = "default_status")]
    pub status: String,
    #[serde(default)]
    pub pinned_note_ids: Vec<String>,
    #[serde(default)]
    pub branch_memories: HashMap<String, CanvasWorkingMemory>,
}

fn default_status() -> String {
    "draft".to_string()
}

impl CanvasSession {
    /// Every tile above a reply to this tile or debate. A debate's source answers
    /// are its parents.
    pub fn ancestors(&self, tile_id: Option<&str>, debate_id: Option<&str>) -> Vec<&PromptTile> {
        let mut parents = vec![(tile_id, debate_id)];
        let mut found: Vec<&PromptTile> = Vec::new();
        while let Some((tile_id, debate_id)) = parents.pop() {
            let sources = self
                .debates
                .iter()
                .find(|debate| Some(debate.id.as_str()) == debate_id)
                .map_or(&[][..], |debate| &debate.source_tile_ids);
            for tile in &self.prompt_tiles {
                let is_parent = Some(tile.id.as_str()) == tile_id || sources.contains(&tile.id);
                if is_parent && !found.iter().any(|known| known.id == tile.id) {
                    found.push(tile);
                    parents.push((
                        tile.parent_tile_id.as_deref(),
                        tile.parent_debate_id.as_deref(),
                    ));
                }
            }
        }
        found
    }
}

impl Default for CanvasSession {
    fn default() -> Self {
        let now = Utc::now();
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            title: "Untitled Session".to_string(),
            description: None,
            prompt_tiles: Vec::new(),
            debates: Vec::new(),
            viewport: CanvasViewport::default(),
            created_at: now,
            updated_at: now,
            tags: Vec::new(),
            status: "draft".to_string(),
            pinned_note_ids: Vec::new(),
            branch_memories: HashMap::new(),
        }
    }
}

/// Compiled short-term state for one canvas branch.
///
/// This is the compact artifact injected into follow-up prompts. It is rewritten
/// by a sleep-time compile after a tile or debate round completes — not a
/// truncated transcript.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct CanvasWorkingMemory {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub updated_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub compiled_from_tile_id: Option<String>,
    #[serde(default)]
    pub question: String,
    #[serde(default)]
    pub constraints: Vec<String>,
    #[serde(default)]
    pub open_questions: Vec<String>,
    #[serde(default)]
    pub decisions: Vec<String>,
    #[serde(default)]
    pub tried: Vec<String>,
    #[serde(default)]
    pub model_positions: Vec<ModelPosition>,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub goal: String,
    #[serde(default)]
    pub discussed: String,
    #[serde(default)]
    pub nuances: String,
    #[serde(default)]
    pub retrieval_cues: Vec<String>,
    #[serde(default)]
    pub needs_vault: Option<bool>,
    #[serde(default)]
    pub compacted_turn_count: u32,
}

impl CanvasWorkingMemory {
    pub fn is_empty(&self) -> bool {
        self.goal.trim().is_empty()
            && self.discussed.trim().is_empty()
            && self.nuances.trim().is_empty()
            && self.summary.trim().is_empty()
            && self.question.trim().is_empty()
            && self.constraints.is_empty()
            && self.open_questions.is_empty()
            && self.decisions.is_empty()
            && self.tried.is_empty()
            && self.model_positions.is_empty()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct ModelPosition {
    pub model_id: String,
    pub stance: String,
}

/// Canvas viewport state for zoom/pan
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CanvasViewport {
    pub x: f64,
    pub y: f64,
    pub zoom: f64,
}

impl Default for CanvasViewport {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            zoom: 1.0,
        }
    }
}

/// A note used as context for a tile prompt
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TileContextNote {
    pub id: String,
    pub title: String,
    pub snippet: String,
    pub score: f32,
    #[serde(default)]
    pub pinned: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PromptType {
    #[default]
    Standard,
    Decision,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct DecisionPromptMetadata {
    pub decision: String,
    /// Episode id this decision repeats; consumed by the external eval harness.
    #[serde(default)]
    pub repeat_of: Option<String>,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub stakes: Option<String>,
    #[serde(default)]
    pub initial_leaning: Option<String>,
    #[serde(default)]
    pub review_date: Option<String>,
}

/// A tile on the canvas containing a prompt and model responses
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromptTile {
    pub id: String,
    #[serde(default)]
    pub prompt_type: PromptType,
    pub prompt: String,
    #[serde(default)]
    pub system_prompt: Option<String>,
    pub models: Vec<String>,
    #[serde(default)]
    pub responses: HashMap<String, ModelResponse>,
    pub position: TilePosition,
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub context_mode: ContextMode,
    #[serde(default)]
    pub parent_tile_id: Option<String>,
    #[serde(default)]
    pub parent_model_id: Option<String>,
    #[serde(default)]
    pub parent_debate_id: Option<String>,
    #[serde(default)]
    pub context_notes: Vec<TileContextNote>,
    #[serde(default)]
    pub approved_twin_records: Vec<TwinContextRecord>,
    #[serde(default)]
    pub candidate_twin_records: Vec<TwinContextRecord>,
    #[serde(default)]
    pub twin_answer_mode: TwinAnswerMode,
    #[serde(default)]
    pub twin_llm_provider: Option<String>,
    #[serde(default)]
    pub decision_metadata: Option<DecisionPromptMetadata>,
    #[serde(default)]
    pub decision_episode_id: Option<String>,
    #[serde(default)]
    pub web_search: bool,
    #[serde(default = "default_web_search_max_results")]
    pub web_search_max_results: u32,
    #[serde(default = "default_reasoning_effort")]
    pub reasoning_effort: String,
    #[serde(default = "default_temperature")]
    pub temperature: f64,
}

impl Default for PromptTile {
    fn default() -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            prompt_type: PromptType::default(),
            prompt: String::new(),
            system_prompt: None,
            models: Vec::new(),
            responses: HashMap::new(),
            position: TilePosition::default(),
            created_at: Utc::now(),
            context_mode: ContextMode::default(),
            parent_tile_id: None,
            parent_model_id: None,
            parent_debate_id: None,
            context_notes: Vec::new(),
            approved_twin_records: Vec::new(),
            candidate_twin_records: Vec::new(),
            twin_answer_mode: TwinAnswerMode::default(),
            twin_llm_provider: None,
            decision_metadata: None,
            decision_episode_id: None,
            web_search: false,
            web_search_max_results: default_web_search_max_results(),
            reasoning_effort: default_reasoning_effort(),
            temperature: default_temperature(),
        }
    }
}

/// Position and size of a tile on the canvas
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TilePosition {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Default for TilePosition {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            width: 400.0,
            height: 300.0,
        }
    }
}

/// Context mode for branching conversations.
/// Values match what the frontend sends: none, full_history, compact, knowledge_search.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ContextMode {
    #[default]
    None,
    FullHistory,
    Compact,
    /// Old saved sessions call it "semantic".
    #[serde(alias = "semantic")]
    KnowledgeSearch,
    Twin,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TwinAnswerMode {
    Advisor,
    #[default]
    Simulation,
}

/// Response from a single model
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelResponse {
    pub id: String,
    pub model_id: String,
    pub model_name: String,
    pub content: String,
    pub status: ResponseStatus,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub cost_usd: Option<f64>,
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub position: TilePosition,
}

impl Default for ModelResponse {
    fn default() -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            model_id: String::new(),
            model_name: String::new(),
            content: String::new(),
            status: ResponseStatus::Pending,
            error: None,
            cost_usd: None,
            created_at: Utc::now(),
            position: TilePosition {
                x: 0.0,
                y: 0.0,
                width: 280.0,
                height: 200.0,
            },
        }
    }
}

/// Status of a model response
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum ResponseStatus {
    #[default]
    Pending,
    Streaming,
    Completed,
    Error,
}

/// A debate between models (restructured from DebateRound)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Debate {
    pub id: String,
    #[serde(default)]
    pub participating_models: Vec<String>,
    #[serde(default)]
    pub source_tile_ids: Vec<String>,
    #[serde(default)]
    pub rounds: Vec<DebateRound>,
    #[serde(default = "default_debate_status")]
    pub status: String,
    #[serde(default)]
    pub position: TilePosition,
    #[serde(default)]
    pub debate_mode: String,
    #[serde(default = "default_reasoning_effort")]
    pub reasoning_effort: String,
    #[serde(default)]
    pub recap: Option<String>,
    #[serde(default)]
    pub recap_updated_at: Option<DateTime<Utc>>,
    /// `"turns"` for moderated turn-taking debates. Empty for legacy debates
    /// where every model spoke at once each round.
    #[serde(default)]
    pub format: String,
    /// The question the moderator framed for the debate.
    #[serde(default)]
    pub question: Option<String>,
    /// The side each participant defends. Updated when a speaker moves or concedes.
    #[serde(default)]
    pub stances: Vec<DebateStance>,
    /// Latest crux named by the moderator.
    #[serde(default)]
    pub crux: Option<String>,
    /// Why the debate stopped: `settled`, `concession`, or `round_limit`.
    #[serde(default)]
    pub stop_reason: Option<String>,
    #[serde(default)]
    pub max_rounds: u32,
    /// The side the user said convinced them.
    #[serde(default)]
    pub verdict: Option<DebateVerdict>,
    pub created_at: DateTime<Utc>,
}

/// The side one participant defends in a turn-taking debate.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DebateStance {
    pub model_id: String,
    pub model_name: String,
    /// Current side, in a few words.
    pub stance: String,
    /// The side assigned at the start, kept so moves are visible.
    #[serde(default)]
    pub opening_stance: String,
    /// `active` or `conceded`. Conceded speakers sit out later rounds.
    #[serde(default = "default_stance_status")]
    pub status: String,
}

fn default_stance_status() -> String {
    "active".to_string()
}

/// The moderator's note after a round.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct DebateModeratorNote {
    #[serde(default)]
    pub crux: Option<String>,
    #[serde(default)]
    pub question: Option<String>,
    #[serde(default)]
    pub next_speaker: Option<String>,
}

/// Which side convinced the user, captured as twin evidence.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DebateVerdict {
    /// `None` when the user said no side convinced them.
    #[serde(default)]
    pub winner_model_id: Option<String>,
    #[serde(default)]
    pub winner_stance: Option<String>,
    #[serde(default)]
    pub rationale: Option<String>,
    pub recorded_at: DateTime<Utc>,
    #[serde(default)]
    pub trace_event_id: Option<String>,
    #[serde(default)]
    pub record_id: Option<String>,
}

fn default_debate_status() -> String {
    "active".to_string()
}

impl Default for Debate {
    fn default() -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            participating_models: Vec::new(),
            source_tile_ids: Vec::new(),
            rounds: Vec::new(),
            status: "active".to_string(),
            position: TilePosition::default(),
            debate_mode: "auto".to_string(),
            reasoning_effort: default_reasoning_effort(),
            recap: None,
            recap_updated_at: None,
            format: String::new(),
            question: None,
            stances: Vec::new(),
            crux: None,
            stop_reason: None,
            max_rounds: 0,
            verdict: None,
            created_at: Utc::now(),
        }
    }
}

/// A single round in a debate
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DebateRound {
    pub round_number: u32,
    pub topic: String,
    pub responses: Vec<DebateResponse>,
    /// Moderator's crux and question after this round (turn-taking debates).
    #[serde(default)]
    pub moderator: Option<DebateModeratorNote>,
    pub created_at: DateTime<Utc>,
}

/// A model's response in a debate
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DebateResponse {
    pub model_id: String,
    pub model_name: String,
    pub content: String,
    pub stance: Option<String>,
    #[serde(default)]
    pub cost_usd: Option<f64>,
    /// What the speaker reported at the end of the turn: `held`, `moved`, or `conceded`.
    #[serde(default)]
    pub position: Option<String>,
}

/// Request to create a new session
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionCreate {
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
}

/// Request to update a session
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SessionUpdate {
    pub title: Option<String>,
    pub description: Option<String>,
    pub tags: Option<Vec<String>>,
    pub status: Option<String>,
    pub viewport: Option<CanvasViewport>,
    pub pinned_note_ids: Option<Vec<String>>,
}

/// Minimal session metadata for list views
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionMeta {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    pub tile_count: usize,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub tags: Vec<String>,
    pub status: String,
}

impl From<&CanvasSession> for SessionMeta {
    fn from(session: &CanvasSession) -> Self {
        Self {
            id: session.id.clone(),
            title: session.title.clone(),
            description: session.description.clone(),
            tile_count: session.prompt_tiles.len(),
            created_at: session.created_at,
            updated_at: session.updated_at,
            tags: session.tags.clone(),
            status: session.status.clone(),
        }
    }
}

/// Request to send a prompt to models
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromptRequest {
    pub prompt: String,
    #[serde(default)]
    pub prompt_type: PromptType,
    #[serde(default)]
    pub system_prompt: Option<String>,
    pub models: Vec<String>,
    #[serde(default)]
    pub position: Option<TilePosition>,
    #[serde(default)]
    pub context_mode: ContextMode,
    #[serde(default)]
    pub twin_answer_mode: TwinAnswerMode,
    #[serde(default)]
    pub twin_llm_provider: Option<String>,
    #[serde(default)]
    pub decision_metadata: Option<DecisionPromptMetadata>,
    /// Set when a saved decision is answered again, to keep its outcome out of the prompt.
    #[serde(skip)]
    pub decision_episode_id: Option<String>,
    #[serde(default)]
    pub parent_tile_id: Option<String>,
    #[serde(default)]
    pub parent_model_id: Option<String>,
    #[serde(default)]
    pub parent_debate_id: Option<String>,
    #[serde(default = "default_temperature")]
    pub temperature: f64,
    #[serde(default)]
    pub web_search: bool,
    #[serde(default = "default_web_search_max_results")]
    pub web_search_max_results: u32,
    #[serde(default = "default_reasoning_effort")]
    pub reasoning_effort: String,
}

fn default_temperature() -> f64 {
    0.7
}

fn default_web_search_max_results() -> u32 {
    5
}

fn default_reasoning_effort() -> String {
    "none".to_string()
}

/// Available LLM model information
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AvailableModel {
    pub id: String,
    pub name: String,
    pub provider: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub context_length: Option<u32>,
    #[serde(default)]
    pub pricing: Option<ModelPricing>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn prompt_request_defaults_web_search_max_results_when_omitted() {
        let request: PromptRequest = serde_json::from_value(json!({
            "prompt": "hello",
            "models": ["openai/gpt-4"]
        }))
        .unwrap();

        assert_eq!(request.web_search_max_results, 5);
        assert_eq!(request.prompt_type, PromptType::Standard);
        assert_eq!(request.context_mode, ContextMode::None);
        assert_eq!(request.reasoning_effort, "none");
    }

    #[test]
    fn prompt_tile_without_a_temperature_loads_as_the_old_default() {
        let mut saved = serde_json::to_value(PromptTile::default()).unwrap();
        saved.as_object_mut().unwrap().remove("temperature");

        let tile: PromptTile = serde_json::from_value(saved).unwrap();

        assert_eq!(tile.temperature, 0.7);
    }

    #[test]
    fn prompt_tile_defaults_web_search_max_results_when_omitted() {
        let tile: PromptTile = serde_json::from_value(json!({
            "id": "tile-1",
            "prompt": "hello",
            "models": ["openai/gpt-4"],
            "responses": {},
            "position": {
                "x": 0.0,
                "y": 0.0,
                "width": 400.0,
                "height": 300.0
            },
            "created_at": "2026-03-17T00:00:00Z"
        }))
        .unwrap();

        assert_eq!(tile.web_search_max_results, 5);
        assert_eq!(tile.twin_answer_mode, TwinAnswerMode::Simulation);
        assert_eq!(tile.prompt_type, PromptType::Standard);
        assert_eq!(tile.reasoning_effort, "none");
        assert!(tile.approved_twin_records.is_empty());
    }

    #[test]
    fn decision_prompt_request_deserializes_metadata() {
        let request: PromptRequest = serde_json::from_value(json!({
            "prompt": "Should I build Decision Mirror first?",
            "prompt_type": "decision",
            "models": ["openai/gpt-4"],
            "decision_metadata": {
                "decision": "Should I build Decision Mirror first?",
                "options": ["Decision Mirror", "Topology"],
                "stakes": "Product direction",
                "initial_leaning": "Decision Mirror",
                "review_date": "2026-05-15"
            }
        }))
        .unwrap();

        assert_eq!(request.prompt_type, PromptType::Decision);
        let metadata = request
            .decision_metadata
            .expect("decision metadata should deserialize");
        assert_eq!(metadata.options.len(), 2);
        assert_eq!(metadata.review_date.as_deref(), Some("2026-05-15"));
    }

    #[test]
    fn prompt_request_accepts_twin_context_mode_and_answer_mode() {
        let request: PromptRequest = serde_json::from_value(json!({
            "prompt": "What would my twin do?",
            "models": ["openai/gpt-4"],
            "context_mode": "twin",
            "twin_answer_mode": "simulation"
        }))
        .unwrap();

        assert_eq!(request.context_mode, ContextMode::Twin);
        assert_eq!(request.twin_answer_mode, TwinAnswerMode::Simulation);
    }

    #[test]
    fn old_session_files_with_removed_fields_still_load() {
        let session: CanvasSession = serde_json::from_value(json!({
            "id": "session-1",
            "title": "Legacy session",
            "created_at": "2026-03-17T00:00:00Z",
            "updated_at": "2026-03-17T00:00:00Z",
            "working_memory": { "version": 1, "question": "Which one?", "note_ids": ["n1"] },
            "prompt_tiles": [{
                "id": "tile-1",
                "prompt": "Which one?",
                "models": ["m"],
                "position": { "x": 0.0, "y": 0.0, "width": 200.0, "height": 120.0 },
                "created_at": "2026-03-17T00:00:00Z",
                "context_mode": "semantic",
                "responses": { "m": {
                    "id": "r", "model_id": "m", "model_name": "M", "content": "Oslo",
                    "status": "completed", "tokens_used": 12,
                    "created_at": "2026-03-17T00:00:00Z"
                } },
                "twin_context_policy": "approved_plus_relevant_candidates"
            }],
            "branch_memories": {
                "tile-1::m": { "question": "Which one?", "summary": "Two left.", "note_ids": ["n1"] }
            }
        }))
        .unwrap();

        assert_eq!(session.branch_memories["tile-1::m"].summary, "Two left.");
        let tile = &session.prompt_tiles[0];
        assert_eq!(tile.prompt, "Which one?");
        assert_eq!(tile.responses["m"].content, "Oslo");
        assert_eq!(tile.context_mode, ContextMode::KnowledgeSearch);
    }

    #[test]
    fn tile_created_event_serializes_tile_inline() {
        let tile = PromptTile {
            id: "tile-1".to_string(),
            prompt: "hello".to_string(),
            ..Default::default()
        };

        let event = CanvasStreamEvent::TileCreated {
            session_id: "session-1".to_string(),
            tile: Box::new(tile),
        };

        let value = serde_json::to_value(&event).unwrap();
        assert_eq!(value["type"], "tile_created");
        assert_eq!(value["session_id"], "session-1");
        assert_eq!(value["tile"]["id"], "tile-1");
        assert_eq!(value["tile"]["prompt"], "hello");
        assert!(value["tile"].is_object());

        let restored: CanvasStreamEvent = serde_json::from_value(value).unwrap();
        match restored {
            CanvasStreamEvent::TileCreated { session_id, tile } => {
                assert_eq!(session_id, "session-1");
                assert_eq!(tile.id, "tile-1");
                assert_eq!(tile.prompt, "hello");
            }
            other => panic!("expected tile_created, got {other:?}"),
        }
    }
}

/// Model pricing information
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelPricing {
    pub prompt: f64,
    pub completion: f64,
}

/// Update tile position request
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TilePositionUpdate {
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub width: Option<f64>,
    #[serde(default)]
    pub height: Option<f64>,
}

/// Streaming events emitted to the Tauri frontend via window.emit()
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CanvasStreamEvent {
    TileCreated {
        session_id: String,
        // Boxed so the stream-event enum stays small. Serde writes `Box<T>` as `T`.
        tile: Box<PromptTile>,
    },
    Chunk {
        session_id: String,
        tile_id: String,
        model_id: String,
        chunk: String,
    },
    Complete {
        session_id: String,
        tile_id: String,
        model_id: String,
        cost_usd: Option<f64>,
    },
    Error {
        session_id: String,
        tile_id: String,
        model_id: String,
        error: String,
    },
    ModelsAdded {
        session_id: String,
        tile_id: String,
        responses: HashMap<String, ModelResponse>,
    },
    ContextNotes {
        session_id: String,
        tile_id: String,
        notes: Vec<TileContextNote>,
    },
    SessionSaved {
        session_id: String,
    },
    WorkingMemoryUpdated {
        session_id: String,
        working_memory: CanvasWorkingMemory,
        #[serde(default)]
        branch_key: String,
    },
    DebateCreated {
        session_id: String,
        debate: Debate,
    },
    RoundStart {
        session_id: String,
        debate_id: String,
        round_number: u32,
    },
    DebateChunk {
        session_id: String,
        debate_id: String,
        model_id: String,
        chunk: String,
        round_number: u32,
    },
    ModelComplete {
        session_id: String,
        debate_id: String,
        model_id: String,
        round_number: u32,
        cost_usd: Option<f64>,
    },
    DebateError {
        session_id: String,
        debate_id: String,
        model_id: String,
        error: String,
        round_number: u32,
    },
    DebateComplete {
        session_id: String,
        debate_id: String,
    },
    DebateRecapUpdated {
        session_id: String,
        debate_id: String,
        recap: String,
    },
    /// Full debate state after stances are set and after each round.
    DebateUpdated {
        session_id: String,
        debate_id: String,
        debate: Debate,
    },
    /// One speaker takes the floor in a turn-taking debate.
    DebateTurnStart {
        session_id: String,
        debate_id: String,
        model_id: String,
        round_number: u32,
    },
    /// The moderator is framing the debate or reading a round.
    DebateModerating {
        session_id: String,
        debate_id: String,
        round_number: u32,
    },
}

/// Request to start a debate
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DebateStartRequest {
    pub source_tile_ids: Vec<String>,
    pub participating_models: Vec<String>,
    #[serde(default = "default_max_rounds")]
    pub max_rounds: u32,
    #[serde(default = "default_reasoning_effort")]
    pub reasoning_effort: String,
}

fn default_max_rounds() -> u32 {
    crate::services::debate::DEFAULT_MAX_ROUNDS
}

/// Request to continue a debate
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DebateContinueRequest {
    pub prompt: String,
    #[serde(default = "default_reasoning_effort")]
    pub reasoning_effort: String,
}

/// The user's pick of the side that convinced them
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DebateVerdictRequest {
    /// `None` means no side convinced them.
    #[serde(default)]
    pub winner_model_id: Option<String>,
    #[serde(default)]
    pub rationale: Option<String>,
}

/// Request to add models to an existing tile
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AddModelsRequest {
    pub model_ids: Vec<String>,
}

/// LLM node position update request
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LLMNodePositionUpdate {
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub width: Option<f64>,
    #[serde(default)]
    pub height: Option<f64>,
}
