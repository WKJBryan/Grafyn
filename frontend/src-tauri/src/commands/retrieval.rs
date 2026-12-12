use crate::commands::run_retrieval;
use crate::services::retrieval::contradictions::{
    find_contradictions as find_note_contradictions, Contradiction,
};
use crate::services::retrieval::{
    RecallRequest, RecallResult, RetrievalConfig, RetrievalConfigUpdate, RetrievalResult,
};
use crate::AppState;
use tauri::State;

/// Retrieve relevant notes using the temporal + graph-aware retrieval pipeline
#[tauri::command]
pub async fn retrieve_relevant(
    query: String,
    limit: Option<usize>,
    context_note_ids: Option<Vec<String>>,
    state: State<'_, AppState>,
) -> Result<Vec<RetrievalResult>, String> {
    let limit = limit.unwrap_or(10);
    let context_ids = context_note_ids.unwrap_or_default();
    run_retrieval(state.inner(), &query, limit, &context_ids).await
}

/// Same pipeline as `retrieve_relevant`, in the compact shape the search bar uses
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

/// Get current retrieval configuration
#[tauri::command]
pub async fn get_retrieval_config(state: State<'_, AppState>) -> Result<RetrievalConfig, String> {
    let retrieval = state.retrieval_service.read().await;
    Ok(retrieval.get_config().clone())
}

/// Update retrieval configuration
#[tauri::command]
pub async fn update_retrieval_config(
    update: RetrievalConfigUpdate,
    state: State<'_, AppState>,
) -> Result<RetrievalConfig, String> {
    let mut retrieval = state.retrieval_service.write().await;
    retrieval.update_config(update).map_err(|e| e.to_string())
}
