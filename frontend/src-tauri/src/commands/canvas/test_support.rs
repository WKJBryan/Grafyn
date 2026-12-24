//! Test-only builder helpers shared by more than one canvas submodule's test
//! suite, so that no module has to duplicate them.
//! Gated by the `#[cfg(test)] mod test_support;` declaration in `mod.rs`.

use crate::models::canvas::{
    CanvasSession, CanvasViewport, ContextMode, ModelResponse, PromptRequest, PromptTile, PromptType,
    ResponseStatus, TilePosition, TwinAnswerMode,
};
use super::shared::{ModelClient, ModelProviderRoute};
use crate::models::twin::ConstitutionSetup;
use crate::services::ollama::OllamaService;
use crate::services::openrouter::OpenRouterService;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;

pub(super) fn ollama_client(base_url: String) -> ModelClient {
    ModelClient {
        provider: ModelProviderRoute::Ollama,
        openrouter: Arc::new(RwLock::new(OpenRouterService::new(String::new()))),
        ollama: Arc::new(RwLock::new(OllamaService::new(base_url))),
    }
}

pub(super) fn build_response(model_id: &str, content: &str) -> ModelResponse {
    ModelResponse {
        id: format!("resp-{}", model_id),
        model_id: model_id.to_string(),
        model_name: model_id.to_string(),
        content: content.to_string(),
        status: ResponseStatus::Completed,
        error: None,
        cost_usd: None,
        created_at: chrono::Utc::now(),
        position: TilePosition::default(),
    }
}

pub(crate) fn build_tile(
    id: &str,
    prompt: &str,
    model_id: &str,
    response: &str,
    parent_tile_id: Option<&str>,
    parent_model_id: Option<&str>,
) -> PromptTile {
    let mut responses = HashMap::new();
    responses.insert(model_id.to_string(), build_response(model_id, response));

    PromptTile {
        id: id.to_string(),
        prompt_type: PromptType::Standard,
        prompt: prompt.to_string(),
        system_prompt: None,
        models: vec![model_id.to_string()],
        responses,
        position: TilePosition::default(),
        created_at: chrono::Utc::now(),
        context_mode: ContextMode::default(),
        parent_tile_id: parent_tile_id.map(str::to_string),
        parent_model_id: parent_model_id.map(str::to_string),
        parent_debate_id: None,
        context_notes: Vec::new(),
        approved_twin_records: Vec::new(),
        candidate_twin_records: Vec::new(),
        twin_answer_mode: TwinAnswerMode::default(),
        twin_llm_provider: None,
        decision_metadata: None,
        decision_episode_id: None,
        web_search: false,
        web_search_max_results: 5,
        reasoning_effort: "none".to_string(),
        temperature: 0.7,
    }
}

pub(crate) fn build_session(tiles: Vec<PromptTile>) -> CanvasSession {
    CanvasSession {
        id: "session-1".to_string(),
        title: "Canvas".to_string(),
        description: None,
        prompt_tiles: tiles,
        debates: Vec::new(),
        viewport: CanvasViewport::default(),
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
        tags: Vec::new(),
        status: "draft".to_string(),
        pinned_note_ids: Vec::new(),
        branch_memories: HashMap::new(),
    }
}

pub(super) fn build_request(
    prompt: &str,
    parent_tile_id: &str,
    parent_model_id: &str,
    context_mode: ContextMode,
) -> PromptRequest {
    PromptRequest {
        prompt: prompt.to_string(),
        prompt_type: PromptType::Standard,
        system_prompt: None,
        models: vec!["openai/gpt-4".to_string()],
        position: None,
        context_mode,
        twin_answer_mode: TwinAnswerMode::default(),
        twin_llm_provider: None,
        decision_metadata: None,
        decision_episode_id: None,
        parent_tile_id: Some(parent_tile_id.to_string()),
        parent_model_id: Some(parent_model_id.to_string()),
        parent_debate_id: None,
        temperature: 0.7,
        web_search: false,
        web_search_max_results: 5,
        reasoning_effort: "none".to_string(),
    }
}

pub(super) fn build_root_request(prompt: &str, context_mode: ContextMode) -> PromptRequest {
    PromptRequest {
        parent_tile_id: None,
        parent_model_id: None,
        ..build_request(prompt, "", "", context_mode)
    }
}

pub(super) fn test_twin_identity_setup() -> ConstitutionSetup {
    ConstitutionSetup {
        twin_name: Some("Alex Chen".into()),
        twin_role: Some("founder deciding from product evidence".into()),
        source_boundaries: vec!["Use reviewed notes and uploaded interviews only.".into()],
        ..ConstitutionSetup::default()
    }
}
