//! Short-lived, one-use context snapshots. Preview and send share the same assembler.
use super::context::{resolve_prompt_context, ResolvedPromptContext};
use super::shared::{
    effective_model_ids, inherit_prompt_runtime, resolve_runtime_route, validate_runtime_models,
};
use crate::models::canvas::{CanvasSession, ContextMode, PromptRequest, ResponseStatus};
use crate::models::canvas_context::{CanvasContextReceipt, ContextMessage};
use crate::AppState;
use serde::Serialize;
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::State;

struct Prepared {
    created: Instant,
    request: String,
    session: String,
    vault: String,
    destination: String,
    context: ResolvedPromptContext,
}
static PREPARED: OnceLock<Mutex<HashMap<String, Prepared>>> = OnceLock::new();
fn cache() -> &'static Mutex<HashMap<String, Prepared>> {
    PREPARED.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Serialize)]
pub struct PreparedCanvasPrompt {
    pub id: String,
    pub receipt: CanvasContextReceipt,
}

fn request_identity(request: &PromptRequest) -> String {
    let mut value = serde_json::to_value(request).expect("serializable prompt");
    if let Some(object) = value.as_object_mut() {
        object.remove("prepared_context_id");
        object.remove("position");
    }
    value.sort_all_objects();
    value.to_string()
}

fn session_identity(session: &CanvasSession) -> String {
    let mut value = json!({"id": session.id, "pins": session.pinned_note_ids,
        "tiles": session.prompt_tiles, "debates": session.debates,
        "memory": session.working_memory, "branches": session.branch_memories});
    value.sort_all_objects();
    value.to_string()
}

fn receipt(request: &PromptRequest, context: &ResolvedPromptContext) -> CanvasContextReceipt {
    CanvasContextReceipt {
        status: if request.context_mode == ContextMode::None && request.synthesis_sources.is_empty()
        {
            "not_requested".into()
        } else {
            context.retrieval_status.clone()
        },
        provider: request
            .runtime_provider
            .clone()
            .unwrap_or_else(|| "openrouter".into()),
        models: request.models.clone(),
        notes: context.context_notes.clone(),
        messages: context
            .messages
            .iter()
            .map(|m| ContextMessage {
                role: m.role.clone(),
                content: m.content.clone(),
            })
            .collect(),
        system_prompt: context.system_prompt.clone(),
        includes_memory: context.included_memory.is_some(),
        memory: context.included_memory.clone(),
        note_excerpts: context.note_excerpts.clone(),
        destination: context.destination.clone(),
        error: context.retrieval_error.clone(),
    }
}

pub(super) fn context_receipt(
    request: &PromptRequest,
    context: &ResolvedPromptContext,
) -> CanvasContextReceipt {
    receipt(request, context)
}

/// Synthesis is an ordinary prompt with explicit sources, never a decision episode.
fn append_synthesis_sources(
    session: &CanvasSession,
    request: &PromptRequest,
    context: &mut ResolvedPromptContext,
) -> Result<(), String> {
    if request.synthesis_sources.is_empty() {
        return Ok(());
    }
    if request.models.len() != 1
        || request.prompt_type != crate::models::canvas::PromptType::Standard
    {
        return Err("A synthesis draft requires one model and an ordinary prompt".into());
    }
    let mut sources =
        String::from("\nSelected source responses (generated claims, not verified evidence):\n");
    for source in &request.synthesis_sources {
        let tile = session
            .prompt_tiles
            .iter()
            .find(|t| t.id == source.tile_id)
            .ok_or("Synthesis source prompt no longer exists")?;
        let response = tile
            .responses
            .get(&source.model_id)
            .ok_or("Synthesis source response no longer exists")?;
        if response.id != source.response_id || response.status != ResponseStatus::Completed {
            return Err("Synthesis source changed or is incomplete; select it again".into());
        }
        sources.push_str(&format!(
            "\n[SOURCE:{}]\nQuestion: {}\nModel: {}\nAnswer:\n{}\n",
            response.id, tile.prompt, source.model_id, response.content
        ));
        if let Some(recorded) = &response.context_receipt {
            sources.push_str("Exact recorded context for this response (notes, compiled memory and conversation messages):\n");
            sources.push_str(&serde_json::to_string(recorded).map_err(|e| e.to_string())?);
        } else {
            sources.push_str("Source material was not recorded for this older response.\n");
        }
    }
    sources.push_str("\nDraft sections: Supplied evidence; Agreements and disagreements; Assumptions; Working conclusion; Unresolved questions; Next actions. Preserve numerical constraints and uncertainty. Cite only supplied [SOURCE:id] references. A reference is not proof that a claim is true. Never invent studies, quotations or implementation facts.\n");
    let system = context.system_prompt.get_or_insert_with(String::new);
    system.push_str(&sources);
    Ok(())
}

pub(super) async fn resolve_prepared_context(
    state: &AppState,
    session: &CanvasSession,
    request: &PromptRequest,
) -> Result<ResolvedPromptContext, String> {
    if let Some(id) = &request.prepared_context_id {
        let vault = active_vault(state).await?;
        let destination = runtime_destination(state, request).await;
        let current = state
            .canvas_store
            .write()
            .await
            .get_session(&session.id)
            .map_err(|error| error.to_string())?;
        if session_identity(&current) != session_identity(session) {
            return Err("Session changed while preparing to send; review context again".into());
        }
        let mut entries = cache().lock().map_err(|_| "Context preview unavailable")?;
        return consume_prepared(&mut entries, id, request, session, &vault, &destination);
    }
    let vault = active_vault(state).await?;
    let destination = runtime_destination(state, request).await;
    let mut context = resolve_prompt_context(state, session, request).await?;
    append_synthesis_sources(session, request, &mut context)?;
    validate_context_scope(
        &vault,
        &destination,
        &active_vault(state).await?,
        &runtime_destination(state, request).await,
    )?;
    if let Some(error) = &context.retrieval_error {
        return Err(format!("Context retrieval failed: {error}"));
    }
    Ok(context)
}

fn validate_context_scope(
    original_vault: &str,
    original_destination: &str,
    current_vault: &str,
    current_destination: &str,
) -> Result<(), String> {
    if current_vault != original_vault || current_destination != original_destination {
        return Err("Vault or runtime changed while preparing context; review it again".into());
    }
    Ok(())
}

fn consume_prepared(
    entries: &mut HashMap<String, Prepared>,
    id: &str,
    request: &PromptRequest,
    session: &CanvasSession,
    vault: &str,
    destination: &str,
) -> Result<ResolvedPromptContext, String> {
    let entry = entries
        .remove(id)
        .ok_or("Context preview expired; review it again")?;
    if entry.created.elapsed() > Duration::from_secs(300)
        || entry.request != request_identity(request)
        || entry.session != session_identity(session)
        || entry.vault != vault
        || entry.destination != destination
    {
        return Err(
            "Prompt, session, vault or runtime destination changed; review context again".into(),
        );
    }
    if let Some(error) = &entry.context.retrieval_error {
        return Err(format!("Context retrieval failed: {error}"));
    }
    Ok(entry.context)
}

async fn active_vault(state: &AppState) -> Result<String, String> {
    let settings = state.settings_service.read().await;
    let configured =
        crate::services::canvas_working_note::vault_key(&settings.get().effective_vault_path())?;
    let actual = crate::services::canvas_working_note::vault_key(
        state.knowledge_store.read().await.vault_path(),
    )?;
    if configured != actual {
        return Err("Vault is changing; review context again after it finishes".into());
    }
    Ok(actual)
}

async fn runtime_destination(state: &AppState, request: &PromptRequest) -> String {
    if request.runtime_provider.as_deref() == Some("ollama") {
        state.ollama.read().await.base_url().to_string()
    } else {
        "https://openrouter.ai/api/v1".into()
    }
}

#[tauri::command]
pub async fn prepare_canvas_prompt(
    session_id: String,
    mut request: PromptRequest,
    state: State<'_, AppState>,
) -> Result<PreparedCanvasPrompt, String> {
    let settings = state.settings_service.read().await.get().clone();
    let session = state
        .canvas_store
        .write()
        .await
        .get_session(&session_id)
        .map_err(|e| e.to_string())?;
    inherit_prompt_runtime(&mut request, &session, &settings)?;
    let route = resolve_runtime_route(
        &request.prompt_type,
        &request.context_mode,
        request.runtime_provider.as_deref(),
        request.twin_llm_provider.as_deref(),
        &settings,
    )?;
    request.models = effective_model_ids(&route, &request.models);
    request.runtime_provider = Some(route.provider.as_str().into());
    if route.provider == super::shared::ModelProviderRoute::Ollama {
        request.web_search = false;
    }
    validate_runtime_models(state.inner(), &route, &request.models).await?;
    let vault = active_vault(state.inner()).await?;
    let destination = runtime_destination(state.inner(), &request).await;
    let mut context = resolve_prompt_context(state.inner(), &session, &request).await?;
    append_synthesis_sources(&session, &request, &mut context)?;
    validate_context_scope(
        &vault,
        &destination,
        &active_vault(state.inner()).await?,
        &runtime_destination(state.inner(), &request).await,
    )?;
    let current = state
        .canvas_store
        .write()
        .await
        .get_session(&session_id)
        .map_err(|error| error.to_string())?;
    if session_identity(&current) != session_identity(&session) {
        return Err("Session changed while preparing context; review it again".into());
    }
    let receipt = receipt(&request, &context);
    let id = uuid::Uuid::new_v4().to_string();
    let prepared = Prepared {
        created: Instant::now(),
        request: request_identity(&request),
        session: session_identity(&session),
        vault,
        destination,
        context,
    };
    let mut entries = cache().lock().map_err(|_| "Context preview unavailable")?;
    entries.retain(|_, value| value.created.elapsed() <= Duration::from_secs(300));
    if entries.len() >= 64 {
        return Err("Too many context previews; close old composers and try again shortly".into());
    }
    entries.insert(id.clone(), prepared);
    Ok(PreparedCanvasPrompt { id, receipt })
}

#[cfg(test)]
#[path = "preparation_tests.rs"]
mod preparation_tests;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identity_ignores_placement_and_token_but_tracks_context_inputs() {
        let request: PromptRequest = serde_json::from_value(
            json!({"prompt":"Hello", "models":["local"], "runtime_provider":"ollama"}),
        )
        .unwrap();
        let mut changed = request.clone();
        changed.prepared_context_id = Some("one-use".into());
        changed.position = Some(Default::default());
        assert_eq!(request_identity(&request), request_identity(&changed));
        changed.prompt = "Different".into();
        assert_ne!(request_identity(&request), request_identity(&changed));
    }
    #[test]
    fn session_identity_ignores_reading_position_but_tracks_pins() {
        let session = CanvasSession::default();
        let mut changed = session.clone();
        changed.reader_state = json!({"width":500});
        changed.viewport.zoom = 2.0;
        assert_eq!(session_identity(&session), session_identity(&changed));
        changed.pinned_note_ids.push("evidence".into());
        assert_ne!(session_identity(&session), session_identity(&changed));
    }
}
