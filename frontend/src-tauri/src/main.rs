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
    markdown_migration::MarkdownMigrationService,
    memory::MemoryService,
    ollama::OllamaService,
    openrouter::OpenRouterService,
    priority::PriorityScoringService,
    perspective_history::PerspectiveHistory,
    retrieval::RetrievalService,
    search::{is_writer_lock_busy, SearchService},
    settings::SettingsService,
    twin::TwinStore,
    vault_optimizer::{OptimizerTick, VaultOptimizerService},
};
use std::sync::Arc;
use std::time::Instant;
use tauri::Manager;
use tokio::sync::RwLock;

/// Application state holding all services
#[derive(Clone)]
pub struct AppState {
    pub knowledge_store: Arc<RwLock<KnowledgeStore>>,
    pub graph_index: Arc<RwLock<GraphIndex>>,
    pub perspective_history: Arc<RwLock<PerspectiveHistory>>,
    pub search_service: Arc<RwLock<SearchService>>,
    pub canvas_store: Arc<RwLock<CanvasStore>>,
    pub openrouter: Arc<RwLock<OpenRouterService>>,
    pub ollama: Arc<RwLock<OllamaService>>,
    pub feedback_service: Arc<RwLock<FeedbackService>>,
    pub settings_service: Arc<RwLock<SettingsService>>,
    pub priority_service: Arc<RwLock<PriorityScoringService>>,
    pub retrieval_service: Arc<RwLock<RetrievalService>>,
    pub chunk_index: Arc<RwLock<ChunkIndex>>,
    pub link_discovery: Arc<RwLock<LinkDiscoveryService>>,
    pub markdown_migration: Arc<RwLock<MarkdownMigrationService>>,
    pub vault_optimizer: Arc<RwLock<VaultOptimizerService>>,
    pub twin_store: Arc<RwLock<TwinStore>>,
    /// MemoryService is stateless — no lock needed, just Arc for shared ownership
    pub memory_service: Arc<MemoryService>,
    pub boot_state: Arc<RwLock<BootStatus>>,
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
            let perspective_history = PerspectiveHistory::new(data_path.join("perspectives").join("states"));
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

            // Initialize priority scoring service
            let priority_service = PriorityScoringService::new(data_path.clone());

            // Initialize retrieval service
            let retrieval_service = RetrievalService::new(data_path.clone());
            let link_discovery = LinkDiscoveryService::new(data_path.clone());
            let markdown_migration = MarkdownMigrationService::new(data_path.clone());
            let vault_optimizer = VaultOptimizerService::new(data_path.clone());

            // Initialize feedback service using runtime environment only.
            // Release builds must not embed repository credentials.
            let feedback_service = FeedbackService::new(data_path.join("feedback"));
            let boot_state = Arc::new(RwLock::new(BootStatus::default()));

            // Create app state (MemoryService is stateless — no RwLock needed)
            let state = AppState {
                knowledge_store: Arc::new(RwLock::new(knowledge_store)),
                graph_index: Arc::new(RwLock::new(graph_index)),
                perspective_history: Arc::new(RwLock::new(perspective_history)),
                search_service: Arc::new(RwLock::new(search_service)),
                canvas_store: Arc::new(RwLock::new(canvas_store)),
                openrouter: Arc::new(RwLock::new(openrouter)),
                ollama: Arc::new(RwLock::new(ollama)),
                feedback_service: Arc::new(RwLock::new(feedback_service)),
                settings_service: Arc::new(RwLock::new(settings_service)),
                priority_service: Arc::new(RwLock::new(priority_service)),
                retrieval_service: Arc::new(RwLock::new(retrieval_service)),
                chunk_index: Arc::new(RwLock::new(chunk_index)),
                link_discovery: Arc::new(RwLock::new(link_discovery)),
                markdown_migration: Arc::new(RwLock::new(markdown_migration)),
                vault_optimizer: Arc::new(RwLock::new(vault_optimizer)),
                twin_store: Arc::new(RwLock::new(twin_store)),
                memory_service: Arc::new(MemoryService::new()),
                boot_state,
            };

            app.manage(state);

            let app_handle = app.handle();
            let state = app.state::<AppState>().inner().clone();
            tauri::async_runtime::spawn(async move {
                match warm_start_services(app_handle.clone(), state.clone()).await {
                    Ok(()) => {
                        start_link_discovery_worker(state.clone());
                        start_vault_optimizer_worker(state.clone());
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
            commands::graph::list_perspective_states,
            commands::graph::record_perspective_state,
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
            // Migration + optimizer commands
            commands::migration::preview_markdown_migration,
            commands::migration::apply_markdown_migration,
            commands::migration::get_markdown_migration_status,
            commands::migration::rollback_markdown_migration,
            commands::migration::get_vault_optimizer_status,
            commands::migration::update_vault_optimizer_settings,
            commands::migration::list_vault_optimizer_decisions,
            commands::migration::get_vault_optimizer_inbox,
            commands::migration::rollback_vault_optimizer_change,
            // Distill commands
            commands::distill::distill_note,
            commands::distill::normalize_tags,
            // MCP commands
            commands::mcp::get_mcp_status,
            commands::mcp::get_mcp_config_snippet,
            // Memory commands
            commands::memory::recall_relevant,
            commands::memory::find_contradictions,
            commands::memory::extract_claims,
            // Priority commands
            commands::priority::get_priority_settings,
            commands::priority::update_priority_settings,
            commands::priority::reset_priority_settings,
            // Zettelkasten commands
            commands::zettelkasten::discover_links,
            commands::zettelkasten::apply_links,
            commands::zettelkasten::create_link,
            commands::zettelkasten::get_link_types,
            commands::zettelkasten::list_link_suggestion_queue,
            commands::zettelkasten::dismiss_link_suggestion,
            commands::zettelkasten::get_link_discovery_status,
            // Import commands
            commands::import::preview_import,
            commands::import::apply_import,
            commands::import::get_supported_formats,
            // Retrieval commands
            commands::retrieval::retrieve_relevant,
            commands::retrieval::get_retrieval_config,
            commands::retrieval::update_retrieval_config,
        ])
        .run(tauri::generate_context!())
        .unwrap_or_else(|e| {
            log::error!("Error while running tauri application: {}", e);
            std::process::exit(1);
        });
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

    {
        let migration = state.markdown_migration.read().await;
        let mut store = state.knowledge_store.write().await;
        migration
            .backfill_legacy_grafyn_notes(&mut store)
            .map_err(|error| error.to_string())?;
    }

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

    {
        let mut optimizer = state.vault_optimizer.write().await;
        optimizer.bootstrap(&full_notes);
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

    let _ = app_handle.emit_all("boot-status", status);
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

fn start_vault_optimizer_worker(state: AppState) {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;

            let settings = {
                let settings = state.settings_service.read().await;
                settings.get().clone()
            };

            // Lock order: knowledge_store before vault_optimizer (see
            // commands/mod.rs doc comment). `prepare_next` only needs *read*
            // access to the vault — it resolves the sidecar_first write path
            // (and every no-op/error/cap-deferred case) entirely under a read
            // lock, so LLM/network work (once added) and disk I/O here never
            // block other note/search/canvas commands that need
            // `knowledge_store.write()`.
            let tick = {
                let store = state.knowledge_store.read().await;
                let mut optimizer = state.vault_optimizer.write().await;
                optimizer.prepare_next(&store, &settings)
            };

            // Whichever branch below reindexes a note, it does so only AFTER
            // the block that produced `applied_note_id` has ended and its
            // `knowledge_store`/`vault_optimizer` guards have dropped —
            // `commit_note_index_refresh` reacquires `knowledge_store` itself
            // (see its doc comment in `commands/mod.rs` for why this can't
            // just be a call to `commit_note_write`).
            let applied_note_id = match tick {
                Ok(OptimizerTick::Idle) => None,
                Ok(OptimizerTick::Applied(note_id)) => Some(note_id),
                Ok(OptimizerTick::Pending(pending)) => {
                    // Only non-`sidecar_first` edit modes reach here, and only
                    // for the narrow `update_note` write itself — acquire the
                    // write lock just for this, in the same canonical order.
                    let result = {
                        let mut store = state.knowledge_store.write().await;
                        let mut optimizer = state.vault_optimizer.write().await;
                        optimizer.apply_pending(&mut store, *pending)
                    };
                    match result {
                        Ok(applied_note_id) => applied_note_id,
                        Err(error) => {
                            log::warn!("Background vault optimizer failed to apply: {}", error);
                            None
                        }
                    }
                }
                Err(error) => {
                    log::warn!("Background vault optimizer failed to prepare: {}", error);
                    None
                }
            };

            if let Some(note_id) = applied_note_id {
                if let Err(error) =
                    crate::commands::commit_note_index_refresh(&state, &note_id).await
                {
                    log::warn!(
                        "Background vault optimizer failed to reindex note '{}': {}",
                        note_id,
                        error
                    );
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
