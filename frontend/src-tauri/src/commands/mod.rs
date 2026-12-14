pub mod boot;
pub mod canvas;
pub mod distill;
pub mod feedback;
pub mod graph;
pub mod import;
pub mod mcp;
pub mod notes;
pub mod retrieval;
pub mod search;
pub mod settings;
pub mod twin;
pub mod zettelkasten;

use crate::models::note::Note;
use crate::services::index_commit;
use crate::services::retrieval::RetrievalResult;
use crate::AppState;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tokio::sync::Notify;

/// Shared retrieval helper — acquires the 3 retrieval-pipeline read locks, calls
/// `retrieval.retrieve()`, and releases all locks before returning. Used by
/// `retrieve_relevant`, `recall_relevant`, and the canvas context resolvers to
/// avoid duplicating the same lock sequence in each caller.
pub(crate) async fn run_retrieval(
    state: &AppState,
    query: &str,
    limit: usize,
    context_ids: &[String],
) -> Result<Vec<RetrievalResult>, String> {
    let search = state.search_service.read().await;
    let graph = state.graph_index.read().await;
    let retrieval = state.retrieval_service.read().await;
    retrieval.retrieve(&search, &graph, query, limit, context_ids)
}

pub(crate) async fn sync_chunk_index_for_note(state: &AppState, note: &Note) {
    sync_chunk_index_for_notes(state, std::slice::from_ref(note)).await;
}

pub(crate) async fn sync_chunk_index_for_notes(state: &AppState, notes: &[Note]) {
    if notes.is_empty() {
        return;
    }

    let mut chunks = state.chunk_index.write().await;
    for note in notes {
        if let Err(error) = chunks.index_note_chunks(note) {
            log::error!("Failed to index chunks for note '{}': {}", note.id, error);
        }
    }
    if let Err(error) = chunks.commit() {
        log::error!("Failed to commit chunk index: {}", error);
    }
}

pub(crate) async fn remove_note_chunks_from_index(state: &AppState, note_id: &str) {
    let mut chunks = state.chunk_index.write().await;
    if let Err(error) = chunks.remove_note_chunks(note_id) {
        log::error!("Failed to remove chunks for note '{}': {}", note_id, error);
    }
    if let Err(error) = chunks.commit() {
        log::error!("Failed to commit chunk index: {}", error);
    }
}

pub(crate) async fn remove_link_discovery_note(state: &AppState, note_id: &str) {
    let mut discovery = state.link_discovery.write().await;
    discovery.remove_note(note_id);
}

fn topic_hub_epoch_is_current(state: &AppState, epoch: u64) -> bool {
    state.topic_hub_sync.generation.load(Ordering::SeqCst) == epoch
}

pub(crate) async fn sync_topic_hubs(state: &AppState) -> Result<Vec<Note>, String> {
    // A foreground sync supersedes any deferred snapshot that has not applied yet.
    let epoch = state
        .topic_hub_sync
        .generation
        .fetch_add(1, Ordering::SeqCst)
        + 1;
    apply_topic_hub_sync(state, epoch).await
}

async fn apply_topic_hub_sync(state: &AppState, epoch: u64) -> Result<Vec<Note>, String> {
    let sync_result = {
        let mut store = state.knowledge_store.write().await;
        crate::services::topic_hub::sync_topic_hubs(&mut store)
            .map_err(|error| error.to_string())?
    };

    let changed_ids = sync_result
        .changed_note_ids
        .iter()
        .cloned()
        .collect::<HashSet<_>>();
    let changed_notes = sync_result
        .all_notes
        .iter()
        .filter(|note| changed_ids.contains(&note.id))
        .cloned()
        .collect::<Vec<_>>();

    if topic_hub_epoch_is_current(state, epoch) {
        for removed_note_id in &sync_result.removed_note_ids {
            if !topic_hub_epoch_is_current(state, epoch) {
                break;
            }
            remove_note_chunks_from_index(state, removed_note_id).await;
            remove_link_discovery_note(state, removed_note_id).await;

            let mut search = state.search_service.write().await;
            if !topic_hub_epoch_is_current(state, epoch) {
                break;
            }
            if let Err(error) = index_commit::remove_note_for_search(&mut search, removed_note_id) {
                log::error!(
                    "Failed to remove topic-hub note '{}' from search index: {}",
                    removed_note_id,
                    error
                );
            }
            if let Err(error) = index_commit::commit_search(&mut search) {
                log::error!(
                    "Failed to commit search index after topic-hub removal: {}",
                    error
                );
            }
        }
    }

    if !changed_notes.is_empty() && topic_hub_epoch_is_current(state, epoch) {
        {
            let mut search = state.search_service.write().await;
            if topic_hub_epoch_is_current(state, epoch) {
                for note in &changed_notes {
                    if let Err(error) = index_commit::index_note_for_search(&mut search, note) {
                        log::error!("Failed to index topic-hub note '{}': {}", note.id, error);
                    }
                }
                if let Err(error) = index_commit::commit_search(&mut search) {
                    log::error!("Failed to commit search index after topic sync: {}", error);
                }
            }
        }

        {
            let mut chunks = state.chunk_index.write().await;
            if topic_hub_epoch_is_current(state, epoch) {
                for note in &changed_notes {
                    if let Err(error) = chunks.index_note_chunks(note) {
                        log::error!("Failed to index chunks for note '{}': {}", note.id, error);
                    }
                }
                if let Err(error) = chunks.commit() {
                    log::error!("Failed to commit chunk index: {}", error);
                }
            }
        }
    }

    // The snapshot in `sync_result` was taken under the store lock above, then
    // that lock was released. Tests can hold the older sync here so a newer one
    // runs to completion before this snapshot is written into the graph.
    #[cfg(test)]
    if state
        .topic_hub_sync
        .apply_gate_armed
        .swap(false, Ordering::SeqCst)
    {
        let release = state.topic_hub_sync.apply_gate_release.notified();
        tokio::pin!(release);
        state
            .topic_hub_sync
            .apply_gate_reached
            .store(true, Ordering::SeqCst);
        release.await;
    }

    let applied = {
        let mut graph = state.graph_index.write().await;
        if topic_hub_epoch_is_current(state, epoch) {
            graph.sync_notes(&sync_result.all_notes);
            true
        } else {
            false
        }
    };
    if !applied {
        log::debug!("Dropped stale topic hub snapshot {epoch}; a newer sync owns the graph");
        let store = state.knowledge_store.read().await;
        return Ok(store.cached_full_notes());
    }

    // Cheap for unchanged notes (content-hash skip). Held with the discovery
    // lock so a newer snapshot cannot be overwritten by this one.
    {
        let mut discovery = state.link_discovery.write().await;
        if topic_hub_epoch_is_current(state, epoch) {
            discovery.bootstrap(&sync_result.all_notes);
        }
    }

    Ok(sync_result.all_notes)
}

pub(crate) async fn rebuild_all_indexes(state: &AppState) -> Result<Vec<Note>, String> {
    let notes = sync_topic_hubs(state).await?;

    {
        let mut search = state.search_service.write().await;
        search
            .reindex_all(&notes)
            .map_err(|error| error.to_string())?;
    }

    {
        let mut graph = state.graph_index.write().await;
        graph.build_from_notes(&notes);
    }

    {
        let mut chunks = state.chunk_index.write().await;
        if let Err(error) = chunks.reindex_all(&notes) {
            log::error!("Failed to rebuild chunk index: {}", error);
        }
    }

    Ok(notes)
}

/// Single chokepoint for "a note was just created or edited on disk and needs to
/// become visible everywhere else": the search index, the chunk index, topic hubs
/// (which also rebuilds the graph + link-discovery bootstrap).
///
/// Before this helper existed, five call sites (`notes::create_note`,
/// `notes::update_note`, `zettelkasten::apply_links`, the old `create_link`,
/// plus ad-hoc copies in `canvas::export_to_note`, `import.rs`, `distill.rs`)
/// each hand-rolled a subset of this sequence. `notes.rs` and `zettelkasten.rs`
/// called only `sync_topic_hubs` — but
/// `sync_topic_hubs` only reindexes notes whose *hub* metadata changed, so a
/// plain content edit was never reindexed into search or chunks until the next
/// full rebuild (app restart). This was the reindex regression. The other three
/// sites got search+chunk indexing right but never synced topic hubs.
///
/// `reason` labels the write in debug logs (e.g. `"note_created"`,
/// `"links_applied"`).
///
/// Returns the full up-to-date note list from `sync_topic_hubs` (the same
/// value `sync_topic_hubs` itself returns) so callers that need it — e.g.
/// `distill::distill_note`, which builds hub-update summaries from it — don't
/// have to call `sync_topic_hubs` a second time. Callers that don't need it
/// simply discard the return value.
///
/// Error handling: search/chunk indexing failures are logged and do not abort
/// the call, matching what all the previously-correct call sites already did —
/// the note is already durably written to disk by the time this runs, so
/// losing that fact over an index hiccup would be worse than a temporarily
/// stale index (which self-heals on the next `rebuild_all_indexes`).
/// `sync_topic_hubs` failures do propagate, matching the pre-existing behavior
/// of `notes::create_note` / `notes::update_note` / the zettelkasten commands.
pub(crate) async fn commit_note_write(
    state: &AppState,
    note_id: &str,
    reason: &str,
) -> Result<Vec<Note>, String> {
    commit_note_writes(state, std::slice::from_ref(&note_id.to_string()), reason).await
}

/// Batch form of [`commit_note_write`] — indexes every note individually but
/// runs the (expensive, full-vault) `sync_topic_hubs` pass only once. Used by
/// call sites that write several notes in one command (conversation/document
/// import, zettelkasten's bidirectional link updates, distillation) so the
/// cost doesn't scale with the number of notes touched.
///
/// `sync_topic_hubs` always runs, even if `note_ids` is empty — callers such
/// as `distill_note` rely on getting the full post-sync note list back
/// regardless of whether this particular call touched any notes.
pub(crate) async fn commit_note_writes(
    state: &AppState,
    note_ids: &[String],
    reason: &str,
) -> Result<Vec<Note>, String> {
    log::debug!(
        "commit_note_writes ({}): {} note(s)",
        reason,
        note_ids.len()
    );
    let mut notes = Vec::with_capacity(note_ids.len());
    {
        let store = state.knowledge_store.read().await;
        for note_id in note_ids {
            match store.get_note(note_id) {
                Ok(note) => notes.push(note),
                Err(error) => {
                    log::error!(
                        "commit_note_write: note '{}' could not be read for indexing: {}",
                        note_id,
                        error
                    );
                }
            }
        }
    }

    if !notes.is_empty() {
        let mut search = state.search_service.write().await;
        for note in &notes {
            if let Err(error) = index_commit::index_note_for_search(&mut search, note) {
                log::error!("Failed to index note '{}': {}", note.id, error);
            }
        }
        if let Err(error) = index_commit::commit_search(&mut search) {
            log::error!(
                "Failed to commit search index after note write(s): {}",
                error
            );
        }
    }

    sync_chunk_index_for_notes(state, &notes).await;
    sync_topic_hubs(state).await
}

/// Debounce window for the background topic-hub sync scheduled by interactive saves.
const TOPIC_HUB_SYNC_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(750);

/// Per-app debounce state for [`schedule_topic_hub_sync`]. Kept on [`AppState`]
/// so two vaults (or two tests) cannot cancel each other's sync.
pub(crate) struct TopicHubSyncControl {
    /// Bumped by every scheduled hub sync and by every foreground
    /// [`sync_topic_hubs`]. A deferred snapshot may be applied only while this
    /// still matches the generation captured when that sync was scheduled.
    generation: AtomicU64,
    /// Scheduled tasks that have not finished waiting or syncing.
    pending: AtomicU64,
    /// Set by [`flush_topic_hub_sync`] so a task that has not armed its waiter
    /// yet still skips the debounce.
    flush_requested: AtomicBool,
    flush: Notify,
    settled: Notify,
    /// How many scheduled syncs passed the debounce check and called into the
    /// hub sync. Tests use this to see coalescing without sleeping on a clock.
    #[cfg(test)]
    applies: AtomicU64,
    /// One-shot pause after the vault snapshot and before `graph.sync_notes`.
    /// Tests arm it so an older sync can be held while a newer one finishes.
    #[cfg(test)]
    apply_gate_armed: AtomicBool,
    #[cfg(test)]
    apply_gate_reached: AtomicBool,
    #[cfg(test)]
    apply_gate_release: Notify,
}

impl TopicHubSyncControl {
    pub(crate) fn new() -> Self {
        Self {
            generation: AtomicU64::new(0),
            pending: AtomicU64::new(0),
            flush_requested: AtomicBool::new(false),
            flush: Notify::new(),
            settled: Notify::new(),
            #[cfg(test)]
            applies: AtomicU64::new(0),
            #[cfg(test)]
            apply_gate_armed: AtomicBool::new(false),
            #[cfg(test)]
            apply_gate_reached: AtomicBool::new(false),
            #[cfg(test)]
            apply_gate_release: Notify::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn applies(&self) -> u64 {
        self.applies.load(Ordering::SeqCst)
    }

    #[cfg(test)]
    pub(crate) fn arm_apply_gate(&self) {
        self.apply_gate_reached.store(false, Ordering::SeqCst);
        self.apply_gate_armed.store(true, Ordering::SeqCst);
    }

    #[cfg(test)]
    pub(crate) fn apply_gate_reached(&self) -> bool {
        self.apply_gate_reached.load(Ordering::SeqCst)
    }

    #[cfg(test)]
    pub(crate) fn release_apply_gate(&self) {
        self.apply_gate_release.notify_waiters();
    }
}

/// Interactive form of [`commit_note_write`] for the editor's save path. The note is
/// indexed into search, chunks, the link graph and link discovery before this returns,
/// so it is searchable and linkable immediately. The full-vault topic-hub sync (which
/// only rewrites hub notes and hub-membership properties, never fields the editor
/// sends) runs in a debounced background task instead of on every keystroke-save:
/// at 5,000 notes it costs ~300 ms with the store's write lock held.
pub(crate) async fn commit_note_write_deferred(
    state: &AppState,
    note_id: &str,
    _reason: &str,
) -> Result<(), String> {
    let note = {
        let store = state.knowledge_store.read().await;
        store.get_note(note_id).map_err(|error| error.to_string())?
    };

    {
        let mut search = state.search_service.write().await;
        if let Err(error) = index_commit::index_note_for_search(&mut search, &note) {
            log::error!("Failed to index note '{}': {}", note.id, error);
        }
        if let Err(error) = index_commit::commit_search(&mut search) {
            log::error!("Failed to commit search index after note write: {}", error);
        }
    }
    sync_chunk_index_for_note(state, &note).await;
    state.graph_index.write().await.update_note(&note);
    state.link_discovery.write().await.sync_note(&note);

    schedule_topic_hub_sync(state);
    Ok(())
}

/// Decrements the pending count when a scheduled task ends, including on panic,
/// so [`flush_topic_hub_sync`] cannot wait on a task that will never report in.
struct FinishPendingHubSync {
    state: AppState,
}

impl Drop for FinishPendingHubSync {
    fn drop(&mut self) {
        if self
            .state
            .topic_hub_sync
            .pending
            .fetch_sub(1, Ordering::SeqCst)
            == 1
        {
            self.state.topic_hub_sync.settled.notify_waiters();
        }
    }
}

/// Runs [`apply_topic_hub_sync`] in the background after [`TOPIC_HUB_SYNC_DEBOUNCE`],
/// coalescing bursts of calls into one sync.
pub(crate) fn schedule_topic_hub_sync(state: &AppState) {
    let generation = state
        .topic_hub_sync
        .generation
        .fetch_add(1, Ordering::SeqCst)
        + 1;
    state.topic_hub_sync.pending.fetch_add(1, Ordering::SeqCst);
    let state = state.clone();
    tokio::spawn(async move {
        let _finish = FinishPendingHubSync {
            state: state.clone(),
        };
        // Arm the waiter before reading the flag so a flush that arrives in
        // between cannot be missed (`notify_waiters` does not store a permit).
        let flush = state.topic_hub_sync.flush.notified();
        tokio::pin!(flush);
        flush.as_mut().enable();
        if !state.topic_hub_sync.flush_requested.load(Ordering::SeqCst) {
            tokio::select! {
                _ = tokio::time::sleep(TOPIC_HUB_SYNC_DEBOUNCE) => {}
                _ = &mut flush => {}
            }
        }
        if topic_hub_epoch_is_current(&state, generation) {
            #[cfg(test)]
            state.topic_hub_sync.applies.fetch_add(1, Ordering::SeqCst);
            if let Err(error) = apply_topic_hub_sync(&state, generation).await {
                log::error!("Background topic hub sync failed: {}", error);
            }
        }
    });
}

/// Runs a topic-hub sync that is still inside [`TOPIC_HUB_SYNC_DEBOUNCE`].
/// Called when the app is exiting so a pending sync is not dropped with the runtime.
pub(crate) async fn flush_topic_hub_sync(state: &AppState) {
    loop {
        if state.topic_hub_sync.pending.load(Ordering::SeqCst) == 0 {
            state
                .topic_hub_sync
                .flush_requested
                .store(false, Ordering::SeqCst);
            if state.topic_hub_sync.pending.load(Ordering::SeqCst) == 0 {
                return;
            }
            continue;
        }
        state
            .topic_hub_sync
            .flush_requested
            .store(true, Ordering::SeqCst);
        state.topic_hub_sync.flush.notify_waiters();
        let settled = state.topic_hub_sync.settled.notified();
        tokio::pin!(settled);
        settled.as_mut().enable();
        if state.topic_hub_sync.pending.load(Ordering::SeqCst) == 0 {
            continue;
        }
        settled.await;
    }
}

/// Single chokepoint for "a note was just deleted from the vault and needs
/// to disappear everywhere else": the search index, the chunk index, link
/// discovery, and topic hubs (which also rebuilds the graph). Symmetric counterpart to [`commit_note_write`]/
/// [`commit_note_writes`] — those handle "a note was created or edited and
/// needs to become visible"; this handles the opposite direction.
///
/// Callers must have already removed the note from the vault itself (e.g.
/// via `KnowledgeStore::delete_note`) before calling this — it only cleans
/// up the derived indexes/queues, it does not touch the vault.
///
/// `reason` labels the delete in debug logs (e.g. `"note_deleted"`).
///
/// Error handling mirrors `commit_note_write`: search/chunk/link-discovery
/// failures are logged and swallowed (the note is already gone from the
/// vault; a stale index self-heals on the next `rebuild_all_indexes`),
/// while `sync_topic_hubs` failures propagate.
pub(crate) async fn commit_note_delete(
    state: &AppState,
    note_id: &str,
    reason: &str,
) -> Result<(), String> {
    log::debug!("commit_note_delete ({}): {}", reason, note_id);
    {
        let mut search = state.search_service.write().await;
        if let Err(error) = index_commit::remove_note_for_search(&mut search, note_id) {
            log::error!(
                "Failed to remove note '{}' from search index: {}",
                note_id,
                error
            );
        }
        if let Err(error) = index_commit::commit_search(&mut search) {
            log::error!(
                "Failed to commit search index after deleting note '{}': {}",
                note_id,
                error
            );
        }
    }

    remove_note_chunks_from_index(state, note_id).await;
    remove_link_discovery_note(state, note_id).await;
    sync_topic_hubs(state).await?;
    Ok(())
}

#[cfg(test)]
mod commit_note_write_tests {
    use super::*;
    use crate::models::boot::BootStatus;
    use crate::models::note::{NoteCreate, NoteStatus, NoteUpdate};
    use crate::services::canvas_store::CanvasStore;
    use crate::services::chunk_index::ChunkIndex;
    use crate::services::feedback::FeedbackService;
    use crate::services::graph_index::GraphIndex;
    use crate::services::knowledge_store::KnowledgeStore;
    use crate::services::link_discovery::LinkDiscoveryService;
    use crate::services::ollama::OllamaService;
    use crate::services::openrouter::OpenRouterService;
    use crate::services::retrieval::RetrievalService;
    use crate::services::search::SearchService;
    use crate::services::settings::SettingsService;
    use crate::services::twin::TwinStore;
    use crate::AppState;
    use std::sync::Arc;
    use std::time::Duration;
    use tempfile::TempDir;
    use tokio::sync::RwLock;

    /// Builds a fully-wired `AppState` over fresh tempdirs, mirroring
    /// `main.rs`'s setup block. Kept local to this test module: no other test
    /// in the crate currently needs a whole `AppState`, and command-level
    /// tests can't cheaply construct `tauri::State` outside a running app, so
    /// this exercises `commit_note_write` directly against real services.
    fn build_test_state() -> (AppState, TempDir, TempDir) {
        let vault_dir = TempDir::new().expect("vault tempdir should be created");
        let data_dir = TempDir::new().expect("data tempdir should be created");
        let vault_path = vault_dir.path().to_path_buf();
        let data_path = data_dir.path().to_path_buf();

        let knowledge_store = KnowledgeStore::new(vault_path, data_path.clone());
        let search_service =
            SearchService::new(data_path.clone()).expect("search service should initialize");
        let chunk_index =
            ChunkIndex::new(data_path.clone()).expect("chunk index should initialize");

        let state = AppState {
            knowledge_store: Arc::new(RwLock::new(knowledge_store)),
            graph_index: Arc::new(RwLock::new(GraphIndex::new())),
            search_service: Arc::new(RwLock::new(search_service)),
            canvas_store: Arc::new(RwLock::new(CanvasStore::new(data_path.join("canvas")))),
            openrouter: Arc::new(RwLock::new(OpenRouterService::new(String::new()))),
            ollama: Arc::new(RwLock::new(OllamaService::new(String::new()))),
            feedback_service: Arc::new(RwLock::new(FeedbackService::new(
                data_path.join("feedback"),
            ))),
            settings_service: Arc::new(RwLock::new(SettingsService::load_defaults())),
            retrieval_service: Arc::new(RwLock::new(RetrievalService::new(data_path.clone()))),
            chunk_index: Arc::new(RwLock::new(chunk_index)),
            link_discovery: Arc::new(RwLock::new(LinkDiscoveryService::new(data_path.clone()))),
            twin_store: Arc::new(RwLock::new(TwinStore::new(data_path.join("twin")))),
            boot_state: Arc::new(RwLock::new(BootStatus::default())),
            topic_hub_sync: Arc::new(TopicHubSyncControl::new()),
        };

        (state, vault_dir, data_dir)
    }

    #[tokio::test]
    async fn create_note_is_search_indexed_after_commit_note_write() {
        let (state, _vault_dir, _data_dir) = build_test_state();

        let created = {
            let mut store = state.knowledge_store.write().await;
            store
                .create_note(NoteCreate {
                    title: "Quokka Habits".to_string(),
                    content: "The quokka forages for xylophonemarker9142 at dawn.".to_string(),
                    relative_path: None,
                    aliases: Vec::new(),
                    status: NoteStatus::Draft,
                    tags: Vec::new(),
                    schema_version: crate::models::note::CURRENT_NOTE_SCHEMA_VERSION,
                    migration_source: None,
                    optimizer_managed: false,
                    properties: Default::default(),
                })
                .expect("note should be created")
        };

        commit_note_write(&state, &created.id, "test_note_created")
            .await
            .expect("commit_note_write should succeed");

        let search = state.search_service.read().await;
        let results = search
            .search("xylophonemarker9142", 10)
            .expect("search should not error");
        assert!(
            results.iter().any(|r| r.note.id == created.id),
            "expected newly created note to be search-indexed immediately, found: {:?}",
            results.iter().map(|r| &r.note.id).collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn update_note_content_is_search_indexed_after_commit_note_write() {
        let (state, _vault_dir, _data_dir) = build_test_state();

        let created = {
            let mut store = state.knowledge_store.write().await;
            store
                .create_note(NoteCreate {
                    title: "Wombat Notes".to_string(),
                    content: "Original content with no special markers.".to_string(),
                    relative_path: None,
                    aliases: Vec::new(),
                    status: NoteStatus::Draft,
                    tags: Vec::new(),
                    schema_version: crate::models::note::CURRENT_NOTE_SCHEMA_VERSION,
                    migration_source: None,
                    optimizer_managed: false,
                    properties: Default::default(),
                })
                .expect("note should be created")
        };
        commit_note_write(&state, &created.id, "test_note_created")
            .await
            .expect("initial commit_note_write should succeed");

        {
            let mut store = state.knowledge_store.write().await;
            store
                .update_note(
                    &created.id,
                    NoteUpdate {
                        content: Some(
                            "Updated content mentions zebrawhistle6784 explicitly.".to_string(),
                        ),
                        ..Default::default()
                    },
                )
                .expect("note should be updated");
        }

        commit_note_write(&state, &created.id, "test_note_updated")
            .await
            .expect("commit_note_write should succeed after update");

        let search = state.search_service.read().await;
        let results = search
            .search("zebrawhistle6784", 10)
            .expect("search should not error");
        assert!(
            results.iter().any(|r| r.note.id == created.id),
            "expected updated note content to be search-indexed immediately, found: {:?}",
            results.iter().map(|r| &r.note.id).collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn create_note_is_chunk_indexed_after_commit_note_write() {
        let (state, _vault_dir, _data_dir) = build_test_state();

        let created = {
            let mut store = state.knowledge_store.write().await;
            store
                .create_note(NoteCreate {
                    title: "Narwhal Facts".to_string(),
                    content: "Narwhals communicate using kittywomble4471 clicks and whistles."
                        .to_string(),
                    relative_path: None,
                    aliases: Vec::new(),
                    status: NoteStatus::Draft,
                    tags: Vec::new(),
                    schema_version: crate::models::note::CURRENT_NOTE_SCHEMA_VERSION,
                    migration_source: None,
                    optimizer_managed: false,
                    properties: Default::default(),
                })
                .expect("note should be created")
        };

        commit_note_write(&state, &created.id, "test_note_created")
            .await
            .expect("commit_note_write should succeed");

        let chunks = state.chunk_index.read().await;
        let results = chunks
            .search_chunks("kittywomble4471", 10)
            .expect("chunk search should not error");
        assert!(
            results.iter().any(|r| r.parent_note_id == created.id),
            "expected newly created note's content to be chunk-indexed immediately, found: {:?}",
            results
                .iter()
                .map(|r| &r.parent_note_id)
                .collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn deferred_commit_makes_a_saved_note_searchable_and_linked_immediately() {
        let (state, _vault_dir, _data_dir) = build_test_state();
        let id = {
            let mut store = state.knowledge_store.write().await;
            store
                .create_note(NoteCreate {
                    title: "Deferred Note".to_string(),
                    content: "Marker deferredmarker42 and a link to [[Elsewhere]].".to_string(),
                    relative_path: None,
                    aliases: Vec::new(),
                    status: NoteStatus::Draft,
                    tags: Vec::new(),
                    schema_version: crate::models::note::CURRENT_NOTE_SCHEMA_VERSION,
                    migration_source: None,
                    optimizer_managed: false,
                    properties: Default::default(),
                })
                .expect("note should be created")
                .id
        };

        commit_note_write_deferred(&state, &id, "test_saved")
            .await
            .expect("deferred commit should succeed");

        let results = state
            .search_service
            .read()
            .await
            .search("deferredmarker42", 10)
            .expect("search should not error");
        assert!(results.iter().any(|result| result.note.id == id));
        assert!(state.graph_index.read().await.get_note_meta(&id).is_some());
    }

    #[tokio::test]
    async fn commit_note_writes_batches_a_single_hub_sync_across_multiple_notes() {
        let (state, _vault_dir, _data_dir) = build_test_state();

        let mut ids = Vec::new();
        {
            let mut store = state.knowledge_store.write().await;
            for i in 0..3 {
                let note = store
                    .create_note(NoteCreate {
                        title: format!("Batch Note {}", i),
                        content: format!("Batch content marker batchmarker{}77 here.", i),
                        relative_path: None,
                        aliases: Vec::new(),
                        status: NoteStatus::Draft,
                        tags: Vec::new(),
                        schema_version: crate::models::note::CURRENT_NOTE_SCHEMA_VERSION,
                        migration_source: None,
                        optimizer_managed: false,
                        properties: Default::default(),
                    })
                    .expect("note should be created");
                ids.push(note.id);
            }
        }

        commit_note_writes(&state, &ids, "test_batch_created")
            .await
            .expect("commit_note_writes should succeed");

        let search = state.search_service.read().await;
        for (i, id) in ids.iter().enumerate() {
            let results = search
                .search(&format!("batchmarker{}77", i), 10)
                .expect("search should not error");
            assert!(
                results.iter().any(|r| &r.note.id == id),
                "expected batch note {} to be search-indexed",
                i
            );
        }
    }

    /// `commit_note_delete` is the symmetric counterpart to
    /// `commit_note_write`: a note removed from the vault must stop being
    /// findable via search immediately, without a manual reindex.
    #[tokio::test]
    async fn deleted_note_is_no_longer_search_indexed_after_commit_note_delete() {
        let (state, _vault_dir, _data_dir) = build_test_state();

        let created = {
            let mut store = state.knowledge_store.write().await;
            store
                .create_note(NoteCreate {
                    title: "Platypus Gamma Burrow".to_string(),
                    content: "Platypuses dig burrows along riverbanks in Tasmania.".to_string(),
                    relative_path: None,
                    aliases: Vec::new(),
                    status: NoteStatus::Draft,
                    tags: Vec::new(),
                    schema_version: crate::models::note::CURRENT_NOTE_SCHEMA_VERSION,
                    migration_source: None,
                    optimizer_managed: false,
                    properties: Default::default(),
                })
                .expect("note should be created")
        };
        commit_note_write(&state, &created.id, "test_note_created")
            .await
            .expect("commit_note_write should succeed");

        // Sanity check: the note is indeed searchable before deletion.
        {
            let search = state.search_service.read().await;
            let results = search
                .search(&created.title, 10)
                .expect("search should not error");
            assert!(
                results.iter().any(|r| r.note.id == created.id),
                "note should be search-indexed before deletion"
            );
        }

        {
            let mut store = state.knowledge_store.write().await;
            store
                .delete_note(&created.id)
                .expect("note should be deleted from the vault");
        }

        commit_note_delete(&state, &created.id, "test_note_deleted")
            .await
            .expect("commit_note_delete should succeed");

        let search = state.search_service.read().await;
        let results = search
            .search(&created.title, 10)
            .expect("search should not error");
        assert!(
            !results.iter().any(|r| r.note.id == created.id),
            "expected deleted note to be immediately removed from search results \
             without any manual reindex, found: {:?}",
            results.iter().map(|r| &r.note.id).collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn one_save_in_a_200_note_vault_stays_incremental() {
        use crate::services::link_discovery::{BUILD_PROFILE_CALLS, RECORD_WRITES};
        let (state, _vault_dir, _data_dir) = build_test_state();
        {
            let mut store = state.knowledge_store.write().await;
            for i in 0..200 {
                store
                    .create_note(NoteCreate {
                        title: format!("Note {i}"),
                        content: format!("Plain body {i}. See [[Note {}]].", (i + 1) % 200),
                        relative_path: None,
                        aliases: Vec::new(),
                        status: NoteStatus::Draft,
                        tags: Vec::new(),
                        schema_version: crate::models::note::CURRENT_NOTE_SCHEMA_VERSION,
                        migration_source: None,
                        optimizer_managed: false,
                        properties: Default::default(),
                    })
                    .expect("note should be created");
            }
        }
        // Warm every derived index once.
        commit_note_write(&state, "note-0", "warmup")
            .await
            .expect("warmup");
        assert_eq!(
            state.graph_index.read().await.get_backlinks("note-1")[0].id,
            "note-0"
        );

        BUILD_PROFILE_CALLS.with(|calls| calls.set(0));
        RECORD_WRITES.with(|writes| writes.set(0));
        {
            let mut store = state.knowledge_store.write().await;
            store
                .update_note(
                    "note-0",
                    NoteUpdate {
                        content: Some("Plain body 0. Now see [[Note 2]].".into()),
                        ..Default::default()
                    },
                )
                .expect("note should be updated");
        }
        commit_note_write(&state, "note-0", "test_note_updated")
            .await
            .expect("commit_note_write should succeed");

        let profiles = BUILD_PROFILE_CALLS.with(|calls| calls.get());
        let writes = RECORD_WRITES.with(|writes| writes.get());
        assert_eq!(profiles, 1, "only the saved note is re-profiled");
        assert_eq!(
            writes, 1,
            "only the saved note's discovery record is rewritten"
        );

        let graph = state.graph_index.read().await;
        assert!(graph.get_backlinks("note-1").is_empty());
        let backlinks = graph
            .get_backlinks("note-2")
            .into_iter()
            .map(|meta| meta.id)
            .collect::<Vec<_>>();
        assert!(backlinks.contains(&"note-0".to_string()), "{backlinks:?}");
        assert!(backlinks.contains(&"note-1".to_string()), "{backlinks:?}");
    }

    fn draft_note(title: &str, content: &str, tags: &[&str]) -> NoteCreate {
        NoteCreate {
            title: title.to_string(),
            content: content.to_string(),
            relative_path: None,
            aliases: Vec::new(),
            status: NoteStatus::Draft,
            tags: tags.iter().map(|tag| (*tag).to_string()).collect(),
            schema_version: crate::models::note::CURRENT_NOTE_SCHEMA_VERSION,
            migration_source: None,
            optimizer_managed: false,
            properties: Default::default(),
        }
    }

    async fn topic_hub_count(state: &AppState) -> usize {
        let store = state.knowledge_store.read().await;
        store
            .cached_full_notes()
            .iter()
            .filter(|note| note.is_topic_hub())
            .count()
    }

    /// Let spawned debounce tasks register their timers before paused time moves.
    async fn arm_scheduled_syncs() {
        tokio::task::yield_now().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_burst_of_schedules_runs_one_hub_sync_after_the_debounce() {
        let (state, _vault_dir, _data_dir) = build_test_state();
        {
            let mut store = state.knowledge_store.write().await;
            store
                .create_note(draft_note(
                    "Marsupial Field Notes",
                    "Stable opening sentence about marsupials.\n\nLater detail.",
                    &["marsupials"],
                ))
                .expect("note should be created");
        }

        for _ in 0..5 {
            schedule_topic_hub_sync(&state);
        }
        arm_scheduled_syncs().await;

        tokio::time::sleep(TOPIC_HUB_SYNC_DEBOUNCE - Duration::from_millis(1)).await;
        assert_eq!(
            state.topic_hub_sync.applies(),
            0,
            "debounce should still be holding the burst"
        );
        assert_eq!(topic_hub_count(&state).await, 0);

        tokio::time::sleep(Duration::from_millis(1)).await;
        for _ in 0..40 {
            if state.topic_hub_sync.applies() == 1 {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(
            state.topic_hub_sync.applies(),
            1,
            "five schedules inside one window should run one hub sync"
        );
        assert_eq!(topic_hub_count(&state).await, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn pending_hub_sync_is_applied_on_shutdown_flush() {
        let (state, _vault_dir, _data_dir) = build_test_state();
        {
            let mut store = state.knowledge_store.write().await;
            store
                .create_note(draft_note(
                    "Quokka Range",
                    "Stable opening sentence about quokkas.\n\nLater detail.",
                    &["quokkas"],
                ))
                .expect("note should be created");
        }

        schedule_topic_hub_sync(&state);
        arm_scheduled_syncs().await;
        assert_eq!(state.topic_hub_sync.applies(), 0);
        let started = tokio::time::Instant::now();

        flush_topic_hub_sync(&state).await;

        assert_eq!(
            state.topic_hub_sync.applies(),
            1,
            "shutdown flush should run the pending hub sync without waiting out the debounce"
        );
        assert_eq!(topic_hub_count(&state).await, 1);
        assert_eq!(
            started.elapsed(),
            Duration::ZERO,
            "flush should not advance the debounce clock"
        );
    }

    async fn outgoing_to(state: &AppState, note_id: &str) -> Vec<String> {
        state
            .graph_index
            .read()
            .await
            .get_outgoing(note_id)
            .into_iter()
            .map(|meta| meta.title)
            .collect()
    }

    /// The older sync is held after it has snapshotted the vault and before
    /// `graph.sync_notes`. A newer sync finishes, then the older one is released.
    /// The graph must keep the newer wikilink.
    #[tokio::test(start_paused = true)]
    async fn older_deferred_sync_does_not_clobber_a_newer_graph() {
        let (state, _vault_dir, _data_dir) = build_test_state();
        let source_id = {
            let mut store = state.knowledge_store.write().await;
            let source_id = store
                .create_note(draft_note(
                    "Source Note",
                    "Stable opening sentence about marsupials.\n\nLater detail.",
                    &["marsupials"],
                ))
                .expect("source note should be created")
                .id;
            store
                .create_note(draft_note(
                    "Harbor Note",
                    "The harbor colony is the link target.",
                    &[],
                ))
                .expect("harbor note should be created");
            source_id
        };

        state.topic_hub_sync.arm_apply_gate();
        schedule_topic_hub_sync(&state);
        arm_scheduled_syncs().await;
        tokio::time::sleep(TOPIC_HUB_SYNC_DEBOUNCE).await;
        for _ in 0..40 {
            if state.topic_hub_sync.apply_gate_reached() {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(
            state.topic_hub_sync.apply_gate_reached(),
            "older sync should be waiting to apply its snapshot"
        );
        assert!(
            state
                .graph_index
                .read()
                .await
                .get_note_meta(&source_id)
                .is_none(),
            "older sync should not have written the graph yet"
        );

        {
            let mut store = state.knowledge_store.write().await;
            store
                .update_note(
                    &source_id,
                    NoteUpdate {
                        content: Some(
                            "Stable opening sentence about marsupials.\n\nSee [[Harbor Note]] for the colony."
                                .to_string(),
                        ),
                        ..Default::default()
                    },
                )
                .expect("source note should gain a wikilink");
        }
        schedule_topic_hub_sync(&state);
        arm_scheduled_syncs().await;
        tokio::time::sleep(TOPIC_HUB_SYNC_DEBOUNCE).await;
        let mut newer_applied = false;
        for _ in 0..40 {
            newer_applied = outgoing_to(&state, &source_id)
                .await
                .iter()
                .any(|title| title == "Harbor Note");
            if newer_applied {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(
            newer_applied,
            "newer sync should apply the wikilink while the older snapshot is still held"
        );

        state.topic_hub_sync.release_apply_gate();
        for _ in 0..40 {
            tokio::task::yield_now().await;
        }

        let outgoing = outgoing_to(&state, &source_id).await;
        assert!(
            outgoing.iter().any(|title| title == "Harbor Note"),
            "older deferred sync overwrote the newer graph with its stale snapshot; outgoing={outgoing:?}"
        );
    }
}
