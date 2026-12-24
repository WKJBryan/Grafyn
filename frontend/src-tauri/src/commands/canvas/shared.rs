use crate::models::canvas::{
    CanvasSession, CanvasStreamEvent, ContextMode, PromptRequest, PromptTile, PromptType,
};
use crate::models::settings::UserSettings;
use crate::models::twin::TraceEventType;
use crate::services::ollama::OllamaService;
use crate::services::openrouter::{
    is_openrouter_model_id, ChatCompletion, OpenRouterChatRequest, OpenRouterService, StreamUpdate,
};
use crate::services::twin::TwinStore;
use futures::StreamExt;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use tauri::Emitter;
use tokio::sync::RwLock;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ModelRoute {
    pub(super) provider: ModelProviderRoute,
    /// The configured local model; empty for OpenRouter.
    pub(super) model_ids: Vec<String>,
}

impl ModelRoute {
    /// The model to ask for a saved or requested id. Ollama has no cloud models, so
    /// a cloud id left on a local conversation means the configured local model.
    pub(super) fn model_for<'a>(&'a self, model_id: &'a str) -> &'a str {
        match self.model_ids.first() {
            Some(local) if is_openrouter_model_id(model_id) => local,
            _ => model_id,
        }
    }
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

    fn parse(provider: Option<&str>) -> Option<Self> {
        match provider?.trim().to_ascii_lowercase().as_str() {
            "openrouter" => Some(Self::OpenRouter),
            "ollama" => Some(Self::Ollama),
            _ => None,
        }
    }
}

/// Ollama sends its headers only after loading the model, which can take minutes.
const OPEN_STREAM_TIMEOUT: Duration = Duration::from_secs(5 * 60);

pub(super) type UpdateStream =
    Pin<Box<dyn futures::Stream<Item = anyhow::Result<StreamUpdate>> + Send>>;

/// The provider a canvas call was routed to. Every call clones the service out
/// of its lock first, so a slow model never blocks a settings save. Ollama
/// ignores the OpenRouter-only request fields.
#[derive(Clone)]
pub(super) struct ModelClient {
    pub(super) provider: ModelProviderRoute,
    pub(super) openrouter: Arc<RwLock<OpenRouterService>>,
    pub(super) ollama: Arc<RwLock<OllamaService>>,
}

impl ModelClient {
    pub(super) async fn open_stream(
        &self,
        request: OpenRouterChatRequest<'_>,
        session_id: &str,
    ) -> anyhow::Result<UpdateStream> {
        tokio::time::timeout(OPEN_STREAM_TIMEOUT, self.connect(request, session_id))
            .await
            .map_err(|_| {
                let minutes = OPEN_STREAM_TIMEOUT.as_secs() / 60;
                anyhow::anyhow!("The model did not start answering within {minutes} minutes")
            })?
    }

    async fn connect(
        &self,
        request: OpenRouterChatRequest<'_>,
        session_id: &str,
    ) -> anyhow::Result<UpdateStream> {
        match self.provider {
            ModelProviderRoute::Ollama => {
                let ollama = self.ollama.read().await.clone();
                let stream = ollama
                    .chat_stream(
                        request.model,
                        request.messages,
                        request.system_prompt,
                        request.temperature,
                    )
                    .await?;
                Ok(Box::pin(stream.map(|result| {
                    result.map(|content| StreamUpdate {
                        content,
                        cost_usd: None,
                    })
                })))
            }
            ModelProviderRoute::OpenRouter => {
                let openrouter = self.openrouter.read().await.clone();
                let cache_id = format!("canvas:{session_id}:{}", request.model);
                let stream = openrouter.chat_stream(request, Some(&cache_id)).await?;
                Ok(Box::pin(stream))
            }
        }
    }

    pub(super) async fn complete(
        &self,
        request: OpenRouterChatRequest<'_>,
    ) -> anyhow::Result<ChatCompletion> {
        match self.provider {
            ModelProviderRoute::Ollama => {
                let ollama = self.ollama.read().await.clone();
                let content = ollama
                    .chat(
                        request.model,
                        request.messages,
                        request.system_prompt,
                        request.temperature,
                    )
                    .await?;
                Ok(ChatCompletion {
                    content,
                    reasoning_effort: None,
                })
            }
            ModelProviderRoute::OpenRouter => {
                let openrouter = self.openrouter.read().await.clone();
                openrouter.chat(request).await
            }
        }
    }
}

pub(super) fn resolve_model_route(
    prompt_type: &PromptType,
    context_mode: &ContextMode,
    twin_provider_override: Option<&str>,
    settings: &UserSettings,
) -> Result<ModelRoute, String> {
    let provider = provider_or_default(twin_provider_override, prompt_type, context_mode, settings);
    if provider == ModelProviderRoute::Ollama {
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

/// Route a new prompt and record the provider and models on the request, so the
/// saved tile keeps them when the setting changes later.
pub(super) fn route_prompt(
    session: &CanvasSession,
    request: &mut PromptRequest,
    settings: &UserSettings,
) -> Result<ModelRoute, String> {
    let provider = request_provider(session, request, settings)?;
    request.twin_llm_provider = Some(provider.as_str().to_string());
    let route = resolve_model_route(
        &request.prompt_type,
        &request.context_mode,
        request.twin_llm_provider.as_deref(),
        settings,
    )?;
    request.models = effective_model_ids(&route, &request.models);
    Ok(route)
}

/// A debate and its recap carry the source answers, so both run where those ran.
/// With the sources deleted it follows the setting.
pub(super) fn route_for_tiles(
    session: &CanvasSession,
    tile_ids: &[String],
    settings: &UserSettings,
) -> Result<ModelRoute, String> {
    let mut providers = session
        .prompt_tiles
        .iter()
        .filter(|tile| tile_ids.contains(&tile.id))
        .map(|tile| tile_provider(tile, settings));
    let provider = providers.next();
    if providers.any(|other| Some(other) != provider) {
        return Err(
            "Pick answers from one runtime: a debate cannot mix Private Local and OpenRouter answers"
                .to_string(),
        );
    }
    resolve_model_route(
        &PromptType::Standard,
        &ContextMode::KnowledgeSearch,
        provider.as_ref().map(ModelProviderRoute::as_str),
        settings,
    )
}

/// A follow-up sends the text above it, so it never leaves Ollama below a local
/// answer, and otherwise stays on the parent's runtime unless the user chose one.
/// A cloud parent that read no vault text is not consent to send vault text
/// there, so that case follows the setting.
fn request_provider(
    session: &CanvasSession,
    request: &mut PromptRequest,
    settings: &UserSettings,
) -> Result<ModelProviderRoute, String> {
    let explicit = ModelProviderRoute::parse(request.twin_llm_provider.as_deref());
    let below_local = session
        .ancestors(
            request.parent_tile_id.as_deref(),
            request.parent_debate_id.as_deref(),
        )
        .iter()
        .any(|tile| tile_provider(tile, settings) == ModelProviderRoute::Ollama);
    if below_local && explicit == Some(ModelProviderRoute::OpenRouter) {
        return Err(
            "This conversation has Private Local answers, so it cannot go to OpenRouter. Reply with Private Local instead."
                .to_string(),
        );
    }
    if let Some(explicit) = explicit {
        return Ok(explicit);
    }

    let without_parent =
        provider_or_default(None, &request.prompt_type, &request.context_mode, settings);
    // A debate reply sends the recap, so the debate's source answers are its parents.
    let debate_sources = request
        .parent_debate_id
        .as_ref()
        .and_then(|id| session.debates.iter().find(|debate| &debate.id == id))
        .map(|debate| debate.source_tile_ids.as_slice());
    let parent_ids = debate_sources.unwrap_or(request.parent_tile_id.as_slice());
    let parents: Vec<_> = session
        .prompt_tiles
        .iter()
        .filter(|tile| parent_ids.contains(&tile.id))
        .collect();
    if debate_sources.is_none() && parents.is_empty() {
        return Ok(without_parent);
    }

    let parent_provider = route_for_tiles(session, parent_ids, settings)?.provider;
    if below_local {
        return Ok(ModelProviderRoute::Ollama);
    }
    if parent_provider == ModelProviderRoute::OpenRouter
        && reads_vault(&request.prompt_type, &request.context_mode)
        && !parents
            .iter()
            .any(|parent| reads_vault(&parent.prompt_type, &parent.context_mode))
    {
        if without_parent == ModelProviderRoute::Ollama {
            // The request still names the parent's cloud models; empty means the configured one.
            request.models.clear();
        }
        Ok(without_parent)
    } else {
        Ok(parent_provider)
    }
}

/// Whether any tile of this chat ran on Ollama. What was learned from it then stays local.
pub(crate) fn has_local_answers(session: &CanvasSession, settings: &UserSettings) -> bool {
    session
        .prompt_tiles
        .iter()
        .any(|tile| tile_provider(tile, settings) == ModelProviderRoute::Ollama)
}

/// The provider that answered a saved tile.
pub(super) fn tile_provider(tile: &PromptTile, settings: &UserSettings) -> ModelProviderRoute {
    provider_or_default(
        tile.twin_llm_provider.as_deref(),
        &tile.prompt_type,
        &tile.context_mode,
        settings,
    )
}

fn provider_or_default(
    chosen: Option<&str>,
    prompt_type: &PromptType,
    context_mode: &ContextMode,
    settings: &UserSettings,
) -> ModelProviderRoute {
    ModelProviderRoute::parse(chosen).unwrap_or_else(|| {
        if is_vault_context_prompt(prompt_type, context_mode) {
            ModelProviderRoute::parse(Some(&settings.twin_llm_provider))
                .unwrap_or(ModelProviderRoute::OpenRouter)
        } else {
            ModelProviderRoute::OpenRouter
        }
    })
}

fn reads_vault(prompt_type: &PromptType, context_mode: &ContextMode) -> bool {
    prompt_type == &PromptType::Decision
        || matches!(
            context_mode,
            ContextMode::KnowledgeSearch | ContextMode::Twin
        )
}

fn is_vault_context_prompt(prompt_type: &PromptType, context_mode: &ContextMode) -> bool {
    reads_vault(prompt_type, context_mode)
        || matches!(
            context_mode,
            ContextMode::FullHistory | ContextMode::Compact
        )
}

pub(super) fn effective_model_ids(
    route: &ModelRoute,
    requested_model_ids: &[String],
) -> Vec<String> {
    let mut model_ids: Vec<String> = Vec::new();
    for model_id in requested_model_ids {
        let model_id = route.model_for(model_id);
        if !model_ids.iter().any(|known| known == model_id) {
            model_ids.push(model_id.to_string());
        }
    }
    if model_ids.is_empty() {
        route.model_ids.clone()
    } else {
        model_ids
    }
}

pub(super) fn emit_to(
    window: tauri::Window,
) -> impl Fn(CanvasStreamEvent) + Clone + Send + Sync + 'static {
    move |event| {
        let _ = window.emit("canvas-stream", event);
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
    use crate::commands::canvas::test_support::{build_session, build_tile, ollama_client};
    use crate::models::canvas::Debate;
    use crate::services::canvas_store::CanvasStore;

    #[tokio::test]
    async fn provider_calls_do_not_hold_the_service_lock() {
        for streaming in [false, true] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let client = ollama_client(format!("http://{}", listener.local_addr().unwrap()));
            let caller = client.clone();
            let call = tokio::spawn(async move {
                let request = OpenRouterChatRequest {
                    model: "llama3.1:8b",
                    messages: Vec::new(),
                    system_prompt: None,
                    temperature: None,
                    max_tokens: None,
                    reasoning_effort: None,
                    web_search: false,
                    web_search_max_results: 0,
                };
                if streaming {
                    caller.open_stream(request, "session").await.map(drop)
                } else {
                    caller.complete(request).await.map(drop)
                }
            });
            // Accept the connection, then never answer it.
            let _connection = tokio::task::spawn_blocking(move || listener.accept())
                .await
                .unwrap()
                .unwrap();

            let lock = tokio::time::timeout(Duration::from_secs(1), client.ollama.write()).await;

            assert!(
                lock.is_ok(),
                "lock held across the call (streaming: {streaming})"
            );
            assert!(!call.is_finished());
            call.abort();
        }
    }

    #[tokio::test]
    async fn a_provider_that_never_answers_ends_in_an_error() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let client = ollama_client(format!("http://{}", listener.local_addr().unwrap()));
        let call = tokio::spawn(async move {
            let request = OpenRouterChatRequest {
                model: "llama3.1:8b",
                messages: Vec::new(),
                system_prompt: None,
                temperature: None,
                max_tokens: None,
                reasoning_effort: None,
                web_search: false,
                web_search_max_results: 0,
            };
            client.open_stream(request, "session").await.map(drop)
        });
        // Take the whole request, then stay silent.
        let _connection = tokio::task::spawn_blocking(move || {
            let mut connection = listener.accept().unwrap().0;
            assert!(std::io::Read::read(&mut connection, &mut [0; 4096]).unwrap() > 0);
            connection
        })
        .await
        .unwrap();

        tokio::time::pause();
        let ended = tokio::time::timeout(Duration::from_secs(600), call).await;

        let error = ended.expect("still waiting").unwrap().unwrap_err();
        assert!(error.to_string().contains("5 minutes"), "{error}");
    }

    #[test]
    fn model_route_uses_ollama_for_all_vault_context_when_configured() {
        let settings = crate::models::settings::UserSettings {
            twin_llm_provider: "ollama".to_string(),
            ollama_model: "llama3.1:8b".to_string(),
            ..Default::default()
        };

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

    /// The provider a child prompt gets, after the write-back to the request.
    fn child_provider(
        parent: (ContextMode, Option<&str>),
        child_mode: ContextMode,
        requested: Option<&str>,
        setting: &str,
    ) -> String {
        let request = routed_child(parent, child_mode, requested, setting);
        request.twin_llm_provider.unwrap()
    }

    fn routed_child(
        parent: (ContextMode, Option<&str>),
        child_mode: ContextMode,
        requested: Option<&str>,
        setting: &str,
    ) -> PromptRequest {
        let settings = UserSettings {
            twin_llm_provider: setting.to_string(),
            ollama_model: "llama3.1:8b".to_string(),
            ..Default::default()
        };
        let mut tile = build_tile("parent", "Prompt", "model", "Answer", None, None);
        tile.context_mode = parent.0;
        tile.twin_llm_provider = parent.1.map(str::to_string);
        let session = CanvasSession {
            prompt_tiles: vec![tile],
            ..Default::default()
        };
        let mut request: PromptRequest =
            serde_json::from_value(serde_json::json!({ "prompt": "Next", "models": ["model"] }))
                .unwrap();
        request.context_mode = child_mode;
        request.parent_tile_id = Some("parent".to_string());
        request.parent_model_id = Some("model".to_string());
        request.twin_llm_provider = requested.map(str::to_string);

        let route = route_prompt(&session, &mut request, &settings).unwrap();
        assert_eq!(
            request.twin_llm_provider.as_deref(),
            Some(route.provider.as_str())
        );
        request
    }

    const ALL_MODES: [ContextMode; 5] = [
        ContextMode::None,
        ContextMode::FullHistory,
        ContextMode::Compact,
        ContextMode::KnowledgeSearch,
        ContextMode::Twin,
    ];
    const VAULT_MODES: [ContextMode; 2] = [
        ContextMode::KnowledgeSearch,
        ContextMode::Twin,
    ];

    #[test]
    fn a_cloud_conversation_can_move_to_ollama() {
        let provider = child_provider(
            (ContextMode::Twin, Some("openrouter")),
            ContextMode::FullHistory,
            Some("ollama"),
            "openrouter",
        );
        assert_eq!(provider, "ollama");
    }

    /// An old canvas on disk: a local root, then a cloud branch that sent none of it.
    #[test]
    fn local_text_above_an_old_cloud_branch_never_reaches_openrouter() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = CanvasStore::new(dir.path().to_path_buf());
        let create = serde_json::from_value(serde_json::json!({ "title": "Old" })).unwrap();
        let session_id = store.create_session(create).unwrap().id;
        let (local, cloud) = ("llama3.1:8b", "openai/gpt-4o");
        let mut root = build_tile("root", "Prompt", local, "Private", None, None);
        root.context_mode = ContextMode::Twin;
        root.twin_llm_provider = Some("ollama".to_string());
        store.add_tile(&session_id, root).unwrap();
        let branch = build_tile("branch", "Prompt", cloud, "Cloud", Some("root"), Some(local));
        store.add_tile(&session_id, branch).unwrap();
        let session = CanvasStore::new(dir.path().to_path_buf())
            .get_session(&session_id)
            .unwrap();

        for setting in ["openrouter", "ollama"] {
            let settings = UserSettings {
                twin_llm_provider: setting.to_string(),
                ollama_model: local.to_string(),
                ..Default::default()
            };
            assert_eq!(
                tile_provider(&session.prompt_tiles[1], &settings),
                ModelProviderRoute::OpenRouter,
                "regenerating the branch sends only its own prompt"
            );

            let mut follow_up: PromptRequest = serde_json::from_value(serde_json::json!({
                "prompt": "Next",
                "models": [cloud],
                "context_mode": "full_history",
                "parent_tile_id": "branch",
                "parent_model_id": cloud,
            }))
            .unwrap();
            let mut sent_out = follow_up.clone();
            let route = route_prompt(&session, &mut follow_up, &settings).unwrap();
            assert_eq!(route.provider, ModelProviderRoute::Ollama, "{setting}");
            assert_eq!(follow_up.models, [local], "{setting}");

            sent_out.twin_llm_provider = Some("openrouter".to_string());
            let error = route_prompt(&session, &mut sent_out, &settings).unwrap_err();
            assert!(error.contains("Private Local"), "{error}");
        }
    }

    #[test]
    fn child_of_a_private_local_tile_never_resolves_to_openrouter() {
        for parent_mode in ALL_MODES {
            for child_mode in ALL_MODES {
                for setting in ["openrouter", "ollama"] {
                    let provider = child_provider(
                        (parent_mode.clone(), Some("ollama")),
                        child_mode.clone(),
                        None,
                        setting,
                    );
                    assert_eq!(
                        provider, "ollama",
                        "parent {parent_mode:?}, child {child_mode:?}, setting {setting}"
                    );
                }
            }
        }
    }

    #[test]
    fn vault_child_of_a_cloud_tile_without_vault_text_follows_the_setting() {
        for parent in [
            (ContextMode::None, None),
            (ContextMode::None, Some("openrouter")),
            (ContextMode::FullHistory, Some("openrouter")),
        ] {
            for child_mode in VAULT_MODES {
                for setting in ["openrouter", "ollama"] {
                    let provider =
                        child_provider(parent.clone(), child_mode.clone(), None, setting);
                    assert_eq!(provider, setting, "parent {parent:?}, child {child_mode:?}");
                }
            }
        }
    }

    #[test]
    fn a_child_moved_to_ollama_by_the_setting_does_not_keep_the_cloud_models() {
        let cloud = (ContextMode::None, None);
        let local = (ContextMode::Twin, Some("ollama"));
        for (parent, requested, setting, model) in [
            (cloud.clone(), None, "ollama", "llama3.1:8b"),
            (cloud.clone(), None, "openrouter", "model"),
            (cloud, Some("ollama"), "ollama", "model"),
            (local, None, "ollama", "model"),
        ] {
            let request = routed_child(parent, ContextMode::Twin, requested, setting);
            assert_eq!(request.models, [model], "{requested:?}, setting {setting}");
        }
    }

    #[test]
    fn other_children_of_a_cloud_tile_stay_on_openrouter() {
        for parent in [
            (ContextMode::None, None),
            (ContextMode::FullHistory, Some("openrouter")),
        ] {
            for child_mode in [ContextMode::FullHistory, ContextMode::Compact] {
                let provider = child_provider(parent.clone(), child_mode.clone(), None, "ollama");
                assert_eq!(
                    provider, "openrouter",
                    "parent {parent:?}, child {child_mode:?}"
                );
            }
        }
        // The parent already sent vault text to the cloud by choice.
        let provider = child_provider(
            (ContextMode::Twin, Some("openrouter")),
            ContextMode::KnowledgeSearch,
            None,
            "ollama",
        );
        assert_eq!(provider, "openrouter");
    }

    #[test]
    fn child_of_an_old_context_tile_follows_the_setting() {
        for setting in ["openrouter", "ollama"] {
            let provider = child_provider(
                (ContextMode::Twin, None),
                ContextMode::FullHistory,
                None,
                setting,
            );
            assert_eq!(provider, setting);
        }
    }

    /// Route a debate reply. `sources` are the saved answers the debate quotes.
    fn reply_provider(
        sources: &[(ContextMode, Option<&str>)],
        reply_mode: ContextMode,
        requested: Option<&str>,
        setting: &str,
    ) -> Result<String, String> {
        let settings = UserSettings {
            twin_llm_provider: setting.to_string(),
            ollama_model: "llama3.1:8b".to_string(),
            ..Default::default()
        };
        let prompt_tiles = sources
            .iter()
            .enumerate()
            .map(|(index, (mode, provider))| {
                let id = format!("source-{index}");
                let mut tile = build_tile(&id, "Prompt", "model", "Answer", None, None);
                tile.context_mode = mode.clone();
                tile.twin_llm_provider = provider.map(str::to_string);
                tile
            })
            .collect();
        let session = CanvasSession {
            prompt_tiles,
            debates: vec![Debate {
                id: "debate-1".to_string(),
                source_tile_ids: vec!["source-0".to_string(), "source-1".to_string()],
                recap: Some("Private recap".to_string()),
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut request: PromptRequest =
            serde_json::from_value(serde_json::json!({ "prompt": "Next", "models": ["model"] }))
                .unwrap();
        request.context_mode = reply_mode;
        request.parent_debate_id = Some("debate-1".to_string());
        request.twin_llm_provider = requested.map(str::to_string);

        let route = route_prompt(&session, &mut request, &settings)?;
        assert_eq!(
            request.twin_llm_provider.as_deref(),
            Some(route.provider.as_str())
        );
        Ok(route.provider.as_str().to_string())
    }

    #[test]
    fn reply_to_a_private_local_debate_stays_on_ollama() {
        let sources = [
            (ContextMode::Twin, Some("ollama")),
            (ContextMode::None, Some("ollama")),
        ];
        for reply_mode in ALL_MODES {
            for setting in ["openrouter", "ollama"] {
                for requested in [None, Some("ollama")] {
                    let provider = reply_provider(&sources, reply_mode.clone(), requested, setting);
                    assert_eq!(
                        provider.as_deref(),
                        Ok("ollama"),
                        "reply {reply_mode:?}, setting {setting}, requested {requested:?}"
                    );
                }
                let error =
                    reply_provider(&sources, reply_mode.clone(), Some("openrouter"), setting)
                        .unwrap_err();
                assert!(error.contains("Private Local"), "{error}");
            }
        }
    }

    #[test]
    fn reply_to_a_cloud_debate_follows_the_same_rules_as_a_cloud_tile() {
        let plain = [(ContextMode::None, None), (ContextMode::None, None)];
        let vault = [
            (ContextMode::None, None),
            (ContextMode::Twin, Some("openrouter")),
        ];
        for (sources, reply_mode, requested, expected) in [
            (&plain, ContextMode::None, None, "openrouter"),
            (&plain, ContextMode::FullHistory, None, "openrouter"),
            (&plain, ContextMode::KnowledgeSearch, None, "ollama"),
            (&plain, ContextMode::Twin, Some("openrouter"), "openrouter"),
            (&vault, ContextMode::KnowledgeSearch, None, "openrouter"),
        ] {
            let provider = reply_provider(sources, reply_mode.clone(), requested, "ollama");
            assert_eq!(provider.as_deref(), Ok(expected), "reply {reply_mode:?}");
        }
    }

    #[test]
    fn reply_to_a_debate_without_sources_follows_the_setting() {
        for setting in ["openrouter", "ollama"] {
            for reply_mode in ALL_MODES {
                let provider = reply_provider(&[], reply_mode.clone(), None, setting);
                assert_eq!(provider.as_deref(), Ok(setting), "reply {reply_mode:?}");
            }
        }
    }

    #[test]
    fn reply_to_an_old_mixed_debate_never_goes_to_openrouter() {
        let sources = [
            (ContextMode::Twin, Some("ollama")),
            (ContextMode::None, None),
        ];
        for (requested, message) in [
            (None, "one runtime"),
            (Some("openrouter"), "Reply with Private Local"),
        ] {
            let error =
                reply_provider(&sources, ContextMode::None, requested, "openrouter").unwrap_err();
            assert!(error.contains(message), "{error}");
        }
        let provider = reply_provider(&sources, ContextMode::None, Some("ollama"), "openrouter");
        assert_eq!(provider.as_deref(), Ok("ollama"));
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
    fn cloud_models_on_a_local_conversation_become_the_configured_one() {
        let requested = ["openai/gpt-4o", "hf.co/org/model:Q4", "google/gemini-pro"]
            .map(str::to_string);
        let mut route = ModelRoute {
            provider: ModelProviderRoute::Ollama,
            model_ids: vec!["llama3.1:8b".to_string()],
        };
        assert_eq!(
            effective_model_ids(&route, &requested),
            ["llama3.1:8b", "hf.co/org/model:Q4"]
        );

        route.provider = ModelProviderRoute::OpenRouter;
        route.model_ids.clear();
        assert_eq!(effective_model_ids(&route, &requested), requested);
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
        let settings = crate::models::settings::UserSettings {
            twin_llm_provider: "ollama".to_string(),
            ollama_model: "llama3.1:8b".to_string(),
            ..Default::default()
        };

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
        let settings = crate::models::settings::UserSettings {
            twin_llm_provider: "ollama".to_string(),
            ..Default::default()
        };

        let error = resolve_model_route(
            &PromptType::Decision,
            &ContextMode::KnowledgeSearch,
            None,
            &settings,
        )
        .unwrap_err();

        assert!(error.contains("Select an Ollama model"));
    }

    #[test]
    fn one_local_answer_makes_the_whole_chat_local() {
        let settings = UserSettings::default();
        let tile = |provider: &str| PromptTile {
            twin_llm_provider: Some(provider.to_string()),
            ..build_tile(provider, "Prompt", "model", "Answer", None, None)
        };
        let mut session = build_session(vec![tile("openrouter")]);
        assert!(!has_local_answers(&session, &settings));
        session.prompt_tiles.push(tile("ollama"));
        assert!(has_local_answers(&session, &settings));
    }
}
