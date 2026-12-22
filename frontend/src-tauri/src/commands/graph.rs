use crate::models::note::NoteMeta;
use crate::services::graph_index::{FullGraph, GraphStats};
use crate::AppState;
use tauri::State;

/// Get all notes that link to the given note (backlinks)
#[tauri::command]
pub async fn get_backlinks(
    note_id: String,
    state: State<'_, AppState>,
) -> Result<Vec<NoteMeta>, String> {
    let graph = state.graph_index.read().await;
    Ok(graph.get_backlinks(&note_id))
}

/// Get the full graph structure (nodes + links) for visualization
#[tauri::command]
pub async fn get_full_graph(state: State<'_, AppState>) -> Result<FullGraph, String> {
    let graph = state.graph_index.read().await;
    Ok(graph.get_full_graph())
}

/// Bring the graph, search and chunk indexes up to date with the vault files,
/// including edits made outside the app
#[tauri::command]
pub async fn rebuild_graph(state: State<'_, AppState>) -> Result<GraphStats, String> {
    crate::commands::sync_topic_hubs(state.inner()).await;
    Ok(state.graph_index.read().await.stats())
}
