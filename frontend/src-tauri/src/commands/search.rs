use crate::models::note::SearchResult;
use crate::AppState;
use tauri::State;

/// Search notes by query string, with priority scoring applied
#[tauri::command]
pub async fn search_notes(
    query: String,
    limit: Option<usize>,
    state: State<'_, AppState>,
) -> Result<Vec<SearchResult>, String> {
    let search = state.search_service.read().await;
    let limit = limit.unwrap_or(20);
    let mut results = search.search(&query, limit).map_err(|e| e.to_string())?;

    // Apply priority scoring (recency, status, tag boosts)
    state.retrieval_service.read().await.score_results(&mut results);

    Ok(results)
}
