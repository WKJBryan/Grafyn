use super::shared::append_canvas_trace;
use crate::commands::commit_note_write;
use crate::models::canvas::{
    AvailableModel, CanvasSession, CanvasViewport, LLMNodePositionUpdate, SessionCreate,
    SessionMeta, SessionUpdate, TilePosition, TilePositionUpdate,
};
use crate::models::canvas_working_note::WorkingNoteOptions;
use crate::models::twin::TraceEventType;
use crate::services::canvas_working_note::{
    note_revision, save_working_note_content, vault_key, working_note_metadata, write_working_note,
    WorkingNoteWrite,
};
use crate::AppState;
use serde_json::json;
use std::collections::HashMap;
use tauri::State;

/// List all canvas sessions
#[tauri::command]
pub async fn list_sessions(state: State<'_, AppState>) -> Result<Vec<SessionMeta>, String> {
    let mut store = state.canvas_store.write().await;
    store.list_sessions().map_err(|e| e.to_string())
}

/// Get a single session by ID
#[tauri::command]
pub async fn get_session(id: String, state: State<'_, AppState>) -> Result<CanvasSession, String> {
    let mut store = state.canvas_store.write().await;
    store.get_session(&id).map_err(|e| e.to_string())
}

/// Create a new canvas session
#[tauri::command]
pub async fn create_session(
    session: SessionCreate,
    state: State<'_, AppState>,
) -> Result<CanvasSession, String> {
    let mut store = state.canvas_store.write().await;
    let created = store.create_session(session).map_err(|e| e.to_string())?;
    drop(store);

    append_canvas_trace(
        state.twin_store.clone(),
        &created.id,
        TraceEventType::SessionCreated,
        json!({
            "title": created.title.clone(),
            "description": created.description.clone(),
            "tags": created.tags.clone(),
            "status": created.status.clone(),
        }),
    )
    .await;

    Ok(created)
}

/// Update a canvas session
#[tauri::command]
pub async fn update_session(
    id: String,
    update: SessionUpdate,
    state: State<'_, AppState>,
) -> Result<CanvasSession, String> {
    let mut store = state.canvas_store.write().await;
    let updated = store
        .update_session(&id, update)
        .map_err(|e| e.to_string())?;
    drop(store);

    append_canvas_trace(
        state.twin_store.clone(),
        &updated.id,
        TraceEventType::SessionUpdated,
        json!({
            "title": updated.title.clone(),
            "description": updated.description.clone(),
            "tags": updated.tags.clone(),
            "status": updated.status.clone(),
            "viewport": updated.viewport.clone(),
            "pinned_note_ids": updated.pinned_note_ids.clone(),
        }),
    )
    .await;

    Ok(updated)
}

/// Delete a canvas session
#[tauri::command]
pub async fn delete_session(id: String, state: State<'_, AppState>) -> Result<(), String> {
    let mut store = state.canvas_store.write().await;
    store.delete_session(&id).map_err(|e| e.to_string())?;
    drop(store);

    append_canvas_trace(
        state.twin_store.clone(),
        &id,
        TraceEventType::SessionDeleted,
        json!({
            "session_id": id,
        }),
    )
    .await;

    Ok(())
}

/// Get list of available LLM models
#[tauri::command]
pub async fn get_available_models(
    state: State<'_, AppState>,
) -> Result<Vec<AvailableModel>, String> {
    let openrouter = state.openrouter.read().await;
    openrouter
        .get_available_models()
        .await
        .map_err(|e| e.to_string())
}

/// Update a tile's position
#[tauri::command]
pub async fn update_tile_position(
    session_id: String,
    tile_id: String,
    position: TilePositionUpdate,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let mut store = state.canvas_store.write().await;
    store
        .update_tile_position(&session_id, &tile_id, position)
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Delete a prompt tile and its children
#[tauri::command]
pub async fn delete_tile(
    session_id: String,
    tile_id: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let mut store = state.canvas_store.write().await;
    store
        .delete_tile(&session_id, &tile_id)
        .map_err(|e| e.to_string())?;
    drop(store);

    append_canvas_trace(
        state.twin_store.clone(),
        &session_id,
        TraceEventType::TileDeleted,
        json!({
            "tile_id": tile_id,
        }),
    )
    .await;

    Ok(())
}

/// Delete a single model response from a tile
#[tauri::command]
pub async fn delete_response(
    session_id: String,
    tile_id: String,
    model_id: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let mut store = state.canvas_store.write().await;
    store
        .delete_response(&session_id, &tile_id, &model_id)
        .map_err(|e| e.to_string())?;
    drop(store);

    append_canvas_trace(
        state.twin_store.clone(),
        &session_id,
        TraceEventType::ResponseDeleted,
        json!({
            "tile_id": tile_id,
            "model_id": model_id,
        }),
    )
    .await;

    Ok(())
}

/// Update viewport zoom/pan state
#[tauri::command]
pub async fn update_viewport(
    session_id: String,
    viewport: CanvasViewport,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let mut store = state.canvas_store.write().await;
    store
        .update_viewport(&session_id, viewport)
        .map_err(|e| e.to_string())
}

/// Update an LLM response node's position
#[tauri::command]
pub async fn update_llm_node_position(
    session_id: String,
    tile_id: String,
    model_id: String,
    position: LLMNodePositionUpdate,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let mut store = state.canvas_store.write().await;
    store
        .update_llm_node_position(&session_id, &tile_id, &model_id, position)
        .map_err(|e| e.to_string())
}

/// Auto-arrange all nodes (batch position update)
#[tauri::command]
pub async fn auto_arrange(
    session_id: String,
    positions: HashMap<String, TilePosition>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let mut store = state.canvas_store.write().await;
    store
        .batch_update_positions(&session_id, positions)
        .map_err(|e| e.to_string())
}

/// Read the active vault's working note and the revision required for a safe update.
#[tauri::command]
pub async fn get_working_note(
    session_id: String,
    state: State<'_, AppState>,
) -> Result<serde_json::Value, String> {
    let mut store = state.canvas_store.write().await;
    let session = store.get_session(&session_id).map_err(|e| e.to_string())?;
    let ks = state.knowledge_store.read().await;
    working_note_metadata(&ks, &session)
}

/// Create/update the vault-scoped working note, or explicitly save an independent copy.
#[tauri::command]
pub async fn export_to_note(
    session_id: String,
    options: Option<WorkingNoteOptions>,
    state: State<'_, AppState>,
) -> Result<serde_json::Value, String> {
    // A settings change cannot begin while note + session + indexes are committed.
    // If one is already propagating, reject the temporarily mismatched stores.
    let settings = state.settings_service.read().await;
    let configured_vault = vault_key(&settings.get().effective_vault_path())?;
    let mut store = state.canvas_store.write().await;
    let mut session = store.get_session(&session_id).map_err(|e| e.to_string())?;
    let mut ks = state.knowledge_store.write().await;
    if vault_key(ks.vault_path())? != configured_vault {
        return Err(
            "working_note_vault_changed: Wait for the vault change to finish and retry.".into(),
        );
    }
    let result = write_working_note(&mut ks, &mut session, &options.unwrap_or_default())?;
    // Provenance on the atomically written note permits recovery if this save fails.
    let session_save = store.save_session(&session).map_err(|e| e.to_string());
    drop(ks);
    drop(store);
    finish_working_note_write(state.inner(), &session_id, result, session_save).await
}

/// Save the editor's draft with optimistic concurrency protection.
#[tauri::command]
pub async fn save_working_note(
    session_id: String,
    content: String,
    expected_revision: String,
    expected_vault: String,
    state: State<'_, AppState>,
) -> Result<serde_json::Value, String> {
    let settings = state.settings_service.read().await;
    let configured_vault = vault_key(&settings.get().effective_vault_path())?;
    let mut store = state.canvas_store.write().await;
    let mut session = store
        .get_session(&session_id)
        .map_err(|error| error.to_string())?;
    let mut ks = state.knowledge_store.write().await;
    if vault_key(ks.vault_path())? != configured_vault {
        return Err(
            "working_note_vault_changed: Wait for the vault change to finish and retry.".into(),
        );
    }
    let result = save_working_note_content(
        &mut ks,
        &mut session,
        content,
        &expected_revision,
        &expected_vault,
    )?;
    let session_save = store
        .save_session(&session)
        .map_err(|error| error.to_string());
    drop(ks);
    drop(store);
    finish_working_note_write(state.inner(), &session_id, result, session_save).await
}

async fn finish_working_note_write(
    state: &AppState,
    session_id: &str,
    result: WorkingNoteWrite,
    session_save: Result<(), String>,
) -> Result<serde_json::Value, String> {
    let index_commit = commit_note_write(state, &result.note.id, "note_exported").await;
    session_save?;
    index_commit?;
    // Hub synchronization may update note metadata, so return its final revision.
    let note = state
        .knowledge_store
        .read()
        .await
        .get_note(&result.note.id)
        .map_err(|e| e.to_string())?;
    append_canvas_trace(
        state.twin_store.clone(),
        session_id,
        TraceEventType::NoteExported,
        json!({
            "note_id": note.id.clone(),
            "title": note.title.clone(),
            "updated": result.updated,
        }),
    )
    .await;

    Ok(serde_json::json!({
        "note_id": note.id,
        "title": note.title,
        "updated": result.updated,
        "vault_key": result.vault_key,
        "revision": note_revision(&note),
    }))
}
