use super::canvas::TileContextNote;
use serde::{Deserialize, Serialize};

/// The material actually supplied to a Canvas request, not a claim of factual verification.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CanvasContextReceipt {
    pub status: String,
    pub provider: String,
    pub models: Vec<String>,
    pub notes: Vec<TileContextNote>,
    pub messages: Vec<ContextMessage>,
    pub system_prompt: Option<String>,
    pub includes_memory: bool,
    pub memory: Option<String>,
    pub note_excerpts: Vec<CanvasNoteExcerpt>,
    pub destination: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CanvasNoteExcerpt {
    pub note_id: String,
    pub text: String,
    pub selection: String,
    pub original_chars: Option<usize>,
    pub included_chars: usize,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextMessage {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SynthesisSource {
    pub tile_id: String,
    pub model_id: String,
    pub response_id: String,
}
