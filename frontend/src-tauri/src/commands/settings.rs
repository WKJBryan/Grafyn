//! Tauri commands for user settings management

use crate::commands::rebuild_all_indexes;
use crate::models::canvas::AvailableModel;
use crate::models::settings::{SettingsStatus, SettingsUpdate, UserSettings};
use crate::AppState;
use tauri::State;

/// Get current settings
#[tauri::command]
pub async fn get_settings(state: State<'_, AppState>) -> Result<UserSettings, String> {
    let settings = state.settings_service.read().await;
    Ok(redact_sensitive_settings(settings.get()))
}

/// Get settings status (for checking if setup is needed)
#[tauri::command]
pub async fn get_settings_status(state: State<'_, AppState>) -> Result<SettingsStatus, String> {
    let settings = state.settings_service.read().await;
    Ok(settings.status())
}

/// Update settings
#[tauri::command]
pub async fn update_settings(
    state: State<'_, AppState>,
    update: SettingsUpdate,
) -> Result<UserSettings, String> {
    // Capture values before moving update
    let new_api_key = update.openrouter_api_key.clone();

    // Update settings
    let mut settings = state.settings_service.write().await;
    let vault_path_changed = vault_path_update_changed(settings.get(), update.vault_path.as_deref());
    let previous_ollama_url = settings.get().ollama_base_url.clone();
    let result = settings.update(update).map_err(|e| e.to_string())?;

    // Get the new paths while we still hold the lock
    let new_paths = vault_path_changed.then(|| {
        (
            settings.get().effective_vault_path(),
            settings.get().effective_twin_data_path(),
        )
    });
    drop(settings); // Release settings lock before acquiring others

    // Sync OpenRouter service if API key was updated
    if let Some(api_key) = new_api_key {
        let mut openrouter = state.openrouter.write().await;
        openrouter.set_api_key(api_key);
        log::info!("OpenRouter API key updated from settings");
    }

    if result.ollama_base_url != previous_ollama_url {
        let settings = state.settings_service.read().await;
        let mut ollama = state.ollama.write().await;
        ollama.set_base_url(settings.get().ollama_base_url.clone());
    }

    // Sync KnowledgeStore, SearchService, and GraphIndex if vault path changed
    if let Some((new_vault_path, new_twin_path)) = new_paths {
        switch_vault(state.inner(), new_vault_path, new_twin_path).await?;
        log::info!("Services rebuilt for new vault path");
    }

    Ok(redact_sensitive_settings(&result))
}

async fn switch_vault(
    state: &AppState,
    vault_path: std::path::PathBuf,
    twin_path: std::path::PathBuf,
) -> Result<(), String> {
    {
        // Held across both, so a note saved in the new vault is not traced in the old one's twin data.
        let mut ks = state.knowledge_store.write().await;
        ks.set_vault_path(vault_path);
        *state.twin_store.write().await = crate::services::twin::TwinStore::new(twin_path);
    }
    rebuild_all_indexes(state).await
}

/// Open folder picker dialog for vault selection
#[tauri::command]
pub async fn pick_vault_folder(app: tauri::AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;

    let folder = app
        .dialog()
        .file()
        .set_title("Select Vault Folder")
        .set_directory(dirs::document_dir().unwrap_or_else(|| std::path::PathBuf::from(".")))
        .blocking_pick_folder();
    Ok(folder.map(|path| path.to_string()))
}

/// Check if OpenRouter API key is valid by making a test request
#[tauri::command]
pub async fn validate_openrouter_key(api_key: String) -> Result<bool, String> {
    if api_key.is_empty() {
        return Ok(false);
    }

    let client = reqwest::Client::new();
    let response = client
        .get("https://openrouter.ai/api/v1/models")
        .header("Authorization", format!("Bearer {}", api_key))
        .send()
        .await
        .map_err(|e| e.to_string())?;

    Ok(response.status().is_success())
}

/// Get OpenRouter API key status (configured or not, without exposing the key)
#[tauri::command]
pub async fn get_openrouter_status(state: State<'_, AppState>) -> Result<OpenRouterStatus, String> {
    let settings = state.settings_service.read().await;
    let has_key = settings.get().has_openrouter_key();

    // Check if the service is actually working
    let openrouter = &state.openrouter;
    let is_configured = openrouter.read().await.is_configured();

    Ok(OpenRouterStatus {
        has_key,
        is_configured,
    })
}

#[tauri::command]
pub async fn list_ollama_models(state: State<'_, AppState>) -> Result<Vec<AvailableModel>, String> {
    let ollama = state.ollama.read().await.clone();
    ollama
        .list_models()
        .await
        .map_err(|error| error.to_string())
}

#[derive(serde::Serialize)]
pub struct OpenRouterStatus {
    pub has_key: bool,
    pub is_configured: bool,
}

fn redact_sensitive_settings(settings: &UserSettings) -> UserSettings {
    let mut redacted = settings.clone();
    redacted.openrouter_api_key = None;
    redacted
}

fn vault_path_update_changed(settings: &UserSettings, candidate: Option<&str>) -> bool {
    let Some(candidate) = candidate else {
        return false;
    };

    comparable_path(settings.effective_vault_path())
        != comparable_path(std::path::PathBuf::from(candidate))
}

fn comparable_path(path: std::path::PathBuf) -> String {
    path.to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_vault_path_update_is_not_changed() {
        let settings = UserSettings {
            vault_path: Some("C:\\Vault".to_string()),
            ..Default::default()
        };

        assert!(!vault_path_update_changed(&settings, Some("C:/Vault")));
    }

    #[test]
    fn different_vault_path_update_is_changed() {
        let settings = UserSettings {
            vault_path: Some("C:\\Vault".to_string()),
            ..Default::default()
        };

        assert!(vault_path_update_changed(&settings, Some("C:/OtherVault")));
    }

    #[tokio::test]
    async fn twin_data_follows_the_vault_before_the_indexes_are_rebuilt() {
        let (state, _vault_dir, data_dir) =
            crate::commands::commit_note_write_tests::build_test_state();
        let new_vault = tempfile::tempdir().expect("new vault");
        std::fs::write(new_vault.path().join("Moved.md"), "# Moved\n\nText.").expect("seed note");
        let new_twin = data_dir.path().join("twin-new");

        // The held search lock stops the switch inside the index rebuild.
        let search = state.search_service.write().await;
        let switch = switch_vault(&state, new_vault.path().to_path_buf(), new_twin.clone());
        tokio::time::timeout(std::time::Duration::from_millis(300), switch)
            .await
            .expect_err("the rebuild should still be waiting");

        assert_eq!(
            state.knowledge_store.read().await.cached_full_notes().len(),
            1
        );
        state
            .twin_store
            .write()
            .await
            .append_trace_event(
                "session-1",
                crate::models::twin::TraceEventType::PromptSubmitted,
                serde_json::json!({}),
            )
            .expect("trace event should append");
        drop(search);

        let traces =
            |twin: &std::path::Path| std::fs::read_dir(twin.join("traces")).unwrap().count();
        assert_eq!(traces(&data_dir.path().join("twin")), 0);
        assert_eq!(traces(&new_twin), 1);
    }
}
