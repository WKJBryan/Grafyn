use super::shared::append_canvas_trace;
use crate::commands::commit_note_write;
use crate::models::canvas::{
    AvailableModel, CanvasSession, CanvasViewport, LLMNodePositionUpdate, ResponseStatus,
    SessionCreate, SessionMeta, SessionUpdate, TilePosition, TilePositionUpdate,
};
use crate::models::note::{NoteCreate, NoteStatus, NoteUpdate};
use crate::models::twin::TraceEventType;
use crate::services::knowledge_store::KnowledgeStore;
use crate::services::{canvas_block, note_versions};
use crate::AppState;
use chrono::{DateTime, Local, Utc};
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
    remove_session(state.inner(), id).await
}

pub(crate) async fn remove_session(state: &AppState, id: String) -> Result<(), String> {
    let mut store = state.canvas_store.write().await;
    store.delete_session(&id).map_err(|e| e.to_string())?;
    drop(store);
    if let Err(error) = state.twin_store.write().await.drop_unreviewed_cases(&id) {
        log::error!("Failed to remove the unreviewed cases of chat {id}: {error}");
    }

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
    let openrouter = state.openrouter.read().await.clone();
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

/// Names the canvas on its note, so the next save finds that note again.
const CANVAS_SESSION_ID: &str = "canvas_session_id";

/// Save the canvas as a note, or update the note it was saved to before (returns note info)
#[tauri::command]
pub async fn export_to_note(
    session_id: String,
    state: State<'_, AppState>,
) -> Result<serde_json::Value, String> {
    save_as_note(state.inner(), &session_id)
        .await
        .map_err(|e| format!("{e:#}"))
}

async fn save_as_note(state: &AppState, session_id: &str) -> anyhow::Result<serde_json::Value> {
    let session = state.canvas_store.write().await.get_session(session_id)?;
    let block = canvas_block::wrap(&session_markdown(&session));

    // Held from the lookup to the write, so no edit can land in between.
    let mut ks = state.knowledge_store.write().await;
    // The note may have been moved, edited or deleted outside the app.
    ks.refresh_cache();
    let existing = ks.oldest_with_property(CANVAS_SESSION_ID, session_id);
    let updated = existing.is_some();
    let (note, changed) = match existing {
        Some(note) => {
            let changed = update_canvas_note(&mut ks, &note.id, &block)?;
            (note, changed)
        }
        None => {
            let note = ks.create_note(NoteCreate {
                title: session.title.clone(),
                content: format!("{block}\n"),
                relative_path: None,
                aliases: Vec::new(),
                status: NoteStatus::Evidence,
                tags: session.tags.clone(),
                schema_version: crate::models::note::CURRENT_NOTE_SCHEMA_VERSION,
                migration_source: None,
                properties: HashMap::from([(CANVAS_SESSION_ID.to_string(), session_id.into())]),
            })?;
            (note, true)
        }
    };
    drop(ks);

    let info = json!({
        "note_id": note.id,
        "title": note.title,
        "updated": updated,
    });
    if changed {
        commit_note_write(state, &note.id, "note_exported").await;
        append_canvas_trace(
            state.twin_store.clone(),
            session_id,
            TraceEventType::NoteExported,
            info.clone(),
        )
        .await;
    }
    Ok(info)
}

/// Replaces only the canvas part of the note and keeps the note as it was as an earlier
/// version. Returns false, with nothing written, when the canvas part is already the same.
fn update_canvas_note(ks: &mut KnowledgeStore, id: &str, block: &str) -> anyhow::Result<bool> {
    let note = ks.get_note(id)?;
    let file_text = ks.file_text(id)?;
    let versions_dir = ks.versions_dir(&note);
    let mut content = note.content;
    // Reading a note drops the last line break of its file.
    if file_text.ends_with('\n') {
        content.push('\n');
    }
    let new_content = canvas_block::replace(&content, block);
    if new_content == content {
        return Ok(false);
    }

    let version = note_versions::save(&versions_dir, note.updated_at, &file_text)?;
    let update = NoteUpdate {
        content: Some(new_content),
        ..NoteUpdate::default()
    };
    if let Err(error) = ks.update_note(id, update) {
        // Only when the note still has the old text; else the version is its last copy.
        if ks.file_text(id).is_ok_and(|text| text == file_text) {
            let _ = std::fs::remove_file(version);
        }
        return Err(error);
    }
    Ok(true)
}

fn local_time(time: DateTime<Utc>) -> impl std::fmt::Display {
    time.with_timezone(&Local).format("%Y-%m-%d %H:%M")
}

/// The session as note content: prompts with their answers and debates, oldest first.
fn session_markdown(session: &CanvasSession) -> String {
    let mut parts: Vec<(DateTime<Utc>, String)> = Vec::new();

    for tile in &session.prompt_tiles {
        let mut part = format!(
            "## Prompt · {}\n\n{}\n\n",
            local_time(tile.created_at),
            tile.prompt
        );

        let mut responses: Vec<_> = tile.responses.iter().collect();
        responses.sort_by_key(|(model_id, _)| {
            let place = tile.models.iter().position(|model| model == *model_id);
            place.unwrap_or(usize::MAX)
        });
        for (model_id, response) in responses {
            if response.status == ResponseStatus::Completed {
                part.push_str(&format!(
                    "### {} ({})\n\n*{}*\n\n{}\n\n",
                    response.model_name,
                    model_id,
                    local_time(response.created_at),
                    response.content
                ));
            }
        }
        parts.push((tile.created_at, part));
    }

    for debate in &session.debates {
        let mut part = format!("## Debate · {}\n\n", local_time(debate.created_at));
        for round in &debate.rounds {
            part.push_str(&format!(
                "### Round {} - {}\n\n",
                round.round_number, round.topic
            ));
            for resp in &round.responses {
                part.push_str(&format!(
                    "**{} ({}):**\n\n{}\n\n",
                    resp.model_name, resp.model_id, resp.content
                ));
            }
        }
        parts.push((debate.created_at, part));
    }
    parts.sort_by_key(|(created_at, _)| *created_at);

    let mut content = format!("# {}\n\n", session.title);
    if let Some(desc) = &session.description {
        content.push_str(&format!("{}\n\n", desc));
    }
    content.extend(parts.into_iter().map(|(_, part)| part));
    content
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::canvas::test_support::{build_response, build_session, build_tile};
    use crate::commands::commit_note_write_tests::build_test_state;
    use crate::models::canvas::PromptTile;
    use chrono::TimeZone;

    #[test]
    fn export_lists_answers_in_the_tile_model_order() {
        let models = ["m5", "m1", "m4", "m2", "m6", "m3"].map(str::to_string);
        let tile = PromptTile {
            models: models.to_vec(),
            responses: models
                .iter()
                .map(|model| (model.clone(), build_response(model, "Answer")))
                .collect(),
            ..PromptTile::default()
        };
        let session = CanvasSession {
            prompt_tiles: vec![tile],
            ..CanvasSession::default()
        };

        let exported = session_markdown(&session);

        let headings: Vec<&str> = exported
            .lines()
            .filter(|line| line.starts_with("### "))
            .collect();
        assert_eq!(headings, models.map(|model| format!("### {model} ({model})")));
    }

    #[test]
    fn export_dates_prompts_answers_and_debates_and_lists_them_oldest_first() {
        let at = |hour, minute| {
            Local
                .with_ymd_and_hms(2026, 12, 22, hour, minute, 0)
                .unwrap()
                .to_utc()
        };
        let mut late = build_tile("late", "Late prompt", "m1", "Late answer", None, None);
        late.created_at = at(16, 0);
        late.responses.get_mut("m1").unwrap().created_at = at(16, 1);
        let mut early = build_tile("early", "Early prompt", "m1", "Early answer", None, None);
        early.created_at = at(14, 5);
        early.responses.get_mut("m1").unwrap().created_at = at(14, 6);
        let mut session = build_session(vec![late, early]);
        let mut unfinished = build_response("m2", "Half an ans");
        unfinished.status = ResponseStatus::Streaming;
        session.prompt_tiles[1]
            .responses
            .insert("m2".to_string(), unfinished);
        session.debates.push(
            serde_json::from_value(json!({
                "id": "d1",
                "created_at": at(15, 0),
                "rounds": [{
                    "round_number": 1,
                    "topic": "Cost",
                    "created_at": at(15, 0),
                    "responses": [{ "model_id": "m1", "model_name": "M1", "content": "Speech" }],
                }],
            }))
            .unwrap(),
        );

        assert_eq!(
            session_markdown(&session),
            "# Canvas\n\n\
             ## Prompt · 2026-12-22 14:05\n\nEarly prompt\n\n\
             ### m1 (m1)\n\n*2026-12-22 14:06*\n\nEarly answer\n\n\
             ## Debate · 2026-12-22 15:00\n\n### Round 1 - Cost\n\n**M1 (m1):**\n\nSpeech\n\n\
             ## Prompt · 2026-12-22 16:00\n\nLate prompt\n\n\
             ### m1 (m1)\n\n*2026-12-22 16:01*\n\nLate answer\n\n"
        );
    }

    /// Give the canvas one prompt with this answer.
    async fn set_answer(state: &AppState, answer: &str) {
        let tile = build_tile("tile", "Which harbor?", "m1", answer, None, None);
        let mut session = build_session(vec![tile]);
        session.tags = vec!["trip".to_string()];
        let mut store = state.canvas_store.write().await;
        if let Ok(earlier) = store.get_session(&session.id) {
            let (new, old) = (&mut session.prompt_tiles[0], &earlier.prompt_tiles[0]);
            new.created_at = old.created_at;
            new.responses.get_mut("m1").unwrap().created_at = old.responses["m1"].created_at;
        }
        store.save_session(&session).unwrap();
    }

    fn files_in(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        walkdir::WalkDir::new(dir)
            .into_iter()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_type().is_file())
            .map(|entry| entry.into_path())
            .collect()
    }

    /// Without the topic hub pages.
    fn canvas_notes_in(vault: &std::path::Path) -> Vec<std::path::PathBuf> {
        let mut files = files_in(vault);
        files.retain(|file| {
            std::fs::read_to_string(file)
                .unwrap()
                .contains(CANVAS_SESSION_ID)
        });
        files
    }

    #[tokio::test]
    async fn saving_again_updates_the_same_note_and_keeps_the_users_edits_and_the_old_text() {
        let (state, vault, data) = build_test_state();
        let versions = data.path().join("note_versions");
        set_answer(&state, "Old answer").await;
        let first = save_as_note(&state, "session-1").await.unwrap();
        assert_eq!(first["updated"], false);
        let id = first["note_id"].as_str().unwrap().to_string();

        {
            let mut ks = state.knowledge_store.write().await;
            let note = ks.get_note(&id).unwrap();
            assert_eq!(note.tags, ["trip"]);
            let update = NoteUpdate {
                title: Some("Harbor plan".to_string()),
                status: Some(NoteStatus::Canonical),
                tags: Some(vec!["trip".to_string(), "mine".to_string()]),
                relative_path: Some("plans/harbor.md".to_string()),
                content: Some(format!("Before  \n\n{}\nAfter\n\n\n", note.content)),
                ..NoteUpdate::default()
            };
            ks.update_note(&id, update).unwrap();
        }
        let path = vault.path().join("plans/harbor.md");
        let before = std::fs::read_to_string(&path).unwrap();

        let same = save_as_note(&state, "session-1").await.unwrap();
        assert_eq!(same["updated"], true);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        assert!(!versions.exists());

        set_answer(&state, "New answer").await;
        let second = save_as_note(&state, "session-1").await.unwrap();
        assert_eq!(
            second,
            json!({ "note_id": id, "title": "Harbor plan", "updated": true })
        );
        let after = std::fs::read_to_string(&path).unwrap();
        let body = |text: &str| text[text.find("Before").unwrap()..].to_string();
        assert_eq!(
            body(&after),
            body(&before).replace("Old answer", "New answer")
        );

        let ks = state.knowledge_store.read().await;
        let note = ks.get_note(&id).unwrap();
        assert_eq!(note.status, NoteStatus::Canonical);
        assert_eq!(note.tags, ["trip", "mine"]);
        assert_eq!(canvas_notes_in(vault.path()), [path]);
        let search = state.search_service.read().await;
        let marker_hits = search.search("grafyn", 5).unwrap();
        assert!(marker_hits.is_empty(), "the markers are not searchable");
        let chunk_index = state.chunk_index.read().await;
        let chunks = chunk_index.search_chunks("harbor", 5).unwrap();
        assert!(!chunks.is_empty());
        assert!(chunks.iter().all(|chunk| !chunk.text.contains("<!--")));
        let kept = files_in(&versions);
        assert_eq!(kept.len(), 1);
        assert_eq!(std::fs::read_to_string(&kept[0]).unwrap(), before);
        let listed = ks.list_versions(&id).unwrap();
        let text = ks.read_version(&id, &listed[0].version).unwrap();
        assert!(text.starts_with("Before") && text.contains("Old answer"));
    }

    #[tokio::test]
    async fn an_edit_outside_the_app_with_windows_line_breaks_survives_and_saves_once() {
        let (state, vault, data) = build_test_state();
        set_answer(&state, "One\r\ntwo").await;
        save_as_note(&state, "session-1").await.unwrap();
        let path = canvas_notes_in(vault.path()).remove(0);
        let text = std::fs::read_to_string(&path).unwrap();
        let edited = format!("{text}\nMine\n").replace('\n', "\r\n");
        std::fs::write(&path, &edited).unwrap();

        save_as_note(&state, "session-1").await.unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), edited);

        set_answer(&state, "Three").await;
        save_as_note(&state, "session-1").await.unwrap();
        let after = std::fs::read_to_string(&path).unwrap();
        assert!(after.contains("\r\nThree\r\n"));
        assert!(after.ends_with("\r\n\r\nMine\r\n"));
        assert_eq!(files_in(&data.path().join("note_versions")).len(), 1);
    }

    #[tokio::test]
    async fn a_version_that_cannot_be_kept_stops_the_save() {
        let (state, vault, data) = build_test_state();
        set_answer(&state, "Old answer").await;
        save_as_note(&state, "session-1").await.unwrap();
        let path = canvas_notes_in(vault.path()).remove(0);
        let before = std::fs::read_to_string(&path).unwrap();
        std::fs::write(data.path().join("note_versions"), "in the way").unwrap();

        set_answer(&state, "New answer").await;
        assert!(save_as_note(&state, "session-1").await.is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    }

    #[tokio::test]
    async fn a_save_that_cannot_write_the_note_keeps_no_version() {
        let (state, vault, data) = build_test_state();
        set_answer(&state, "Old answer").await;
        save_as_note(&state, "session-1").await.unwrap();
        let path = canvas_notes_in(vault.path()).remove(0);
        // Windows does not replace a read-only file; elsewhere the folder decides.
        let locked = if cfg!(windows) { &path } else { vault.path() };
        let writable = std::fs::metadata(locked).unwrap().permissions();
        let mut read_only = writable.clone();
        read_only.set_readonly(true);

        set_answer(&state, "New answer").await;
        std::fs::set_permissions(locked, read_only).unwrap();
        let failed = save_as_note(&state, "session-1").await;
        std::fs::set_permissions(locked, writable).unwrap();

        assert!(failed.is_err());
        let versions = data.path().join("note_versions");
        assert!(files_in(&versions).is_empty());
        save_as_note(&state, "session-1").await.unwrap();
        assert_eq!(files_in(&versions).len(), 1);
    }

    #[tokio::test]
    async fn after_the_vault_moved_the_versions_are_listed_and_deleted_with_the_note() {
        let (state, vault, data) = build_test_state();
        for answer in ["Old answer", "New answer"] {
            set_answer(&state, answer).await;
            save_as_note(&state, "session-1").await.unwrap();
        }
        let path = canvas_notes_in(vault.path()).remove(0);
        let moved = tempfile::tempdir().unwrap();
        std::fs::copy(&path, moved.path().join(path.file_name().unwrap())).unwrap();

        let mut ks = KnowledgeStore::new(moved.path().into(), data.path().into());
        let note = ks
            .oldest_with_property(CANVAS_SESSION_ID, "session-1")
            .unwrap();
        assert_eq!(ks.list_versions(&note.id).unwrap().len(), 1);
        ks.delete_note(&note.id).unwrap();
        assert!(files_in(&data.path().join("note_versions")).is_empty());
    }

    #[tokio::test]
    async fn deleting_the_note_deletes_its_versions_and_the_next_save_starts_again() {
        let (state, vault, data) = build_test_state();
        let versions = data.path().join("note_versions");
        let mut id = String::new();
        for answer in ["One", "Two"] {
            set_answer(&state, answer).await;
            let saved = save_as_note(&state, "session-1").await.unwrap();
            id = saved["note_id"].as_str().unwrap().to_string();
        }
        assert_eq!(files_in(&versions).len(), 1);

        let mut ks = state.knowledge_store.write().await;
        ks.delete_note(&id).unwrap();
        drop(ks);
        assert!(files_in(&versions).is_empty());

        let saved = save_as_note(&state, "session-1").await.unwrap();
        assert_eq!(saved["updated"], false);

        // Deleted outside the app: its versions stay, but no new note may show them.
        set_answer(&state, "Three").await;
        save_as_note(&state, "session-1").await.unwrap();
        std::fs::remove_file(canvas_notes_in(vault.path()).remove(0)).unwrap();
        let saved = save_as_note(&state, "session-1").await.unwrap();
        let ks = state.knowledge_store.read().await;
        let new_id = saved["note_id"].as_str().unwrap();
        assert!(ks.list_versions(new_id).unwrap().is_empty());
        assert!(ks.list_versions("../canvas").is_err());
        assert!(ks.read_version("..", "x").is_err());
    }
}
