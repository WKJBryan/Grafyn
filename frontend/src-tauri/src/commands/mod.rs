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
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tokio::sync::Notify;

/// Shared retrieval helper — acquires the 3 retrieval-pipeline read locks, calls
/// `retrieval.retrieve()`, and releases all locks before returning. Used by
/// `recall_relevant` and the canvas context resolvers to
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

pub(crate) async fn sync_topic_hubs(state: &AppState) {
    // A foreground sync supersedes any deferred snapshot that has not applied yet.
    let epoch = state
        .topic_hub_sync
        .generation
        .fetch_add(1, Ordering::SeqCst)
        + 1;
    apply_topic_hub_sync(state, epoch).await
}

async fn apply_topic_hub_sync(state: &AppState, epoch: u64) {
    let (sync_result, mut touched_ids) = {
        let mut store = state.knowledge_store.write().await;
        let result = crate::services::topic_hub::sync_topic_hubs(&mut store);
        (result, store.take_externally_changed())
    };
    touched_ids.extend(sync_result.changed_note_ids);
    for note_id in &sync_result.removed_note_ids {
        remove_link_discovery_note(state, note_id).await;
    }
    touched_ids.extend(sync_result.removed_note_ids);

    // Even a superseded sync does this: no newer sync reports these ids again. The store
    // is read under the index lock, so an older text cannot replace a newer save.
    if !touched_ids.is_empty() {
        {
            let mut search = state.search_service.write().await;
            let store = state.knowledge_store.read().await;
            for note_id in &touched_ids {
                let result = match store.cached_note(note_id) {
                    Some(note) => index_commit::index_note_for_search(&mut search, note),
                    None => index_commit::remove_note_for_search(&mut search, note_id),
                };
                if let Err(error) = result {
                    log::error!("Failed to update note '{note_id}' in search index: {error}");
                }
            }
            drop(store);
            if let Err(error) = index_commit::commit_search(&mut search) {
                log::error!("Failed to commit search index after topic sync: {}", error);
            }
        }

        let mut chunks = state.chunk_index.write().await;
        let store = state.knowledge_store.read().await;
        for note_id in &touched_ids {
            let result = match store.cached_note(note_id) {
                Some(note) => chunks.index_note_chunks(note),
                None => chunks.remove_note_chunks(note_id),
            };
            if let Err(error) = result {
                log::error!("Failed to update chunks for note '{note_id}': {error}");
            }
        }
        drop(store);
        if let Err(error) = chunks.commit() {
            log::error!("Failed to commit chunk index: {}", error);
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
        return;
    }

    // Cheap for unchanged notes (content-hash skip). Held with the discovery
    // lock so a newer snapshot cannot be overwritten by this one.
    {
        let mut discovery = state.link_discovery.write().await;
        if topic_hub_epoch_is_current(state, epoch) {
            discovery.bootstrap(&sync_result.all_notes);
        }
    }
}

pub(crate) async fn rebuild_all_indexes(state: &AppState) -> Result<(), String> {
    sync_topic_hubs(state).await;
    reindex_search(state).await?;
    reindex_chunks(state).await;
    Ok(())
}

/// Reads the store under the index lock, so a save that lands during a rebuild is not
/// overwritten by an older snapshot. Same for [`reindex_chunks`].
pub(crate) async fn reindex_search(state: &AppState) -> Result<(), String> {
    let mut search = state.search_service.write().await;
    let notes = state.knowledge_store.read().await.cached_full_notes();
    search
        .reindex_all(&notes)
        .map_err(|error| error.to_string())
}

pub(crate) async fn reindex_chunks(state: &AppState) {
    let mut chunks = state.chunk_index.write().await;
    let notes = state.knowledge_store.read().await.cached_full_notes();
    if let Err(error) = chunks.reindex_all(&notes) {
        log::error!("Failed to rebuild chunk index: {}", error);
    }
}

/// Single chokepoint for "a note was just created or edited on disk and needs to
/// become visible everywhere else": the search index, the chunk index, topic hubs
/// (which also rebuilds the graph + link-discovery bootstrap).
///
/// `reason` labels the write in debug logs (e.g. `"note_created"`,
/// `"links_applied"`).
///
/// Index and hub failures are only logged: the note is already on disk, and a stale
/// index self-heals on the next `rebuild_all_indexes`.
pub(crate) async fn commit_note_write(state: &AppState, note_id: &str, reason: &str) {
    commit_note_writes(state, std::slice::from_ref(&note_id.to_string()), reason).await
}

/// Batch form of [`commit_note_write`] — indexes every note individually but
/// runs the (expensive, full-vault) `sync_topic_hubs` pass only once. Used by
/// call sites that write several notes in one command (conversation/document
/// import, zettelkasten's bidirectional link updates, distillation) so the
/// cost doesn't scale with the number of notes touched.
///
/// `sync_topic_hubs` always runs, even if `note_ids` is empty.
pub(crate) async fn commit_note_writes(state: &AppState, note_ids: &[String], reason: &str) {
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
    sync_topic_hubs(state).await;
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
            apply_topic_hub_sync(&state, generation).await;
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
/// Failures are only logged, as in `commit_note_write`.
pub(crate) async fn commit_note_delete(state: &AppState, note_id: &str, reason: &str) {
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
    sync_topic_hubs(state).await;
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
    pub(super) fn build_test_state() -> (AppState, TempDir, TempDir) {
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
                    properties: Default::default(),
                })
                .expect("note should be created")
        };

        commit_note_write(&state, &created.id, "test_note_created").await;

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
                    properties: Default::default(),
                })
                .expect("note should be created")
        };
        commit_note_write(&state, &created.id, "test_note_created").await;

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

        commit_note_write(&state, &created.id, "test_note_updated").await;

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
                    properties: Default::default(),
                })
                .expect("note should be created")
        };

        commit_note_write(&state, &created.id, "test_note_created").await;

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
                    properties: Default::default(),
                })
                .expect("note should be created")
                .id
        };

        commit_note_write_deferred(&state, &id)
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
                        properties: Default::default(),
                    })
                    .expect("note should be created");
                ids.push(note.id);
            }
        }

        commit_note_writes(&state, &ids, "test_batch_created").await;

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
                    properties: Default::default(),
                })
                .expect("note should be created")
        };
        commit_note_write(&state, &created.id, "test_note_created").await;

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

        commit_note_delete(&state, &created.id, "test_note_deleted").await;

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
                        properties: Default::default(),
                    })
                    .expect("note should be created");
            }
        }
        // Warm every derived index once.
        commit_note_write(&state, "note-0", "warmup").await;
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
        commit_note_write(&state, "note-0", "test_note_updated").await;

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

    async fn search_ids(state: &AppState, query: &str) -> Vec<String> {
        let search = state.search_service.read().await;
        search
            .search(query, 10)
            .expect("search should succeed")
            .into_iter()
            .map(|hit| hit.note.id)
            .collect()
    }

    async fn chunk_ids(state: &AppState, query: &str) -> Vec<String> {
        let chunks = state.chunk_index.read().await;
        chunks
            .search_chunks(query, 10)
            .expect("chunk search should succeed")
            .into_iter()
            .map(|hit| hit.parent_note_id)
            .collect()
    }

    #[tokio::test]
    async fn link_discovery_finds_candidates_for_a_title_with_a_colon() {
        let (state, _vault_dir, _data_dir) = build_test_state();
        let ids = {
            let mut store = state.knowledge_store.write().await;
            [
                draft_note(
                    "Decision: pricing tiers",
                    "Choose the subscription pricing tiers (draft \"beta.",
                    &[],
                ),
                draft_note(
                    "Subscription research",
                    "Customers compare subscription pricing tiers before buying.",
                    &[],
                ),
            ]
            .map(|draft| store.create_note(draft).expect("note should be created").id)
        };
        commit_note_writes(&state, &ids, "test").await;

        crate::services::link_discovery::discover_for_note(&state, &ids[0], 5)
            .await
            .unwrap();

        let found = state
            .link_discovery
            .read()
            .await
            .list_queue_entries(None, 10);
        assert!(
            found.iter().any(|entry| entry.note_id == ids[0]
                && entry.links.iter().any(|link| link.target_id == ids[1])),
            "{found:?}"
        );
    }

    #[tokio::test]
    async fn a_superseded_sync_still_drops_the_hub_it_removed_from_the_indexes() {
        let (state, _vault_dir, _data_dir) = build_test_state();
        let member = draft_note("Quokka Range", "Body about islands.", &["quokkas"]);
        let member_id = {
            let mut store = state.knowledge_store.write().await;
            store.create_note(member).unwrap().id
        };
        commit_note_write(&state, &member_id, "test").await;
        let notes = state.knowledge_store.read().await.cached_full_notes();
        let hub_id = notes
            .into_iter()
            .find(|note| note.is_topic_hub())
            .expect("the tag should create a hub")
            .id;
        assert!(search_ids(&state, "quokkas").await.contains(&hub_id));
        assert!(chunk_ids(&state, "quokkas").await.contains(&hub_id));

        // Without its only member the hub is removed by the next sync.
        state
            .knowledge_store
            .write()
            .await
            .delete_note(&member_id)
            .unwrap();
        let superseded = state.topic_hub_sync.generation.fetch_add(1, Ordering::SeqCst);
        apply_topic_hub_sync(&state, superseded).await;
        let discovery = state.link_discovery.read().await;
        assert!(discovery.snapshot_for_note(&hub_id).is_none());

        assert_eq!(topic_hub_count(&state).await, 0);
        assert!(!search_ids(&state, "quokkas").await.contains(&hub_id));
        assert!(!chunk_ids(&state, "quokkas").await.contains(&hub_id));
    }

    #[tokio::test]
    async fn one_sync_carries_outside_edits_into_every_index_and_an_idle_one_commits_nothing() {
        let (state, vault_dir, data_dir) = build_test_state();
        let edited = {
            let mut store = state.knowledge_store.write().await;
            let draft = draft_note("Edited Outside", "Original oldmarker11 text.", &[]);
            store.create_note(draft).unwrap()
        };
        commit_note_write(&state, &edited.id, "test").await;
        let index_meta = || {
            ["search_index", "chunk_index"]
                .map(|dir| std::fs::read(data_dir.path().join(dir).join("meta.json")).unwrap())
        };

        // What an outside editor does: one file changed, one added.
        let edited_path = vault_dir.path().join(&edited.relative_path);
        let raw = std::fs::read_to_string(&edited_path).unwrap();
        std::fs::write(
            &edited_path,
            raw.replace("oldmarker11", "freshmarker2222 [[Added Outside]]"),
        )
        .unwrap();
        let added_path = vault_dir.path().join("Added Outside.md");
        std::fs::write(&added_path, "Body with addedmarker33.").unwrap();
        let before = index_meta();
        sync_topic_hubs(&state).await;

        let added_id = {
            let store = state.knowledge_store.read().await;
            let added = store.find_note_by_title_case_insensitive("Added Outside");
            added.unwrap().expect("the new file should be listed").id
        };
        assert_eq!(search_ids(&state, "freshmarker2222").await, [edited.id.as_str()]);
        assert_eq!(chunk_ids(&state, "freshmarker2222").await, [edited.id.as_str()]);
        assert!(search_ids(&state, "oldmarker11").await.is_empty());
        assert!(chunk_ids(&state, "oldmarker11").await.is_empty());
        assert_eq!(search_ids(&state, "addedmarker33").await, [added_id.as_str()]);
        assert_eq!(chunk_ids(&state, "addedmarker33").await, [added_id.as_str()]);
        assert_eq!(outgoing_to(&state, &edited.id).await, ["Added Outside"]);
        let after_edit = index_meta();
        assert_ne!(after_edit, before, "an outside edit is committed");

        sync_topic_hubs(&state).await;
        assert_eq!(index_meta(), after_edit, "an idle sync commits no index");

        std::fs::remove_file(&added_path).unwrap();
        sync_topic_hubs(&state).await;
        assert!(search_ids(&state, "addedmarker33").await.is_empty());
        assert!(chunk_ids(&state, "addedmarker33").await.is_empty());
        assert!(outgoing_to(&state, &edited.id).await.is_empty());
    }

    #[tokio::test]
    async fn a_save_during_a_rebuild_is_not_overwritten_by_the_older_snapshot() {
        let (state, _vault_dir, _data_dir) = build_test_state();
        let source_id = {
            let mut store = state.knowledge_store.write().await;
            store
                .create_note(draft_note("Harbor Note", "The link target.", &[]))
                .unwrap();
            store
                .create_note(draft_note("Source Note", "No link yet.", &[]))
                .unwrap()
                .id
        };

        // Hold the search index so the rebuild stops right after its hub sync.
        let search = state.search_service.write().await;
        let rebuild = tokio::spawn({
            let state = state.clone();
            async move { rebuild_all_indexes(&state).await }
        });
        for _ in 0..40 {
            tokio::task::yield_now().await;
        }
        assert_eq!(state.graph_index.read().await.stats().total_notes, 2);

        let saved = {
            let mut store = state.knowledge_store.write().await;
            let update = NoteUpdate {
                content: Some("Saved savedmarker44, see [[Harbor Note]].".to_string()),
                ..Default::default()
            };
            store.update_note(&source_id, update).unwrap()
        };
        state.graph_index.write().await.update_note(&saved);
        drop(search);
        rebuild.await.unwrap().unwrap();

        assert_eq!(outgoing_to(&state, &source_id).await, ["Harbor Note"]);
        assert_eq!(search_ids(&state, "savedmarker44").await, [source_id.as_str()]);
        assert_eq!(chunk_ids(&state, "savedmarker44").await, [source_id.as_str()]);
    }
}
