use crate::commands::run_retrieval;
use crate::services::retrieval::contradictions::{
    find_contradictions as find_note_contradictions, Contradiction,
};
use crate::services::retrieval::{RecallRequest, RecallResult};
use crate::AppState;
use tauri::State;

/// Temporal + graph-aware retrieval, in the compact shape the search bar uses
#[tauri::command]
pub async fn recall_relevant(
    request: RecallRequest,
    state: State<'_, AppState>,
) -> Result<Vec<RecallResult>, String> {
    let results =
        run_retrieval(state.inner(), &request.query, request.limit, &request.context_note_ids)
            .await?;
    Ok(results.into_iter().map(RecallResult::from).collect())
}

/// Find similar notes whose status or tags disagree with this one
#[tauri::command]
pub async fn find_contradictions(
    note_id: String,
    state: State<'_, AppState>,
) -> Result<Vec<Contradiction>, String> {
    let search = state.search_service.read().await;
    let store = state.knowledge_store.read().await;
    find_note_contradictions(&search, &store, &note_id)
}
