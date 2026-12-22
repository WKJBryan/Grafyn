//! Tauri commands for feedback submission

use crate::models::feedback::{
    FeedbackCreate, FeedbackPreview, FeedbackResponse, FeedbackStatus, SystemInfo,
};
use crate::services::redact::Redactor;
use crate::AppState;
use tauri::State;

/// Redactor for the current vault, data and home folders.
async fn current_redactor(state: &State<'_, AppState>) -> Redactor {
    let settings = state.settings_service.read().await;
    let home = dirs::home_dir();
    Redactor::new(
        Some(&settings.vault_path()),
        Some(&settings.data_path()),
        home.as_deref(),
    )
}

/// Show exactly what a report would send (body, labels, redacted logs)
#[tauri::command]
pub async fn preview_feedback(
    feedback: FeedbackCreate,
    state: State<'_, AppState>,
) -> Result<FeedbackPreview, String> {
    let redactor = current_redactor(&state).await;
    let service = state.feedback_service.read().await;
    service
        .preview(feedback, &redactor)
        .map_err(|e| e.to_string())
}

/// Submit feedback (creates GitHub issue or queues if offline)
#[tauri::command]
pub async fn submit_feedback(
    feedback: FeedbackCreate,
    state: State<'_, AppState>,
) -> Result<FeedbackResponse, String> {
    let redactor = current_redactor(&state).await;
    let service = state.feedback_service.read().await;
    service
        .submit(feedback, &redactor)
        .await
        .map_err(|e| e.to_string())
}

/// Get system information for the feedback form
#[tauri::command]
pub async fn get_system_info(
    current_page: Option<String>,
    state: State<'_, AppState>,
) -> Result<SystemInfo, String> {
    let service = state.feedback_service.read().await;
    Ok(service.get_system_info(current_page))
}

/// Get the feedback service status
#[tauri::command]
pub async fn feedback_status(state: State<'_, AppState>) -> Result<FeedbackStatus, String> {
    let service = state.feedback_service.read().await;
    Ok(service.get_status())
}
