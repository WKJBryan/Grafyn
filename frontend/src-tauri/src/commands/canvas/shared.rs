use crate::models::canvas::{CanvasSession, ContextMode, PromptType};
use crate::models::settings::UserSettings;
use crate::models::twin::TraceEventType;
use crate::services::twin::TwinStore;
use std::sync::Arc;
use tokio::sync::RwLock;

/// Auxiliary work belongs to the vault active when its Canvas operation began.
#[derive(Clone)]
pub(super) struct CanvasTwinTarget {
    store: Arc<RwLock<TwinStore>>,
    root_path: std::path::PathBuf,
}

impl CanvasTwinTarget {
    pub(super) async fn capture(store: &Arc<RwLock<TwinStore>>) -> Self {
        let root_path = store.read().await.root_path().to_path_buf();
        Self { store: store.clone(), root_path }
    }

    pub(super) async fn write_if_current(&self) -> Option<tokio::sync::RwLockWriteGuard<'_, TwinStore>> {
        let store = self.store.write().await;
        if store.root_path() != self.root_path {
            log::info!("Skipping Canvas Twin auxiliary write after vault change");
            return None;
        }
        Some(store)
    }
}

pub(super) async fn append_scoped_canvas_trace(
    target: CanvasTwinTarget,
    session_id: &str,
    event_type: TraceEventType,
    payload: serde_json::Value,
) {
    let Some(mut store) = target.write_if_current().await else { return; };
    if let Err(error) = store.append_trace_event(session_id, event_type, payload) {
        log::error!("Failed to append twin trace for session '{}': {}", session_id, error);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ModelRoute {
    pub(super) provider: ModelProviderRoute,
    pub(super) model_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ModelProviderRoute {
    OpenRouter,
    Ollama,
}

impl ModelProviderRoute {
    pub(super) fn as_str(&self) -> &'static str {
        match self {
            Self::OpenRouter => "openrouter",
            Self::Ollama => "ollama",
        }
    }
}

/// Freeze the endpoint used by this operation after checking its reviewed receipt.
pub(super) fn snapshot_ollama_service(
    service: &crate::services::ollama::OllamaService,
    provider: &ModelProviderRoute,
    reviewed_destination: Option<&str>,
) -> Result<crate::services::ollama::OllamaService, String> {
    if *provider == ModelProviderRoute::Ollama && reviewed_destination != Some(service.base_url()) {
        return Err(
            "Ollama destination changed after context preparation; review context again".into(),
        );
    }
    Ok(service.clone())
}

/// Explicit runtime wins independently of context; missing runtime retains legacy routing.
pub(super) fn resolve_runtime_route(
    prompt_type: &PromptType,
    context_mode: &ContextMode,
    runtime_provider: Option<&str>,
    legacy_provider: Option<&str>,
    settings: &UserSettings,
) -> Result<ModelRoute, String> {
    if let Some(provider) = runtime_provider {
        return match provider.trim().to_ascii_lowercase().as_str() {
            "ollama" => Ok(ModelRoute {
                provider: ModelProviderRoute::Ollama,
                model_ids: if settings.ollama_model.trim().is_empty() {
                    Vec::new()
                } else {
                    vec![settings.ollama_model.trim().to_string()]
                },
            }),
            "openrouter" => Ok(ModelRoute {
                provider: ModelProviderRoute::OpenRouter,
                model_ids: Vec::new(),
            }),
            _ => Err(format!("Unknown Canvas runtime provider: {provider}")),
        };
    }
    resolve_model_route(prompt_type, context_mode, legacy_provider, settings)
}

pub(super) fn resolve_debate_route(
    session: &CanvasSession,
    source_ids: &[String],
    runtime_provider: Option<&str>,
    settings: &UserSettings,
) -> Result<ModelRoute, String> {
    if runtime_provider.is_some() {
        return resolve_runtime_route(
            &PromptType::Standard,
            &ContextMode::None,
            runtime_provider,
            None,
            settings,
        );
    }
    let mut inherited: Option<ModelRoute> = None;
    for tile in session
        .prompt_tiles
        .iter()
        .filter(|tile| source_ids.contains(&tile.id))
    {
        let route = resolve_runtime_route(
            &tile.prompt_type,
            &tile.context_mode,
            tile.runtime_provider.as_deref(),
            tile.twin_llm_provider.as_deref(),
            settings,
        )?;
        if inherited
            .as_ref()
            .is_some_and(|previous| previous.provider != route.provider)
        {
            return Err("Debate sources use different runtimes. Choose an explicit runtime before sending their content.".into());
        }
        inherited = Some(route);
    }
    inherited.map(Ok).unwrap_or_else(|| {
        resolve_runtime_route(
            &PromptType::Standard,
            &ContextMode::KnowledgeSearch,
            None,
            None,
            settings,
        )
    })
}

pub(super) async fn validate_runtime_models(
    state: &crate::AppState,
    route: &ModelRoute,
    models: &[String],
) -> Result<(), String> {
    if models.is_empty() {
        return Err("Select at least one model before sending".to_string());
    }
    if route.provider == ModelProviderRoute::Ollama {
        let installed = state
            .ollama
            .read()
            .await
            .list_models()
            .await
            .map_err(|e| e.to_string())?;
        validate_installed_models(models, &installed)?;
    }
    Ok(())
}

fn validate_installed_models(
    models: &[String],
    installed: &[crate::models::canvas::AvailableModel],
) -> Result<(), String> {
    for model in models {
        if !installed.iter().any(|available| &available.id == model) {
            return Err(format!(
                "Local model '{model}' is unavailable. Select an installed Ollama model."
            ));
        }
    }
    Ok(())
}

pub(super) fn inherit_prompt_runtime(
    request: &mut crate::models::canvas::PromptRequest,
    session: &CanvasSession,
    settings: &UserSettings,
) -> Result<(), String> {
    if request.runtime_provider.is_some() || request.twin_llm_provider.is_some() {
        return Ok(());
    }
    if let Some(parent) = request
        .parent_tile_id
        .as_ref()
        .and_then(|id| session.prompt_tiles.iter().find(|tile| &tile.id == id))
    {
        let route = resolve_runtime_route(
            &parent.prompt_type,
            &parent.context_mode,
            parent.runtime_provider.as_deref(),
            parent.twin_llm_provider.as_deref(),
            settings,
        )?;
        request.runtime_provider = Some(route.provider.as_str().to_string());
        if request.models.is_empty() {
            request.models = request
                .parent_model_id
                .clone()
                .map(|model| vec![model])
                .unwrap_or_else(|| parent.models.clone());
        }
    } else if let Some(parent) = request
        .parent_debate_id
        .as_ref()
        .and_then(|id| session.debates.iter().find(|debate| &debate.id == id))
    {
        let route = resolve_debate_route(
            session,
            &parent.source_tile_ids,
            parent.runtime_provider.as_deref(),
            settings,
        )?;
        request.runtime_provider = Some(route.provider.as_str().to_string());
        if request.models.is_empty() {
            request.models = parent.participating_models.clone();
        }
    }
    Ok(())
}

pub(super) fn resolve_model_route(
    prompt_type: &PromptType,
    context_mode: &ContextMode,
    twin_provider_override: Option<&str>,
    settings: &UserSettings,
) -> Result<ModelRoute, String> {
    let twin_provider = twin_provider_override
        .map(|provider| provider.trim().to_ascii_lowercase())
        .filter(|provider| provider == "ollama" || provider == "openrouter")
        .unwrap_or_else(|| settings.twin_llm_provider.to_ascii_lowercase());

    if is_vault_context_prompt(prompt_type, context_mode) && twin_provider == "ollama" {
        let model = settings.ollama_model.trim();
        if model.is_empty() {
            return Err(
                "Select an Ollama model for local vault/twin responses before sending vault context"
                    .to_string(),
            );
        }

        return Ok(ModelRoute {
            provider: ModelProviderRoute::Ollama,
            model_ids: vec![model.to_string()],
        });
    }

    Ok(ModelRoute {
        provider: ModelProviderRoute::OpenRouter,
        model_ids: Vec::new(),
    })
}

pub(super) fn is_vault_context_prompt(
    prompt_type: &PromptType,
    context_mode: &ContextMode,
) -> bool {
    prompt_type == &PromptType::Decision
        || matches!(
            context_mode,
            ContextMode::KnowledgeSearch
                | ContextMode::Semantic
                | ContextMode::Twin
                | ContextMode::FullHistory
                | ContextMode::Compact
        )
}

pub(super) fn effective_model_ids(
    route: &ModelRoute,
    requested_model_ids: &[String],
) -> Vec<String> {
    match route.provider {
        ModelProviderRoute::Ollama => {
            if requested_model_ids.is_empty() {
                route.model_ids.clone()
            } else {
                requested_model_ids.to_vec()
            }
        }
        ModelProviderRoute::OpenRouter => requested_model_ids.to_vec(),
    }
}

pub(super) async fn append_canvas_trace(
    twin_store_arc: Arc<RwLock<TwinStore>>,
    session_id: &str,
    event_type: TraceEventType,
    payload: serde_json::Value,
) {
    let mut twin_store = twin_store_arc.write().await;
    if let Err(error) = twin_store.append_trace_event(session_id, event_type, payload) {
        log::error!(
            "Failed to append twin trace for session '{}': {}",
            session_id,
            error
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn canvas_twin_target_shares_current_cache_and_blocks_queued_writes_after_vault_change() {
        let original = tempfile::tempdir().unwrap();
        let replacement = tempfile::tempdir().unwrap();
        let store = Arc::new(RwLock::new(TwinStore::new(original.path().to_path_buf())));
        let target = CanvasTwinTarget::capture(&store).await;
        for kind in ["response", "debate_chair"] {
            append_scoped_canvas_trace(target.clone(), "session", TraceEventType::WorkingMemoryCompiled,
                serde_json::json!({"kind": kind})).await;
        }
        assert_eq!(store.write().await.get_session_trace("session").unwrap().events.len(), 2);

        // The destination must be checked after acquiring the lock: both the
        // response and debate completion may already be waiting when it changes.
        let mut lock = store.write().await;
        let response = append_scoped_canvas_trace(target.clone(), "session", TraceEventType::WorkingMemoryCompiled,
            serde_json::json!({"kind": "response", "content": "old private context"}));
        let debate = append_scoped_canvas_trace(target.clone(), "session", TraceEventType::WorkingMemoryCompiled,
            serde_json::json!({"kind": "debate_chair", "recap": "old private context"}));
        tokio::pin!(response, debate);
        assert!(futures::poll!(&mut response).is_pending());
        assert!(futures::poll!(&mut debate).is_pending());
        *lock = TwinStore::new(replacement.path().to_path_buf());
        drop(lock);
        response.await;
        debate.await;

        assert!(target.write_if_current().await.is_none());
        assert_eq!(std::fs::read_dir(replacement.path().join("traces")).unwrap().count(), 0);
        let mut original_store = TwinStore::new(original.path().to_path_buf());
        assert_eq!(original_store.get_session_trace("session").unwrap().events.len(), 2);
        let new_target = CanvasTwinTarget::capture(&store).await;
        assert!(new_target.write_if_current().await.is_some());
    }

    #[test]
    fn operation_snapshot_rejects_changed_endpoint_and_survives_later_settings_changes() {
        use crate::services::ollama::OllamaService;
        let mut current = OllamaService::new("http://localhost:11434".into());
        let snapshot = snapshot_ollama_service(
            &current,
            &ModelProviderRoute::Ollama,
            Some("http://localhost:11434"),
        )
        .unwrap();
        current.set_base_url("http://different-host:11434".into());
        assert_eq!(snapshot.base_url(), "http://localhost:11434");
        assert!(snapshot_ollama_service(
            &current,
            &ModelProviderRoute::Ollama,
            Some("http://localhost:11434")
        )
        .is_err());
    }

    #[test]
    fn explicit_local_runtime_is_independent_of_context_and_global_provider() {
        let settings = UserSettings::default();
        for context in [
            ContextMode::None,
            ContextMode::KnowledgeSearch,
            ContextMode::Twin,
            ContextMode::FullHistory,
            ContextMode::Compact,
        ] {
            let route = resolve_runtime_route(
                &PromptType::Standard,
                &context,
                Some("ollama"),
                Some("openrouter"),
                &settings,
            )
            .unwrap();
            assert_eq!(route.provider, ModelProviderRoute::Ollama);
            assert_eq!(
                effective_model_ids(&route, &["installed:8b".into()]),
                vec!["installed:8b"]
            );
        }
    }

    #[test]
    fn invalid_explicit_runtime_never_falls_back_to_cloud() {
        assert!(resolve_runtime_route(
            &PromptType::Standard,
            &ContextMode::None,
            Some("unknown"),
            None,
            &UserSettings::default()
        )
        .is_err());
    }

    #[test]
    fn mixed_debate_sources_require_an_explicit_destination() {
        use crate::models::canvas::PromptTile;
        let mut session = CanvasSession::default();
        session.prompt_tiles = vec![
            PromptTile {
                id: "local".into(),
                runtime_provider: Some("ollama".into()),
                ..Default::default()
            },
            PromptTile {
                id: "api".into(),
                runtime_provider: Some("openrouter".into()),
                ..Default::default()
            },
        ];
        let ids = vec!["local".into(), "api".into()];
        assert!(resolve_debate_route(&session, &ids, None, &UserSettings::default()).is_err());
        let route =
            resolve_debate_route(&session, &ids, Some("ollama"), &UserSettings::default()).unwrap();
        assert_eq!(route.provider, ModelProviderRoute::Ollama);
        let local =
            resolve_debate_route(&session, &["local".into()], None, &UserSettings::default())
                .unwrap();
        assert_eq!(local.provider, ModelProviderRoute::Ollama);
    }

    #[test]
    fn local_selection_must_match_installed_model_exactly() {
        let installed = vec![serde_json::from_value(serde_json::json!({
            "id": "qwen3:8b", "name": "qwen3", "provider": "Ollama"
        }))
        .unwrap()];
        assert!(validate_installed_models(&["qwen3:8b".into()], &installed).is_ok());
        assert!(validate_installed_models(&["qwen3:14b".into()], &installed)
            .unwrap_err()
            .contains("unavailable"));
        assert!(validate_installed_models(&["qwen3:8b".into()], &[]).is_err());
    }

    #[test]
    fn branches_inherit_runtime_and_parent_model_but_allow_explicit_override() {
        use crate::models::canvas::{PromptRequest, PromptTile};
        let mut session = CanvasSession::default();
        session.prompt_tiles.push(PromptTile {
            id: "parent".into(),
            runtime_provider: Some("ollama".into()),
            models: vec!["qwen3:8b".into(), "llama3:8b".into()],
            ..Default::default()
        });
        let mut request: PromptRequest = serde_json::from_value(serde_json::json!({
            "prompt": "follow up", "models": [], "parent_tile_id": "parent", "parent_model_id": "qwen3:8b"
        })).unwrap();
        inherit_prompt_runtime(&mut request, &session, &UserSettings::default()).unwrap();
        assert_eq!(request.runtime_provider.as_deref(), Some("ollama"));
        assert_eq!(request.models, vec!["qwen3:8b"]);
        request.runtime_provider = Some("openrouter".into());
        request.models = vec!["api/model".into()];
        inherit_prompt_runtime(&mut request, &session, &UserSettings::default()).unwrap();
        assert_eq!(request.runtime_provider.as_deref(), Some("openrouter"));
        assert_eq!(request.models, vec!["api/model"]);
    }

    #[test]
    fn legacy_branch_uses_parent_context_for_provider_fallback() {
        use crate::models::canvas::{PromptRequest, PromptTile};
        let mut settings = UserSettings::default();
        settings.twin_llm_provider = "ollama".into();
        settings.ollama_model = "qwen3:8b".into();
        let mut session = CanvasSession::default();
        session.prompt_tiles.push(PromptTile {
            id: "parent".into(),
            context_mode: ContextMode::None,
            models: vec!["api/model".into()],
            ..Default::default()
        });
        let mut request: PromptRequest = serde_json::from_value(serde_json::json!({
            "prompt": "follow up", "models": [], "parent_tile_id": "parent", "context_mode": "compact"
        })).unwrap();
        inherit_prompt_runtime(&mut request, &session, &settings).unwrap();
        assert_eq!(request.runtime_provider.as_deref(), Some("openrouter"));
        assert_eq!(request.models, vec!["api/model"]);
    }

    #[test]
    fn model_route_uses_ollama_for_all_vault_context_when_configured() {
        let mut settings = crate::models::settings::UserSettings::default();
        settings.twin_llm_provider = "ollama".to_string();
        settings.ollama_model = "llama3.1:8b".to_string();

        let decision_route = resolve_model_route(
            &PromptType::Decision,
            &ContextMode::KnowledgeSearch,
            None,
            &settings,
        )
        .unwrap();
        let twin_route =
            resolve_model_route(&PromptType::Standard, &ContextMode::Twin, None, &settings)
                .unwrap();
        let normal_route =
            resolve_model_route(&PromptType::Standard, &ContextMode::None, None, &settings)
                .unwrap();

        assert_eq!(decision_route.provider, ModelProviderRoute::Ollama);
        assert_eq!(decision_route.model_ids, vec!["llama3.1:8b".to_string()]);
        assert_eq!(twin_route.provider, ModelProviderRoute::Ollama);
        assert_eq!(normal_route.provider, ModelProviderRoute::OpenRouter);
        assert!(normal_route.model_ids.is_empty());
    }

    #[test]
    fn effective_model_ids_honors_requested_ollama_models() {
        let route = ModelRoute {
            provider: ModelProviderRoute::Ollama,
            model_ids: vec!["llama3.1:8b".to_string()],
        };

        let effective = effective_model_ids(&route, &["qwen3:14b".to_string()]);

        assert_eq!(effective, vec!["qwen3:14b".to_string()]);
    }

    #[test]
    fn effective_model_ids_falls_back_to_configured_ollama_model() {
        let route = ModelRoute {
            provider: ModelProviderRoute::Ollama,
            model_ids: vec!["llama3.1:8b".to_string()],
        };

        let effective = effective_model_ids(&route, &[]);

        assert_eq!(effective, vec!["llama3.1:8b".to_string()]);
    }

    #[test]
    fn model_route_allows_openrouter_for_vault_context_override() {
        let mut settings = crate::models::settings::UserSettings::default();
        settings.twin_llm_provider = "ollama".to_string();
        settings.ollama_model = "llama3.1:8b".to_string();

        let route = resolve_model_route(
            &PromptType::Decision,
            &ContextMode::Twin,
            Some("openrouter"),
            &settings,
        )
        .unwrap();

        assert_eq!(route.provider, ModelProviderRoute::OpenRouter);
        assert!(route.model_ids.is_empty());
    }

    #[test]
    fn model_route_fails_closed_when_local_twin_model_is_missing() {
        let mut settings = crate::models::settings::UserSettings::default();
        settings.twin_llm_provider = "ollama".to_string();

        let error = resolve_model_route(
            &PromptType::Decision,
            &ContextMode::KnowledgeSearch,
            None,
            &settings,
        )
        .unwrap_err();

        assert!(error.contains("Select an Ollama model"));
    }
}
