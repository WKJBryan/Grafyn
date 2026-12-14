// Prevents additional console window on Windows in release
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod models;
mod services;

use models::boot::BootStatus;
use services::{
    canvas_store::CanvasStore,
    chunk_index::ChunkIndex,
    feedback::FeedbackService,
    graph_index::GraphIndex,
    knowledge_store::KnowledgeStore,
    link_discovery::LinkDiscoveryService,
    ollama::OllamaService,
    openrouter::OpenRouterService,
    retrieval::RetrievalService,
    search::{is_writer_lock_busy, SearchService},
    settings::SettingsService,
    twin::TwinStore,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;
use tauri::Emitter;
use tauri::Manager;
use tokio::sync::RwLock;

/// Application state holding all services
#[derive(Clone)]
pub struct AppState {
    pub knowledge_store: Arc<RwLock<KnowledgeStore>>,
    pub graph_index: Arc<RwLock<GraphIndex>>,
    pub search_service: Arc<RwLock<SearchService>>,
    pub canvas_store: Arc<RwLock<CanvasStore>>,
    pub openrouter: Arc<RwLock<OpenRouterService>>,
    pub ollama: Arc<RwLock<OllamaService>>,
    pub feedback_service: Arc<RwLock<FeedbackService>>,
    pub settings_service: Arc<RwLock<SettingsService>>,
    pub retrieval_service: Arc<RwLock<RetrievalService>>,
    pub chunk_index: Arc<RwLock<ChunkIndex>>,
    pub link_discovery: Arc<RwLock<LinkDiscoveryService>>,
    pub twin_store: Arc<RwLock<TwinStore>>,
    pub boot_state: Arc<RwLock<BootStatus>>,
    pub(crate) topic_hub_sync: Arc<commands::TopicHubSyncControl>,
}

/// Open a Tantivy index with its writer. Writer-lock contention (most likely the
/// bundled grafyn-mcp launched by Claude Desktop) is retried, then served read-only;
/// the directory is only wiped and recreated for non-lock failures (corruption),
/// never while another process holds the writer.
fn open_index<T>(
    name: &str,
    index_path: &std::path::Path,
    open: impl Fn() -> anyhow::Result<T>,
    open_readonly: impl Fn() -> anyhow::Result<T>,
) -> T {
    let mut result = open();
    for delay_ms in [100, 250, 500] {
        match &result {
            Err(e) if is_writer_lock_busy(e) => {
                std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                result = open();
            }
            _ => break,
        }
    }
    let err = match result {
        Ok(index) => return index,
        Err(err) => err,
    };

    if is_writer_lock_busy(&err) {
        match open_readonly() {
            Ok(index) => {
                log::warn!(
                    "{} writer lock is held by another process (likely grafyn-mcp launched by \
                     Claude Desktop). Running read-only: queries work, index updates are skipped \
                     until Grafyn restarts without it.",
                    name
                );
                return index;
            }
            Err(ro_err) => {
                // Deleting here would pull the directory out from under a live writer.
                log::error!(
                    "{} is locked by another process (likely grafyn-mcp) and could not be opened \
                     read-only: {:#}. Close Claude Desktop / grafyn-mcp and restart Grafyn.",
                    name,
                    ro_err
                );
                std::process::exit(1);
            }
        }
    }

    log::error!("Failed to open {}: {:#}. Rebuilding it.", name, err);
    if index_path.exists() {
        if let Err(rm_err) = std::fs::remove_dir_all(index_path) {
            log::error!("Failed to remove corrupted {}: {}", name, rm_err);
        }
    }
    open().unwrap_or_else(|e2| {
        log::error!("{} initialization failed after rebuild: {:#}", name, e2);
        std::process::exit(1);
    })
}

fn main() {
    services::log_buffer::init();

    tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            // Load user settings first (fall back to defaults on error)
            let settings_service = match SettingsService::load() {
                Ok(s) => s,
                Err(e) => {
                    log::error!("Failed to load settings: {}. Using defaults.", e);
                    SettingsService::load_defaults()
                }
            };

            let vault_path = settings_service.vault_path();
            let data_path = settings_service.data_path();

            log::info!("Vault path: {:?}", vault_path);
            log::info!("Data path: {:?}", data_path);

            // Create directories if they don't exist
            if let Err(e) = std::fs::create_dir_all(&vault_path) {
                log::error!(
                    "Failed to create vault directory {}: {}",
                    vault_path.display(),
                    e
                );
            }
            if let Err(e) = std::fs::create_dir_all(&data_path) {
                log::error!(
                    "Failed to create data directory {}: {}",
                    data_path.display(),
                    e
                );
            }

            // Initialize services
            let knowledge_store = KnowledgeStore::new(vault_path.clone(), data_path.clone());
            let graph_index = GraphIndex::new();
            let search_service = open_index(
                "search index",
                &data_path.join("search_index"),
                || SearchService::new(data_path.clone()),
                || SearchService::new_readonly(data_path.clone()),
            );
            // Initialize chunk index (parallel to search index)
            let chunk_index = open_index(
                "chunk index",
                &data_path.join("chunk_index"),
                || ChunkIndex::new(data_path.clone()),
                || ChunkIndex::new_readonly(data_path.clone()),
            );

            let canvas_store = CanvasStore::new(data_path.join("canvas"));
            let twin_store = TwinStore::new(settings_service.get().effective_twin_data_path());

            // Get OpenRouter API key from settings, fall back to environment
            let api_key = settings_service
                .openrouter_api_key()
                .map(|s| s.to_string())
                .or_else(|| std::env::var("OPENROUTER_API_KEY").ok())
                .unwrap_or_default();
            let openrouter = OpenRouterService::new(api_key);
            let ollama = OllamaService::new(settings_service.get().ollama_base_url.clone());

            // Initialize retrieval service
            let retrieval_service = RetrievalService::new(data_path.clone());
            let link_discovery = LinkDiscoveryService::new(data_path.clone());

            // Initialize feedback service using runtime environment only.
            // Release builds must not embed repository credentials.
            let feedback_service = FeedbackService::new(data_path.join("feedback"));
            let boot_state = Arc::new(RwLock::new(BootStatus::default()));

            // Create app state
            let state = AppState {
                knowledge_store: Arc::new(RwLock::new(knowledge_store)),
                graph_index: Arc::new(RwLock::new(graph_index)),
                search_service: Arc::new(RwLock::new(search_service)),
                canvas_store: Arc::new(RwLock::new(canvas_store)),
                openrouter: Arc::new(RwLock::new(openrouter)),
                ollama: Arc::new(RwLock::new(ollama)),
                feedback_service: Arc::new(RwLock::new(feedback_service)),
                settings_service: Arc::new(RwLock::new(settings_service)),
                retrieval_service: Arc::new(RwLock::new(retrieval_service)),
                chunk_index: Arc::new(RwLock::new(chunk_index)),
                link_discovery: Arc::new(RwLock::new(link_discovery)),
                twin_store: Arc::new(RwLock::new(twin_store)),
                boot_state,
                topic_hub_sync: Arc::new(commands::TopicHubSyncControl::new()),
            };

            app.manage(state);

            let app_handle = app.handle().clone();
            let state = app.state::<AppState>().inner().clone();
            tauri::async_runtime::spawn(async move {
                match warm_start_services(app_handle.clone(), state.clone()).await {
                    Ok(()) => {
                        start_link_discovery_worker(state.clone());
                    }
                    Err(error) => {
                        publish_boot_status(
                            &app_handle,
                            &state,
                            BootStatus::failed("failed", "Startup failed", error),
                        )
                        .await;
                    }
                }
            });

            // Tauri v1's built-in updater dialog is gone in v2: check once at startup
            // and ask before installing. Release builds only.
            if !cfg!(debug_assertions) {
                let update_handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(error) = check_for_update(update_handle).await {
                        log::warn!("Update check failed: {}", error);
                    }
                });
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::boot::get_boot_status,
            // Note commands
            commands::notes::list_notes,
            commands::notes::get_note,
            commands::notes::create_note,
            commands::notes::update_note,
            commands::notes::delete_note,
            // Search commands
            commands::search::search_notes,
            commands::search::find_similar,
            commands::search::reindex,
            // Graph commands
            commands::graph::get_backlinks,
            commands::graph::get_outgoing,
            commands::graph::get_neighbors,
            commands::graph::get_unlinked,
            commands::graph::get_full_graph,
            commands::graph::rebuild_graph,
            // Canvas commands
            commands::canvas::list_sessions,
            commands::canvas::get_session,
            commands::canvas::create_session,
            commands::canvas::update_session,
            commands::canvas::delete_session,
            commands::canvas::get_available_models,
            commands::canvas::send_prompt,
            commands::canvas::update_tile_position,
            commands::canvas::delete_tile,
            commands::canvas::delete_response,
            commands::canvas::update_viewport,
            commands::canvas::update_llm_node_position,
            commands::canvas::auto_arrange,
            commands::canvas::export_to_note,
            commands::canvas::start_debate,
            commands::canvas::continue_debate,
            commands::canvas::record_debate_verdict,
            commands::canvas::add_models_to_tile,
            commands::canvas::regenerate_response,
            // Twin collector commands
            commands::twin::list_user_records,
            commands::twin::get_user_record,
            commands::twin::create_user_record,
            commands::twin::update_user_record,
            commands::twin::get_session_trace,
            commands::twin::run_twin_inference,
            commands::twin::get_twin_review,
            commands::twin::resolve_user_record_evidence,
            commands::twin::set_user_record_promotion,
            commands::twin::record_canvas_feedback,
            commands::twin::export_twin_data,
            commands::twin::list_decision_episodes,
            commands::twin::update_decision_outcome,
            commands::twin::get_decision_mirror_config,
            commands::twin::update_decision_mirror_config,
            commands::twin::reset_decision_mirror_config,
            commands::twin::list_memory_digest,
            commands::twin::review_memory_digest_item,
            commands::twin::list_constitution_items,
            commands::twin::create_constitution_item,
            commands::twin::update_constitution_item,
            commands::twin::review_constitution_item,
            commands::twin::list_action_gaps,
            commands::twin::review_action_gap,
            commands::twin::get_constitution_setup,
            commands::twin::save_constitution_setup,
            commands::twin::run_constitution_inference,
            // Feedback commands
            commands::feedback::submit_feedback,
            commands::feedback::preview_feedback,
            commands::feedback::get_system_info,
            commands::feedback::feedback_status,
            commands::feedback::get_pending_feedback,
            commands::feedback::retry_pending_feedback,
            commands::feedback::clear_pending_feedback,
            // Settings commands
            commands::settings::get_settings,
            commands::settings::get_settings_status,
            commands::settings::update_settings,
            commands::settings::complete_setup,
            commands::settings::pick_vault_folder,
            commands::settings::validate_openrouter_key,
            commands::settings::get_openrouter_status,
            commands::settings::get_ollama_status,
            commands::settings::list_ollama_models,
            // Distill commands
            commands::distill::distill_note,
            commands::distill::normalize_tags,
            // MCP commands
            commands::mcp::get_mcp_status,
            commands::mcp::get_mcp_config_snippet,
            // Zettelkasten commands
            commands::zettelkasten::apply_links,
            commands::zettelkasten::list_link_suggestion_queue,
            commands::zettelkasten::dismiss_link_suggestion,
            commands::zettelkasten::get_link_discovery_status,
            // Import commands
            commands::import::preview_import,
            commands::import::apply_import,
            commands::import::get_supported_formats,
            // Retrieval commands
            commands::retrieval::retrieve_relevant,
            commands::retrieval::recall_relevant,
            commands::retrieval::find_contradictions,
            commands::retrieval::get_retrieval_config,
            commands::retrieval::update_retrieval_config,
        ])
        .build(tauri::generate_context!())
        .unwrap_or_else(|e| {
            log::error!("Error while building tauri application: {}", e);
            std::process::exit(1);
        })
        .run(|app, event| {
            flush_topic_hubs_on_exit(app, event);
        });
}

/// A debounced topic-hub sync that has not started yet is lost if the process
/// exits first. `ExitRequested` is the last point where the async runtime can
/// still finish that sync before the window closes.
fn flush_topic_hubs_on_exit(app: &tauri::AppHandle, event: tauri::RunEvent) {
    let tauri::RunEvent::ExitRequested { api, code, .. } = event else {
        return;
    };
    static FLUSH_ON_EXIT_STARTED: AtomicBool = AtomicBool::new(false);
    if FLUSH_ON_EXIT_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    api.prevent_exit();
    let exit_code = code.unwrap_or(0);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>().inner().clone();
        commands::flush_topic_hub_sync(&state).await;
        app.exit(exit_code);
    });
}

/// Checks the update endpoint, asks the user, then installs and restarts.
async fn check_for_update(app: tauri::AppHandle) -> Result<(), String> {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
    use tauri_plugin_updater::UpdaterExt;

    let updater = app.updater().map_err(|error| error.to_string())?;
    let Some(update) = updater.check().await.map_err(|error| error.to_string())? else {
        return Ok(());
    };

    let (answer_tx, answer_rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .message(format!(
            "Grafyn {} is available. Install it now? Grafyn will restart.",
            update.version
        ))
        .title("Update available")
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Install".to_string(),
            "Later".to_string(),
        ))
        .show(move |install| {
            let _ = answer_tx.send(install);
        });
    if !answer_rx.await.unwrap_or(false) {
        return Ok(());
    }

    update
        .download_and_install(|_, _| {}, || {})
        .await
        .map_err(|error| error.to_string())?;
    app.restart();
}

async fn warm_start_services(app_handle: tauri::AppHandle, state: AppState) -> Result<(), String> {
    let boot_started = Instant::now();

    publish_boot_phase(
        &app_handle,
        &state,
        &boot_started,
        BootStatus::new("opening_store", "Loading notes from your vault"),
    )
    .await;

    let full_notes = crate::commands::sync_topic_hubs(&state).await?;

    publish_boot_phase(
        &app_handle,
        &state,
        &boot_started,
        BootStatus::new("building_graph", "Building graph from your notes"),
    )
    .await;

    {
        let mut graph = state.graph_index.write().await;
        graph.build_from_notes(&full_notes);
    }

    publish_boot_phase(
        &app_handle,
        &state,
        &boot_started,
        BootStatus::new("building_search_index", "Building search index"),
    )
    .await;

    {
        let mut search = state.search_service.write().await;
        search.reindex_all(&full_notes).map_err(|e| e.to_string())?;
    }

    publish_boot_phase(
        &app_handle,
        &state,
        &boot_started,
        BootStatus::new("building_chunk_index", "Building chunk index"),
    )
    .await;

    {
        let mut chunks = state.chunk_index.write().await;
        if let Err(e) = chunks.reindex_all(&full_notes) {
            log::error!("Failed to build chunk index: {}", e);
        }
    }

    publish_boot_phase(
        &app_handle,
        &state,
        &boot_started,
        BootStatus::ready("Grafyn is ready"),
    )
    .await;

    Ok(())
}

async fn publish_boot_phase(
    app_handle: &tauri::AppHandle,
    state: &AppState,
    boot_started: &Instant,
    status: BootStatus,
) {
    log::info!(
        "Boot phase '{}' at {:.2?}: {}",
        status.phase,
        boot_started.elapsed(),
        status.message
    );
    publish_boot_status(app_handle, state, status).await;
}

async fn update_boot_state(boot_state: &Arc<RwLock<BootStatus>>, status: &BootStatus) {
    let mut current = boot_state.write().await;
    *current = status.clone();
}

async fn publish_boot_status(app_handle: &tauri::AppHandle, state: &AppState, status: BootStatus) {
    update_boot_state(&state.boot_state, &status).await;

    let _ = app_handle.emit("boot-status", status);
}

fn start_link_discovery_worker(state: AppState) {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(12)).await;

            let settings = {
                let settings = state.settings_service.read().await;
                settings.get().clone()
            };

            let job = {
                let mut discovery = state.link_discovery.write().await;
                discovery.next_background_job(&settings)
            };

            let Some(job) = job else {
                continue;
            };

            let result = services::link_discovery::discover_for_note(
                &state,
                &job.note_id,
                job.mode,
                10,
                false,
            )
            .await;

            let mut discovery = state.link_discovery.write().await;
            match result {
                Ok(_) => discovery.complete_background_job(&job.note_id, None),
                Err(error) => {
                    log::warn!(
                        "Background link discovery failed for '{}' ({}): {}",
                        job.note_id,
                        job.priority,
                        error
                    );
                    discovery.complete_background_job(&job.note_id, Some("stale"));
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn update_boot_state_replaces_existing_status() {
        let boot_state = Arc::new(RwLock::new(BootStatus::default()));
        let next = BootStatus::new("building_search_index", "Building search index");

        update_boot_state(&boot_state, &next).await;

        assert_eq!(*boot_state.read().await, next);
    }
}
