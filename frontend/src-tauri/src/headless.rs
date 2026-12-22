//! Shared vault core for headless Grafyn processes.
//!
//! [`Headless::open`] creates the vault and data directories and opens the
//! same services `grafyn-mcp` opens today: knowledge store, search (read-only;
//! each write takes the writer lock for as long as it needs it), an in-memory
//! graph built from the notes on disk, retrieval, and a read-only chunk index
//! when one is present. Path resolution stays with the caller. This opener does not walk
//! the working directory, does not invent a `.grafyn` data directory, and
//! does not call `reindex_all`.
//!
//! Operations return domain types. MCP JSON shaping stays in `mcp_tools`.
//! A future `grafyn-cli` binary declares this module the same way `mcp.rs`
//! does. The Tauri app keeps its own write chokepoint (`commit_note_write`),
//! which also syncs topic hubs, the chunk index, and twin traces.

use crate::models::note::{
    ChunkResult, Note, NoteCreate, NoteMeta, NoteStatus, NoteUpdate, RelationType, SearchResult,
    CURRENT_NOTE_SCHEMA_VERSION,
};
use crate::services::canvas_block;
use crate::services::chunk_index::ChunkIndex;
use crate::services::graph_index::GraphIndex;
use crate::services::import::plan;
use crate::services::index_commit;
use crate::services::knowledge_store::KnowledgeStore;
use crate::services::retrieval::{retain_resolvable_chunks, RetrievalResult, RetrievalService};
use crate::services::search::{create_snippet, is_writer_lock_busy, SearchService};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;
use tokio::sync::RwLock;
use walkdir::WalkDir;

/// A note that reached disk, plus the search-index warning when the write
/// could not be committed.
#[derive(Debug, Clone)]
pub struct StoredNote {
    pub note: Note,
    pub warning: Option<String>,
}

/// A note removed from the vault, plus the search-index warning when the
/// delete could not be committed.
#[derive(Debug, Clone)]
pub struct DeletedNote {
    pub id: String,
    pub warning: Option<String>,
}

/// Notes created from one import file.
#[derive(Debug, Clone)]
pub struct ImportedNotes {
    pub platform: String,
    pub note_ids: Vec<String>,
    pub errors: Vec<String>,
    pub warning: Option<String>,
}

/// Paragraphs that fit a token budget.
#[derive(Debug, Clone)]
pub struct ChunkQueryResult {
    pub chunks: Vec<ChunkResult>,
    pub total_tokens: usize,
    pub token_budget: usize,
}

/// Graph-aware recall.
///
/// `Notes` comes from [`RetrievalService::retrieve`]. Each `score` already
/// includes priority and near-link proximity. `relevance_reasons` names those
/// boosts. There is no separate `graph_boost` field: that split belonged to
/// the deleted `MemoryService`.
///
/// `Chunks` is used only when the caller passes a token budget and a chunk
/// index is open. A budget with no chunk index stays on the note path.
#[derive(Debug, Clone)]
pub enum RecallOutcome {
    Chunks(Vec<ChunkResult>),
    Notes(Vec<RetrievalResult>),
}

/// Open vault services and the operations `grafyn-mcp` exposes.
#[derive(Clone)]
pub struct Headless {
    knowledge_store: Arc<RwLock<KnowledgeStore>>,
    search_service: Arc<RwLock<SearchService>>,
    graph_index: Arc<RwLock<GraphIndex>>,
    chunk_index: Option<Arc<RwLock<ChunkIndex>>>,
    retrieval_service: Arc<RwLock<RetrievalService>>,
    vault_path: PathBuf,
    data_path: PathBuf,
    /// Latest vault mtime this process has loaded; another process writing
    /// the vault moves it and triggers a cache + graph refresh.
    vault_stamp: Arc<Mutex<Option<SystemTime>>>,
    /// Monotonic time of the last vault probe, for throttling.
    last_probe: Arc<Mutex<Option<std::time::Instant>>>,
}

impl Headless {
    /// Open `vault_path` and `data_path`. Creates both directories.
    ///
    /// A missing search index is created empty. A missing chunk index disables
    /// chunk recall; it is not created here.
    pub fn open(
        vault_path: PathBuf,
        data_path: PathBuf,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        log::info!("Vault path: {}", vault_path.display());
        log::info!("Data path: {}", data_path.display());

        std::fs::create_dir_all(&vault_path)?;
        std::fs::create_dir_all(&data_path)?;

        let knowledge_store = KnowledgeStore::new(vault_path.clone(), data_path.clone());
        let search_service = open_search_service(&data_path)?;

        let mut graph_index = GraphIndex::new();
        graph_index.build_from_notes(&knowledge_store.cached_full_notes());
        log::info!(
            "Graph index built: {} notes, {} links",
            graph_index.stats().total_notes,
            graph_index.stats().total_links
        );

        let retrieval_service = RetrievalService::new(data_path.clone());
        let chunk_index = open_chunk_index(&data_path);
        let vault_stamp = Arc::new(Mutex::new(latest_vault_mtime(&vault_path)));
        Ok(Self {
            knowledge_store: Arc::new(RwLock::new(knowledge_store)),
            search_service: Arc::new(RwLock::new(search_service)),
            graph_index: Arc::new(RwLock::new(graph_index)),
            chunk_index,
            retrieval_service: Arc::new(RwLock::new(retrieval_service)),
            vault_path,
            data_path,
            vault_stamp,
            last_probe: Arc::new(Mutex::new(None)),
        })
    }

    /// If the vault changed on disk since we last loaded it (e.g. the Grafyn
    /// app wrote notes), reload the note cache and rebuild the local graph.
    async fn refresh_if_vault_changed(&self) {
        // The probe stats the whole vault; at most one probe per 2 s keeps bursts of tool calls cheap.
        {
            let mut last = self
                .last_probe
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            if last.is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(2)) {
                return;
            }
            *last = Some(std::time::Instant::now());
        }
        let current = latest_vault_mtime(&self.vault_path);
        {
            let mut seen = self
                .vault_stamp
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            if *seen == current {
                return;
            }
            *seen = current;
        }
        // Lock order matches the write tools: knowledge_store, then graph.
        let mut ks = self.knowledge_store.write().await;
        ks.set_vault_path(self.vault_path.clone()); // re-walks the vault cache (changed files only)
        let notes = ks.cached_full_notes();
        self.graph_index.write().await.sync_notes(&notes);
    }

    pub async fn list_notes(&self) -> Result<Vec<NoteMeta>, String> {
        self.refresh_if_vault_changed().await;
        let ks = self.knowledge_store.read().await;
        ks.list_notes()
            .map_err(|err| format!("Failed to list notes: {err}"))
    }

    pub async fn get_note(&self, id: &str) -> Result<Note, String> {
        let ks = self.knowledge_store.read().await;
        ks.get_note(id)
            .map_err(|err| format!("Note not found: {err}"))
    }

    /// Keyword search over the Tantivy note index.
    ///
    /// This is BM25 only. Graph proximity and the token budget go through
    /// [`Self::recall_relevant`] and [`Self::search_chunks`]. The desktop
    /// search command also multiplies these hits by priority; this method
    /// matches the MCP `search_notes` tool and does not.
    pub async fn search_notes(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<SearchResult>, String> {
        self.refresh_if_vault_changed().await;
        // Writes take the store and then the index, so the index is released first.
        let mut hits = self
            .search_service
            .read()
            .await
            .search(query, limit.max(1))
            .map_err(|err| format!("Search failed: {err}"))?;
        let store = self.knowledge_store.read().await;
        hits.retain_mut(|hit| {
            hit.snippet = read_from_vault(&store, query, &mut hit.note);
            hit.snippet.is_some()
        });
        Ok(hits)
    }

    /// Near-link retrieval, optionally bounded by a token budget.
    ///
    /// Without `token_budget`, returns whole notes from
    /// [`RetrievalService::retrieve`] (keyword match, priority, then
    /// graph-proximity and hub boosts). The top keyword hits are expansion
    /// seeds, so a hit already in that window does not get a second proximity
    /// bump for also being linked from `context_note_ids`. Near-link recall
    /// adds notes that were not in the keyword window, with a
    /// `graph neighbor` reason. With a budget and an open chunk index,
    /// returns the paragraphs that fit. A budget when the chunk index is
    /// absent stays on the note path.
    pub async fn recall_relevant(
        &self,
        query: &str,
        context_note_ids: &[String],
        limit: usize,
        token_budget: Option<usize>,
    ) -> Result<RecallOutcome, String> {
        if let (Some(budget), Some(chunk_index)) = (token_budget, &self.chunk_index) {
            self.resolvable_chunks(chunk_index, query, budget, context_note_ids)
                .await
                .map(RecallOutcome::Chunks)
                .map_err(|err| format!("Chunk recall failed: {err}"))
        } else {
            self.refresh_if_vault_changed().await;
            let mut results = {
                let search = self.search_service.read().await;
                let graph = self.graph_index.read().await;
                let retrieval = self.retrieval_service.read().await;
                retrieval
                    .retrieve(&search, &graph, query, limit.max(1), context_note_ids)
                    .map_err(|err| format!("Recall failed: {err}"))?
            };
            let store = self.knowledge_store.read().await;
            results.retain_mut(|result| {
                let snippet = read_from_vault(&store, query, &mut result.note);
                // Graph neighbors come without a snippet.
                if !result.snippet.is_empty() {
                    result.snippet = snippet.clone().unwrap_or_default();
                }
                snippet.is_some()
            });
            Ok(RecallOutcome::Notes(results))
        }
    }

    pub async fn search_chunks(
        &self,
        query: &str,
        token_budget: usize,
        context_note_ids: &[String],
    ) -> Result<ChunkQueryResult, String> {
        let Some(chunk_index) = &self.chunk_index else {
            return Err(
                "Chunk index not available. Run the Grafyn app first to build it.".to_string(),
            );
        };

        let chunks = self
            .resolvable_chunks(chunk_index, query, token_budget, context_note_ids)
            .await
            .map_err(|err| format!("Chunk search failed: {err}"))?;
        Ok(ChunkQueryResult {
            total_tokens: chunks.iter().map(|chunk| chunk.token_estimate).sum(),
            chunks,
            token_budget,
        })
    }

    /// Ranked chunks whose note still exists. Every write takes the store and
    /// then the graph, so the graph must be released before the store is read.
    async fn resolvable_chunks(
        &self,
        chunk_index: &RwLock<ChunkIndex>,
        query: &str,
        token_budget: usize,
        context_note_ids: &[String],
    ) -> Result<Vec<ChunkResult>, String> {
        let mut chunks = {
            let chunk_index = chunk_index.read().await;
            let graph = self.graph_index.read().await;
            let retrieval = self.retrieval_service.read().await;
            retrieval.retrieve_chunks(
                &chunk_index,
                &graph,
                query,
                token_budget,
                context_note_ids,
            )?
        };
        retain_resolvable_chunks(&mut chunks, &*self.knowledge_store.read().await);
        Ok(chunks)
    }

    pub async fn create_note(
        &self,
        title: String,
        content: String,
        tags: Vec<String>,
        status: &str,
    ) -> Result<StoredNote, String> {
        let status = parse_status(status)?;
        let create = NoteCreate {
            title,
            content,
            relative_path: None,
            aliases: Vec::new(),
            status,
            tags,
            schema_version: CURRENT_NOTE_SCHEMA_VERSION,
            migration_source: None,
            properties: Default::default(),
        };

        let mut ks = self.knowledge_store.write().await;
        // An id the app gave out since our last look must not be given out again.
        ks.refresh_cache();
        let note = ks
            .create_note(create)
            .map_err(|err| format!("Failed to create note: {err}"))?;
        Ok(self.index_written(note).await)
    }

    /// Brings the search index and the graph up to date with a note just saved.
    async fn index_written(&self, note: Note) -> StoredNote {
        let mut search = self.search_service.write().await;
        let warning = apply_search_change(&mut search, &self.data_path, "written", |search| {
            index_commit::index_note_for_search(search, &note)
        });
        drop(search);
        self.graph_index.write().await.update_note(&note);
        StoredNote { note, warning }
    }

    /// Partial edit. Omitted fields stay as they are.
    ///
    /// A content-only change keeps unparsable frontmatter verbatim. Setting
    /// title, tags, or status rewrites frontmatter from the structured fields.
    pub async fn update_note(
        &self,
        id: &str,
        title: Option<String>,
        content: Option<String>,
        tags: Option<Vec<String>>,
        status: Option<&str>,
    ) -> Result<StoredNote, String> {
        let status = status.map(parse_status).transpose()?;
        let update = NoteUpdate {
            title,
            content,
            relative_path: None,
            aliases: None,
            status,
            tags,
            schema_version: None,
            migration_source: None,
            properties: None,
        };

        let mut ks = self.knowledge_store.write().await;
        let note = ks
            .update_note(id, update)
            .map_err(|err| format!("Failed to update note: {err}"))?;
        Ok(self.index_written(note).await)
    }

    pub async fn get_backlinks(&self, note_id: &str) -> Vec<(NoteMeta, RelationType)> {
        self.refresh_if_vault_changed().await;
        self.graph_index.read().await.get_typed_backlinks(note_id)
    }

    pub async fn get_outgoing(&self, note_id: &str) -> Vec<(NoteMeta, RelationType)> {
        self.refresh_if_vault_changed().await;
        self.graph_index.read().await.get_typed_outgoing(note_id)
    }

    pub async fn delete_note(&self, id: &str) -> Result<DeletedNote, String> {
        let mut ks = self.knowledge_store.write().await;
        match ks.delete_note(id) {
            Ok(()) => {
                let warning = {
                    let mut search = self.search_service.write().await;
                    apply_search_change(&mut search, &self.data_path, "deleted", |search| {
                        index_commit::remove_note_for_search(search, id)
                    })
                };
                {
                    let mut graph = self.graph_index.write().await;
                    graph.remove_note(id);
                }
                Ok(DeletedNote {
                    id: id.to_string(),
                    warning,
                })
            }
            Err(err) => Err(format!("Failed to delete note: {err}")),
        }
    }

    pub async fn import_conversation(
        &self,
        file_path: &str,
        conversation_ids: &[String],
    ) -> Result<ImportedNotes, String> {
        let parsed = plan::parse_import_file(file_path).await?;
        let platform = parsed.platform().to_string();
        let drafts = parsed.into_notes(conversation_ids, Some("mcp-import"));
        Ok(self.write_imported_notes(platform, drafts).await)
    }

    async fn write_imported_notes(
        &self,
        platform: String,
        drafts: Vec<NoteCreate>,
    ) -> ImportedNotes {
        let mut note_ids = Vec::new();
        let mut created_notes = Vec::new();
        let mut errors = Vec::new();
        let (drafts, already_imported) =
            plan::skip_already_imported(&mut *self.knowledge_store.write().await, drafts);

        for draft in drafts {
            let title = draft.title.clone();
            let mut ks = self.knowledge_store.write().await;
            match ks.create_note(draft) {
                Ok(note) => {
                    note_ids.push(note.id.clone());
                    created_notes.push(note);
                }
                Err(err) => {
                    errors.push(format!("Failed to create '{title}': {err}"));
                }
            }
        }
        // One search commit and one graph rebuild for the whole import instead of one per note.
        let mut warning = if created_notes.is_empty() {
            None
        } else {
            let mut search = self.search_service.write().await;
            apply_search_change(&mut search, &self.data_path, "written", |search| {
                created_notes
                    .iter()
                    .try_for_each(|note| index_commit::index_note_for_search(search, note))
            })
        };
        self.graph_index.write().await.update_notes(&created_notes);

        if already_imported > 0 {
            let skipped = plan::skipped_message(already_imported);
            warning = Some(match warning {
                Some(warning) => format!("{skipped}; {warning}"),
                None => skipped,
            });
        }

        ImportedNotes {
            platform,
            note_ids,
            errors,
            warning,
        }
    }
}

/// Replaces what the index says about a hit with the note in this vault and returns its
/// snippet. The app refills the shared index when it switches vaults, so a hit can be
/// another vault's text, even under an id this vault also has.
fn read_from_vault(store: &KnowledgeStore, query: &str, meta: &mut NoteMeta) -> Option<String> {
    let note = store.get_note(&meta.id).ok()?;
    *meta = NoteMeta::from(&note);
    Some(create_snippet(&canvas_block::without_markers(&note.content), query, 150))
}

fn open_search_service(data_path: &Path) -> Result<SearchService, Box<dyn std::error::Error>> {
    if let Ok(service) = SearchService::new_readonly(data_path.to_path_buf()) {
        return Ok(service);
    }
    // No index yet, so create it. If the app is creating it right now this fails, but
    // the read-only open then succeeds.
    let created = SearchService::new(data_path.to_path_buf()).map(drop);
    SearchService::new_readonly(data_path.to_path_buf())
        .map_err(|err| created.err().unwrap_or(err).into())
}

fn open_chunk_index(data_path: &Path) -> Option<Arc<RwLock<ChunkIndex>>> {
    // Read-only — the Tauri app may hold the writer lock.
    match ChunkIndex::new_readonly(data_path.to_path_buf()) {
        Ok(chunk_index) => {
            log::info!("Chunk index opened in read-only mode");
            Some(Arc::new(RwLock::new(chunk_index)))
        }
        Err(err) => {
            log::warn!(
                "Chunk index not available: {err}. search_chunks and chunk recall will be disabled."
            );
            None
        }
    }
}

/// Strict status parse: a typo must not silently demote a note to draft.
fn parse_status(raw: &str) -> Result<NoteStatus, String> {
    raw.parse().map_err(|_| {
        format!("Invalid status '{raw}': expected 'draft', 'evidence', or 'canonical'")
    })
}

/// Applies a search-index change and commits it, holding the writer lock only
/// for this call: the app stops indexing if it cannot get that lock at startup.
/// Returns a warning for the tool result when the change could not be applied
/// (instead of silently leaving the note unsearchable).
fn apply_search_change(
    search: &mut SearchService,
    data_path: &Path,
    verb: &str,
    change: impl FnOnce(&mut SearchService) -> Result<(), String>,
) -> Option<String> {
    let mut writable = match SearchService::new(data_path.to_path_buf()) {
        Ok(writable) => writable,
        Err(err) if is_writer_lock_busy(&err) => {
            return Some(format!(
                "note {verb}; search index held by the app — results may be stale until reindex"
            ));
        }
        Err(err) => return Some(format!("note {verb}; search index update failed: {err}")),
    };
    let applied = change(&mut writable).and_then(|_| index_commit::commit_search(&mut writable));
    writable.release_writer();
    *search = writable;
    applied
        .err()
        .map(|err| format!("note {verb}; search index update failed: {err}"))
}

/// Latest modification time of anything under the vault (files and dirs, so
/// adds, edits, deletes and renames all move it). Stat-only, no file reads.
fn latest_vault_mtime(vault: &Path) -> Option<SystemTime> {
    WalkDir::new(vault)
        .into_iter()
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| entry.metadata().ok()?.modified().ok())
        .max()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_temp() -> (tempfile::TempDir, tempfile::TempDir, Headless) {
        let vault = tempfile::TempDir::new().unwrap();
        let data = tempfile::TempDir::new().unwrap();
        let core = Headless::open(vault.path().to_path_buf(), data.path().to_path_buf())
            .unwrap_or_else(|err| panic!("{err}"));
        (vault, data, core)
    }

    #[test]
    fn parse_status_rejects_unknown_strings() {
        assert_eq!(parse_status("canonical").unwrap(), NoteStatus::Canonical);
        assert!(parse_status("canonicl").is_err());
    }

    #[test]
    fn vault_mtime_moves_when_a_note_is_added() {
        let tmp = tempfile::TempDir::new().unwrap();
        let before = latest_vault_mtime(tmp.path());
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(tmp.path().join("new.md"), "# new").unwrap();
        assert_ne!(latest_vault_mtime(tmp.path()), before);
    }

    #[tokio::test]
    async fn open_create_get_list_search_and_delete_round_trip() {
        let (_vault, _data, core) = open_temp();

        let err = core
            .create_note("Nope".into(), "body".into(), Vec::new(), "published")
            .await
            .unwrap_err();
        assert!(err.contains("Invalid status 'published'"));
        assert!(core.list_notes().await.unwrap().is_empty());

        let written = core
            .create_note(
                "Harbor Note".into(),
                "Unique token kelp-anchor".into(),
                vec!["tide".into()],
                "evidence",
            )
            .await
            .unwrap();
        assert_eq!(written.note.status, NoteStatus::Evidence);
        assert!(written.warning.is_none());

        let fetched = core.get_note(&written.note.id).await.unwrap();
        assert_eq!(fetched.content, "Unique token kelp-anchor");

        let listed = core.list_notes().await.unwrap();
        assert!(listed.iter().any(|note| note.id == written.note.id));

        let hits = core.search_notes("kelp-anchor", 10).await.unwrap();
        assert!(hits.iter().any(|hit| hit.note.id == written.note.id));

        let deleted = core.delete_note(&written.note.id).await.unwrap();
        assert_eq!(deleted.id, written.note.id);
        assert!(core.get_note(&written.note.id).await.is_err());
    }

    #[tokio::test]
    async fn typed_wikilink_is_an_outgoing_edge_and_a_reversed_backlink() {
        let (_vault, _data, core) = open_temp();
        let harbor = core
            .create_note("Harbor Note".into(), "dock".into(), Vec::new(), "draft")
            .await
            .unwrap();
        let source = core
            .create_note(
                "Source Note".into(),
                "See [[Harbor Note]] (supports).\n".into(),
                Vec::new(),
                "draft",
            )
            .await
            .unwrap();

        let outgoing = core.get_outgoing(&source.note.id).await;
        assert!(
            outgoing
                .iter()
                .any(|(note, relation)| note.id == harbor.note.id
                    && *relation == RelationType::Supports),
            "outgoing={outgoing:?}"
        );

        let backlinks = core.get_backlinks(&harbor.note.id).await;
        assert!(
            backlinks
                .iter()
                .any(|(note, relation)| note.id == source.note.id
                    && *relation == RelationType::Related),
            "backlinks={backlinks:?}"
        );
    }

    #[tokio::test]
    async fn fenced_wikilink_does_not_become_an_edge() {
        let (_vault, _data, core) = open_temp();
        let phantom = core
            .create_note(
                "Phantom Note".into(),
                "not linked".into(),
                Vec::new(),
                "draft",
            )
            .await
            .unwrap();
        let source = core
            .create_note(
                "Fenced Source".into(),
                "```\n[[Phantom Note]] (supports)\n```\n".into(),
                Vec::new(),
                "draft",
            )
            .await
            .unwrap();

        let outgoing = core.get_outgoing(&source.note.id).await;
        assert!(
            outgoing.iter().all(|(note, _)| note.id != phantom.note.id),
            "outgoing={outgoing:?}"
        );
        let backlinks = core.get_backlinks(&phantom.note.id).await;
        assert!(
            backlinks.iter().all(|(note, _)| note.id != source.note.id),
            "backlinks={backlinks:?}"
        );
    }

    #[tokio::test]
    async fn search_chunks_without_an_index_returns_the_existing_error() {
        let (_vault, _data, core) = open_temp();
        let err = core.search_chunks("kelp", 4000, &[]).await.unwrap_err();
        assert_eq!(
            err,
            "Chunk index not available. Run the Grafyn app first to build it."
        );
    }

    #[tokio::test]
    async fn search_chunks_reads_a_populated_index_and_obeys_the_token_budget() {
        let (_vault, _data, core, alpha, beta) = vault_with_indexed_chunks().await;

        let wide = core
            .search_chunks("zephyrquartz", 4_000, &[])
            .await
            .unwrap();
        assert!(
            wide.chunks.len() >= 2,
            "expected both passages, got {:?}",
            wide.chunks
                .iter()
                .map(|chunk| chunk.parent_title.clone())
                .collect::<Vec<_>>()
        );
        assert_eq!(wide.token_budget, 4_000);
        assert_eq!(
            wide.total_tokens,
            wide.chunks
                .iter()
                .map(|chunk| chunk.token_estimate)
                .sum::<usize>()
        );
        for chunk in &wide.chunks {
            assert!(chunk.search_score > 0.0, "score={}", chunk.search_score);
            assert!(chunk.token_estimate > 1, "tokens={}", chunk.token_estimate);
            assert!(chunk.text.contains("zephyrquartz"));
            assert!(
                (chunk.parent_note_id == alpha.id && chunk.parent_title == alpha.title)
                    || (chunk.parent_note_id == beta.id && chunk.parent_title == beta.title)
            );
        }

        let smallest = wide
            .chunks
            .iter()
            .map(|chunk| chunk.token_estimate)
            .min()
            .unwrap();
        let one = core
            .search_chunks("zephyrquartz", smallest, &[])
            .await
            .unwrap();
        assert!(!one.chunks.is_empty());
        assert!(one.total_tokens <= smallest);
        assert!(one.chunks.len() < wide.chunks.len());
        assert!(one
            .chunks
            .iter()
            .all(|chunk| chunk.text.contains("zephyrquartz")));

        let none = core
            .search_chunks("zephyrquartz", smallest - 1, &[])
            .await
            .unwrap();
        assert!(none.chunks.is_empty());
        assert_eq!(none.total_tokens, 0);
        assert_eq!(none.token_budget, smallest - 1);

        let missing = core
            .search_chunks("quuxnotpresent", 4_000, &[])
            .await
            .unwrap();
        assert!(missing.chunks.is_empty());
        assert_eq!(missing.total_tokens, 0);
    }

    #[tokio::test]
    async fn recall_boosts_a_linked_note_and_token_budget_bounds_chunks() {
        let (_vault, _data, core) = open_temp();
        // The linked note does not contain the query. RetrievalService treats
        // top keyword hits as expansion seeds, so a second copy of the query
        // on that note would not receive a proximity bump. The near-link
        // result is the note the keyword hit points at.
        let linked = core
            .create_note(
                "Linked Note".into(),
                "the linked dock has no query token.".into(),
                Vec::new(),
                "draft",
            )
            .await
            .unwrap();
        let unlinked = core
            .create_note(
                "Unlinked Note".into(),
                "the far dock has no query token.".into(),
                Vec::new(),
                "draft",
            )
            .await
            .unwrap();
        let context = core
            .create_note(
                "Context Note".into(),
                "zephyrquartz marks this note.\nSee [[Linked Note]] (supports).\n".into(),
                Vec::new(),
                "draft",
            )
            .await
            .unwrap();

        let context_id = context.note.id.clone();
        let recalled = core
            .recall_relevant("zephyrquartz", std::slice::from_ref(&context_id), 5, None)
            .await
            .unwrap();
        let RecallOutcome::Notes(notes) = recalled else {
            panic!("note-level recall should not return chunks");
        };
        let linked_hit = notes
            .iter()
            .find(|hit| hit.note.id == linked.note.id)
            .expect("linked note");
        assert!(
            notes.iter().all(|hit| hit.note.id != unlinked.note.id),
            "unlinked note should stay out of recall: {notes:?}"
        );
        assert!(
            linked_hit
                .relevance_reasons
                .iter()
                .any(|reason| reason.contains("supports")),
            "reasons={:?}",
            linked_hit.relevance_reasons
        );
        assert!(notes.iter().any(|hit| hit.note.id == context_id));

        let (_chunk_vault, _chunk_data, chunked, _, _) = vault_with_indexed_chunks().await;
        let wide = chunked
            .search_chunks("zephyrquartz", 4_000, &[])
            .await
            .unwrap();
        let smallest = wide
            .chunks
            .iter()
            .map(|chunk| chunk.token_estimate)
            .min()
            .unwrap();
        let bounded = chunked
            .recall_relevant("zephyrquartz", &[], 10, Some(smallest))
            .await
            .unwrap();
        let RecallOutcome::Chunks(chunks) = bounded else {
            panic!("a token budget should return chunks");
        };
        let used: usize = chunks.iter().map(|chunk| chunk.token_estimate).sum();
        assert!(!chunks.is_empty());
        assert!(used <= smallest);
        assert!(chunks.len() < wide.chunks.len());
        assert!(chunks
            .iter()
            .all(|chunk| chunk.text.contains("zephyrquartz")));

        let too_small = chunked
            .recall_relevant("zephyrquartz", &[], 10, Some(smallest - 1))
            .await
            .unwrap();
        let RecallOutcome::Chunks(empty) = too_small else {
            panic!("a token budget should return chunks");
        };
        assert!(empty.is_empty());
    }

    #[tokio::test]
    async fn recall_token_budget_without_a_chunk_index_stays_note_level() {
        let (_vault, _data, core) = open_temp();
        let written = core
            .create_note(
                "Budget Note".into(),
                "zephyrquartz without chunks".into(),
                Vec::new(),
                "draft",
            )
            .await
            .unwrap();
        let recalled = core
            .recall_relevant("zephyrquartz", &[], 5, Some(50))
            .await
            .unwrap();
        let RecallOutcome::Notes(notes) = recalled else {
            panic!("a token budget with no chunk index stays on notes");
        };
        assert!(notes.iter().any(|hit| hit.note.id == written.note.id));
    }

    #[tokio::test]
    async fn edits_keep_the_other_lines_of_unparsable_frontmatter() {
        let vault = tempfile::TempDir::new().unwrap();
        let data = tempfile::TempDir::new().unwrap();
        let raw = "\
---
title: Custom Note
status: draft
tags:
\t- alpha
custom_key: keep-me
---

Original body about the dock.
";
        std::fs::write(vault.path().join("custom-note.md"), raw).unwrap();
        let core = Headless::open(vault.path().to_path_buf(), data.path().to_path_buf())
            .unwrap_or_else(|err| panic!("{err}"));
        let listed = core.list_notes().await.unwrap();
        let mut loaded = None;
        for meta in &listed {
            let note = core.get_note(&meta.id).await.unwrap();
            if note.content.contains("Original body about the dock") {
                loaded = Some(note);
                break;
            }
        }
        let loaded = loaded.expect("custom note missing from the vault");
        let id = loaded.id.clone();
        assert!(loaded.has_broken_frontmatter);

        let edited = core
            .update_note(
                &id,
                None,
                Some("Edited body about the dock.\n".into()),
                None,
                None,
            )
            .await
            .unwrap();
        assert_eq!(
            edited.note.content.trim_end(),
            "Edited body about the dock."
        );
        let preserved = std::fs::read_to_string(vault.path().join("custom-note.md")).unwrap();
        let block = frontmatter_block(&preserved);
        assert!(block.contains("custom_key: keep-me"));
        assert!(block.contains("\t- alpha"));
        assert!(preserved.contains("Edited body about the dock."));
        assert!(!preserved.contains("Original body about the dock."));
        assert!(edited.note.has_broken_frontmatter);

        let rewritten = core
            .update_note(&id, None, None, None, Some("canonical"))
            .await
            .unwrap();
        assert_eq!(rewritten.note.status, NoteStatus::Canonical);
        assert_eq!(
            rewritten.note.content.trim_end(),
            "Edited body about the dock."
        );
        let file =
            std::fs::read_to_string(vault.path().join(&rewritten.note.relative_path)).unwrap();
        assert!(file.contains("status: canonical") || file.contains("status: \"canonical\""));
        assert!(file.contains("Edited body about the dock."));
        assert!(file.contains("\t- alpha"));
        assert!(file.contains("custom_key: keep-me"));
    }

    #[tokio::test]
    async fn imports_claude_markdown_and_plain_text() {
        let (_vault, _data, core) = open_temp();
        let files = tempfile::TempDir::new().unwrap();

        let claude = files.path().join("claude.json");
        std::fs::write(
            &claude,
            r#"[{
                "uuid": "claude-1",
                "name": "Harbor Chat",
                "chat_messages": [
                    {"sender": "human", "text": "Where is the dock?"},
                    {"sender": "assistant", "text": "Beside the kelp."}
                ]
            }]"#,
        )
        .unwrap();
        let imported = core
            .import_conversation(claude.to_str().unwrap(), &[])
            .await
            .unwrap();
        assert_eq!(imported.platform, "claude");
        assert_eq!(imported.note_ids.len(), 1);
        assert!(imported.errors.is_empty());
        let chat = core.get_note(&imported.note_ids[0]).await.unwrap();
        assert_eq!(chat.status, NoteStatus::Evidence);
        assert_eq!(chat.migration_source.as_deref(), Some("mcp-import"));
        assert_eq!(
            chat.properties
                .get("source")
                .and_then(|value| value.as_str()),
            Some("claude")
        );
        assert_eq!(
            chat.properties
                .get("created_via")
                .and_then(|value| value.as_str()),
            Some("mcp-import")
        );
        assert!(chat.content.contains("Beside the kelp."));

        let skipped = core
            .import_conversation(claude.to_str().unwrap(), &["missing-id".into()])
            .await
            .unwrap();
        assert_eq!(skipped.platform, "claude");
        assert!(skipped.note_ids.is_empty());
        assert!(skipped.errors.is_empty());

        let markdown = files.path().join("field-guide.md");
        std::fs::write(
            &markdown,
            "# Field Guide\n\n## Dock\n\nThe harbor dock is wooden.\n\n## Kelp\n\nThe kelp bed is green.\n",
        )
        .unwrap();
        let sections = core
            .import_conversation(markdown.to_str().unwrap(), &[])
            .await
            .unwrap();
        assert_eq!(sections.platform, "document");
        assert!(sections.note_ids.len() >= 3, "ids={:?}", sections.note_ids);
        let bodies = note_bodies(&core, &sections.note_ids).await;
        assert!(bodies.iter().any(|body| body.contains("wooden")));
        assert!(bodies.iter().any(|body| body.contains("green")));
        assert!(bodies.iter().all(|body| !body.is_empty()));
        for id in &sections.note_ids {
            assert_eq!(
                core.get_note(id).await.unwrap().status,
                NoteStatus::Evidence
            );
        }

        let plain = files.path().join("plain-note.txt");
        std::fs::write(&plain, "A plain sentence about quartz pebbles.\n").unwrap();
        let text = core
            .import_conversation(plain.to_str().unwrap(), &[])
            .await
            .unwrap();
        assert_eq!(text.platform, "document");
        assert!(text.note_ids.len() >= 2, "ids={:?}", text.note_ids);
        let bodies = note_bodies(&core, &text.note_ids).await;
        assert!(bodies.iter().any(|body| body.contains("quartz pebbles")));
    }

    fn write_docx(path: &Path, paragraphs: &[&str]) {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        zip.start_file("word/document.xml", zip::write::FileOptions::default())
            .unwrap();
        let body = paragraphs
            .iter()
            .map(|text| {
                let text = quick_xml::escape::escape(*text);
                format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>")
            })
            .collect::<String>();
        write!(
            zip,
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}</w:body></w:document>"#
        )
        .unwrap();
        zip.finish().unwrap();
    }

    fn write_pdf_with_outline(path: &Path, lines: &[&str], outline: &[&str]) {
        use lopdf::{dictionary, Bookmark, Document, Object, Stream};
        let mut pdf = Document::with_version("1.5");
        let pages_id = pdf.new_object_id();
        let font_id = pdf.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Courier",
        });
        let text = lines
            .iter()
            .map(|line| format!("({line}) Tj 0 -20 Td "))
            .collect::<String>();
        let content_id = pdf.add_object(Stream::new(
            dictionary! {},
            format!("BT /F1 12 Tf 50 700 Td {text}ET").into_bytes(),
        ));
        let page_id = pdf.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id, "Contents" => content_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
        });
        pdf.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1,
            }),
        );
        for title in outline {
            pdf.add_bookmark(Bookmark::new(title.to_string(), [0.0; 3], 0, page_id), None);
        }
        let outline_id = pdf.build_outline().unwrap();
        let catalog_id = pdf.add_object(dictionary! {
            "Type" => "Catalog", "Pages" => pages_id, "Outlines" => outline_id,
        });
        pdf.trailer.set("Root", catalog_id);
        pdf.save(path).unwrap();
    }

    async fn imported_notes(core: &Headless, path: &Path) -> Vec<Note> {
        let imported = core
            .import_conversation(path.to_str().unwrap(), &[])
            .await
            .unwrap();
        assert!(imported.errors.is_empty(), "{:?}", imported.errors);
        let mut notes = Vec::new();
        for id in &imported.note_ids {
            notes.push(core.get_note(id).await.unwrap());
        }
        notes
    }

    #[tokio::test]
    async fn pdf_import_splits_at_the_file_outline() {
        let (_vault, _data, core) = open_temp();
        let files = tempfile::TempDir::new().unwrap();
        let pdf = files.path().join("report.pdf");
        write_pdf_with_outline(
            &pdf,
            &["background", "kelp grows", "findings", "docks rot"],
            &["background", "findings"],
        );

        let notes = imported_notes(&core, &pdf).await;
        let titles = notes.iter().map(|n| n.title.as_str()).collect::<Vec<_>>();
        assert_eq!(titles.len(), 3, "{titles:?}");
        assert!(titles[1].ends_with("background"), "{titles:?}");
        assert!(titles[2].ends_with("findings"), "{titles:?}");

        let headers = files.path().join("headers.pdf");
        write_pdf_with_outline(
            &headers,
            &["findings", "docks rot", "findings", "kelp grows"],
            &["findings"],
        );
        let notes = imported_notes(&core, &headers).await;
        assert_eq!(notes.len(), 2, "a repeated page header split its chapter");
        assert!(notes[1].content.contains("docks rot\nfindings\nkelp grows"));
    }

    #[tokio::test]
    async fn interview_import_keeps_its_provenance() {
        let (_vault, _data, core) = open_temp();
        let files = tempfile::TempDir::new().unwrap();
        let path = files.path().join("interview.txt");
        std::fs::write(&path, "Interviewer: Why?\nParticipant: Because.\n").unwrap();

        let note = &imported_notes(&core, &path).await[0];
        assert_eq!(note.properties["source_type"], "interview");
        assert_eq!(note.properties["speaker_role"], "mixed");
        assert_eq!(note.properties["created_via"], "mcp-import");
    }

    #[tokio::test]
    async fn every_document_line_survives_import() {
        let files = tempfile::TempDir::new().unwrap();

        let markdown = files.path().join("guide.md");
        let markdown_lines = [
            "Intro before any heading.",
            "# Guide",
            "## Setup",
            "- item",
            "    - nested item",
            "#hashtag line",
            "```sh",
            "# install step",
            "    indented code",
            "```",
            "## Empty at the end",
        ];
        std::fs::write(&markdown, markdown_lines.join("\n")).unwrap();

        let docx = files.path().join("notes.docx");
        let long_line = "This paragraph after a link is far too long to be a page title, so it is cut for the title but its full text has to stay in the body of the note as well.";
        let docx_lines = [
            "Intro before any link.",
            "https://example.com/first",
            long_line,
            "Body of the first page: R&D budget < 5.",
            "https://example.com/reference-one",
            "Reference One",
            "https://example.com/reference-two",
        ];
        write_docx(&docx, &docx_lines);

        let pdf = files.path().join("paper.pdf");
        let pdf_lines = [
            "Lead text.",
            "background",
            "kelp grows & R&D < 5 > 3 - \"ok\"",
            "Sources:",
            "background",
            "A cited work.",
        ];
        write_pdf_with_outline(&pdf, &pdf_lines, &["background"]);

        for (path, lines) in [
            (&markdown, &markdown_lines[..]),
            (&docx, &docx_lines[..]),
            (&pdf, &pdf_lines[..]),
        ] {
            let (_vault, _data, core) = open_temp();
            let notes = imported_notes(&core, path).await;
            let all = notes
                .iter()
                .map(|note| format!("{}\n{}", note.title, note.content))
                .collect::<String>();
            for line in lines {
                let expected = line.trim_start_matches("# ").trim_start_matches("## ");
                assert!(
                    all.contains(expected.trim_end_matches(':')),
                    "{path:?} lost {line:?}:\n{all}"
                );
            }
            let sections = notes.len() - 1;
            // md: lead, Guide, Setup, Empty; docx: lead, first page; pdf: lead, background, Sources.
            let expected = match path.extension().unwrap().to_str().unwrap() {
                "md" => 4,
                "docx" => 2,
                _ => 3,
            };
            assert_eq!(sections, expected, "{path:?}");
        }
    }

    #[tokio::test]
    async fn only_real_transcripts_and_known_exports_import_as_conversations() {
        let (_vault, _data, core) = open_temp();
        let files = tempfile::TempDir::new().unwrap();
        let write = |name: &str, content: &str| {
            let path = files.path().join(name);
            std::fs::write(&path, content).unwrap();
            path
        };

        let requirements = write(
            "requirements.txt",
            "Scope of the harbor app.\nUser: signs in with a badge.\nCustomer: pays per month.\n",
        );
        let imported = core
            .import_conversation(requirements.to_str().unwrap(), &[])
            .await
            .unwrap();
        assert_eq!(imported.platform, "document");
        let bodies = note_bodies(&core, &imported.note_ids).await;
        assert!(bodies
            .iter()
            .any(|body| body.contains("Scope of the harbor app.")));

        for (name, content) in [
            ("unknown.json", r#"{"random":"data"}"#),
            ("broken.json", r#"{"random":"#),
            ("no-chats.json", r#"{"meta":{"title":"x"}}"#),
            ("no-messages.json", r#"{"project":"x"}"#),
            (
                "empty-chat.json",
                r#"[{"uuid":"a","name":"x","chat_messages":[]}]"#,
            ),
        ] {
            let path = write(name, content);
            let result = core.import_conversation(path.to_str().unwrap(), &[]).await;
            assert!(result.is_err(), "{name}: {result:?}");
        }

        let interview = write(
            "interview.txt",
            "Harbor study, session 4\n\nInterviewer: How do you pick a dock?\nTeacher:\nI look at the wood.\n\nThen I look at the kelp.\n\nThe rest is habit.\n",
        );
        let notes = imported_notes(&core, &interview).await;
        assert_eq!(notes[0].properties["source"], "interview");
        assert!(notes[0]
            .content
            .contains("### Message 1: System\n\nHarbor study, session 4"));
        assert!(notes[0].content.contains("The rest is habit."));

        let exchanges = write(
            "me.txt",
            "Me: One?\nStudent: Yes.\nMe: Two?\nStudent: No.\n",
        );
        let notes = imported_notes(&core, &exchanges).await;
        assert_eq!(notes[0].properties["source"], "interview");
    }

    #[tokio::test]
    async fn repeated_imports_skip_what_the_vault_already_has() {
        let (_vault, _data, core) = open_temp();
        let files = tempfile::TempDir::new().unwrap();
        let import = |path: PathBuf| {
            let core = &core;
            async move {
                core.import_conversation(path.to_str().unwrap(), &[])
                    .await
                    .unwrap()
            }
        };

        let chatgpt = files.path().join("conversations.json");
        let chat = |id: &str| {
            format!(
                r#"{{{id}"title":"Dock","mapping":{{"m":{{"message":{{"content":{{"parts":["Hello"]}},"author":{{"role":"user"}}}}}}}}}}"#
            )
        };
        std::fs::write(
            &chatgpt,
            format!("[{},{}]", chat(r#""id":"c1","#), chat("")),
        )
        .unwrap();
        assert_eq!(import(chatgpt.clone()).await.note_ids.len(), 2);
        let again = import(chatgpt).await;
        assert!(again.note_ids.is_empty());
        assert!(again.warning.unwrap().contains("2 already imported"));

        // Exports without a conversation id.
        for (name, content) in [
            (
                "gemini.json",
                r#"{"project":"P","messages":[{"role":"user","content":"Hello"}]}"#,
            ),
            (
                "claude.json",
                r#"[{"name":"P","chat_messages":[{"sender":"human","text":"Hello"}]}]"#,
            ),
        ] {
            let path = files.path().join(name);
            std::fs::write(&path, content).unwrap();
            assert_eq!(import(path.clone()).await.note_ids.len(), 1, "{name}");
            assert!(import(path).await.note_ids.is_empty(), "{name}");
        }

        // Grok has no conversation id, and its export time changes with every export.
        let grok = files.path().join("grok.json");
        let export = |time: &str| {
            format!(
                r#"{{"meta":{{"title":"Kelp","exported_at":"{time}"}},"chats":[{{"type":"prompt","message":"Hi"}}]}}"#
            )
        };
        std::fs::write(&grok, export("2024-01-01 12:00:00")).unwrap();
        assert_eq!(import(grok.clone()).await.note_ids.len(), 1);
        std::fs::write(&grok, export("2024-02-02 12:00:00")).unwrap();
        assert!(import(grok).await.note_ids.is_empty());

        // A document id carries no content, so only identical text may be skipped.
        let report = files.path().join("report.docx");
        let paragraphs = |body| ["https://example.com/a", "Page Title", body];
        write_docx(&report, &paragraphs("The first report."));
        let mut ids = import(report.clone()).await.note_ids;
        write_docx(&report, &paragraphs("The second report."));
        ids.extend(import(report.clone()).await.note_ids);
        let bodies = note_bodies(&core, &ids).await;
        assert!(bodies.iter().any(|body| body.contains("The first report.")));
        assert!(bodies
            .iter()
            .any(|body| body.contains("The second report.")));
        assert!(import(report).await.note_ids.is_empty());
    }

    #[tokio::test]
    async fn an_edited_section_note_still_counts_as_imported() {
        let (_vault, _data, core) = open_temp();
        let files = tempfile::TempDir::new().unwrap();
        let guide = files.path().join("guide.md");
        std::fs::write(&guide, "# A\n\nfirst\n\n# B\n\nsecond\n").unwrap();
        let notes = imported_notes(&core, &guide).await;
        let edited = format!(
            "{}\n\n## Related Concepts\n\n- [[guide - A]]\n",
            notes[2].content
        );
        core.update_note(&notes[2].id, None, Some(edited), None, None)
            .await
            .unwrap();

        assert!(imported_notes(&core, &guide).await.is_empty());
        std::fs::write(&guide, "# A\n\nfirst\n\n# B\n\nsecond, corrected\n").unwrap();
        let again = imported_notes(&core, &guide).await;
        assert_eq!(again.len(), 1);
        assert!(again[0].content.contains("second, corrected"));
    }

    #[tokio::test]
    async fn adding_a_section_imports_only_that_section() {
        let (_vault, _data, core) = open_temp();
        let files = tempfile::TempDir::new().unwrap();
        let guide = files.path().join("guide.md");
        let rest = "# A\n\nfirst\n\n# B\n\nsecond\n\n# C\n\nthird\n";
        std::fs::write(&guide, rest).unwrap();
        assert_eq!(imported_notes(&core, &guide).await.len(), 4);

        std::fs::write(&guide, format!("# New\n\nadded\n\n{rest}")).unwrap();
        let titles = imported_notes(&core, &guide)
            .await
            .into_iter()
            .map(|note| note.title)
            .collect::<Vec<_>>();
        assert_eq!(titles, ["guide - New"]);
    }

    /// Earlier versions wrote bare titles, single spaces, the position in the id and no
    /// hash, and dropped the text before the first heading.
    #[tokio::test]
    async fn sections_imported_by_an_earlier_version_are_not_imported_again() {
        let (_vault, _data, core) = open_temp();
        let old_notes = [
            (
                "guide",
                "document-parent-d8ac2a5ecc8c98dd",
                None,
                "# guide\n\nImported from `guide.md` as section-level evidence notes.\n\n## Sections\n- [[Setup]]\n- [[Usage]]\n",
            ),
            (
                "Setup",
                "document-section-e41638cc12c37104",
                Some(0),
                "# Setup\n\nPart of: [[guide]]\nNext: [[Usage]]\n\n## Content\nRun it.\nindented\n",
            ),
            (
                "Usage",
                "document-section-d60aa79b45c40026",
                Some(1),
                "# Usage\n\nPart of: [[guide]]\nPrevious: [[Setup]]\n\n## Content\nUse it.\n",
            ),
        ];
        for (title, id, position, content) in old_notes {
            let mut properties = serde_json::json!({
                "source": "document", "source_file_name": "guide.md", "source_id": id
            });
            if let Some(position) = position {
                properties["section_index"] = position.into();
            }
            let draft = serde_json::json!({
                "title": title, "content": content, "properties": properties
            });
            let draft = serde_json::from_value(draft).unwrap();
            core.knowledge_store
                .write()
                .await
                .create_note(draft)
                .unwrap();
        }

        let files = tempfile::TempDir::new().unwrap();
        let guide = files.path().join("guide.md");
        let text = "Intro.\n\n# Setup\n\nRun   it.\n\n    indented\n\n# Usage\n\nUse it.\n";
        std::fs::write(&guide, text).unwrap();
        let titles = imported_notes(&core, &guide)
            .await
            .into_iter()
            .map(|note| note.title)
            .collect::<Vec<_>>();
        assert_eq!(titles, ["guide - Opening Text"]);
    }

    #[tokio::test]
    async fn a_note_imported_by_the_other_process_is_skipped() {
        let (vault, _data, core) = open_temp();
        let files = tempfile::TempDir::new().unwrap();
        let guide = files.path().join("guide.md");
        std::fs::write(&guide, "# A\n\nfirst\n").unwrap();

        let other_data = tempfile::TempDir::new().unwrap();
        let other = Headless::open(vault.path().to_path_buf(), other_data.path().to_path_buf())
            .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(imported_notes(&other, &guide).await.len(), 2);
        assert!(imported_notes(&core, &guide).await.is_empty());
    }

    #[tokio::test]
    async fn document_section_links_stay_inside_their_document() {
        let (_vault, _data, core) = open_temp();
        let files = tempfile::TempDir::new().unwrap();
        let mut last = Vec::new();
        for (name, body) in [("Alpha", "first"), ("Project Plan", "second")] {
            let path = files.path().join(format!("{name}.md"));
            std::fs::write(
                &path,
                format!("# Introduction\n\n{body}\n\n# {name}\n\n{body}\n"),
            )
            .unwrap();
            last = imported_notes(&core, &path).await;
        }

        let targets = core
            .get_outgoing(&last[0].id)
            .await
            .into_iter()
            .map(|(meta, _)| meta.id)
            .collect::<Vec<_>>();
        assert_eq!(targets, vec![last[1].id.clone(), last[2].id.clone()]);
    }

    #[tokio::test]
    async fn import_and_lookup_errors_do_not_write_a_note() {
        let (vault, _data, core) = open_temp();
        let missing = core
            .import_conversation("/tmp/grafyn-no-such-import-file.json", &[])
            .await
            .unwrap_err();
        assert!(missing.starts_with("Failed to read file:"), "{missing}");

        let empty = vault.path().join("blank.txt");
        std::fs::write(&empty, " \n\t\n").unwrap();
        let parsed = core
            .import_conversation(empty.to_str().unwrap(), &[])
            .await
            .unwrap_err();
        assert!(parsed.starts_with("Failed to parse content:"), "{parsed}");

        let err = core.get_note("missing-note").await.unwrap_err();
        assert!(err.starts_with("Note not found:"), "{err}");

        let created = core
            .create_note("Keep".into(), "original body".into(), Vec::new(), "draft")
            .await
            .unwrap();
        let rejected = core
            .update_note(&created.note.id, None, None, None, Some("published"))
            .await
            .unwrap_err();
        assert!(rejected.contains("Invalid status 'published'"));
        let still = core.get_note(&created.note.id).await.unwrap();
        assert_eq!(still.content, "original body");
        assert_eq!(still.status, NoteStatus::Draft);
        assert_eq!(core.list_notes().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn search_writer_is_free_whenever_no_write_is_running() {
        let (_vault, data, core) = open_temp();
        let data_path = data.path().to_path_buf();
        drop(SearchService::new(data_path.clone()).expect("the app can open its writer"));

        let written = core
            .create_note(
                "Harbor Note".into(),
                "kelp-anchor".into(),
                Vec::new(),
                "draft",
            )
            .await
            .unwrap();
        assert_eq!(written.warning, None);

        drop(SearchService::new(data_path.clone()).expect("the writer is free after a write"));
        let hits = SearchService::new_readonly(data_path)
            .unwrap()
            .search("kelp-anchor", 10)
            .unwrap();
        assert!(hits.iter().any(|hit| hit.note.id == written.note.id));
    }

    #[tokio::test]
    async fn an_import_commits_the_search_index_once() {
        let (_vault, data, core) = open_temp();
        let files = tempfile::TempDir::new().unwrap();
        let guide = files.path().join("guide.md");
        let sections = (0..5)
            .map(|n| format!("## Dock {n}\n\nThe harbor dock {n} is wooden.\n\n"))
            .collect::<String>();
        std::fs::write(&guide, format!("# Guide\n\n{sections}")).unwrap();

        let notes = imported_notes(&core, &guide).await;
        // Seven one-note commits leave seven segments; tantivy merges from eight up.
        assert_eq!(notes.len(), 7);
        let segments = tantivy::Index::open_in_dir(data.path().join("search_index"))
            .unwrap()
            .searchable_segment_ids()
            .unwrap();
        assert!(segments.len() < notes.len(), "{} segments", segments.len());
        for note in &notes[1..] {
            let hits = core.search_notes(&note.title, 10).await.unwrap();
            assert!(hits.iter().any(|hit| hit.note.id == note.id));
        }
    }

    #[tokio::test]
    async fn chunk_queries_release_the_graph_before_waiting_for_the_store() {
        use std::time::Duration;
        use tokio::time::timeout;

        let (_vault, _data, core, _, _) = vault_with_indexed_chunks().await;
        for recall in [false, true] {
            let mut query = Box::pin(async {
                if recall {
                    core.recall_relevant("zephyrquartz", &[], 5, Some(4_000))
                        .await
                        .map(drop)
                } else {
                    core.search_chunks("zephyrquartz", 4_000, &[])
                        .await
                        .map(drop)
                }
            });
            let store = core.knowledge_store.write().await;
            assert!(timeout(Duration::from_millis(200), &mut query)
                .await
                .is_err());
            // Every write tool takes the graph while it holds the store.
            assert!(
                timeout(Duration::from_secs(1), core.graph_index.write())
                    .await
                    .is_ok(),
                "deadlock, recall={recall}"
            );
            drop(store);
            query.await.unwrap();
        }
    }

    #[tokio::test]
    async fn readonly_opener_warns_that_search_stays_stale() {
        let vault = tempfile::TempDir::new().unwrap();
        let data = tempfile::TempDir::new().unwrap();
        let _app = SearchService::new(data.path().to_path_buf()).unwrap();
        let secondary = Headless::open(vault.path().to_path_buf(), data.path().to_path_buf())
            .unwrap_or_else(|err| panic!("{err}"));

        let written = secondary
            .create_note(
                "Locked Note".into(),
                "readonly-token body".into(),
                Vec::new(),
                "draft",
            )
            .await
            .unwrap();
        let warning = written.warning.expect("read-only search warns");
        assert!(warning.contains("stale until reindex"), "{warning}");
        assert_eq!(
            secondary.get_note(&written.note.id).await.unwrap().content,
            "readonly-token body"
        );
        let hits = secondary.search_notes("readonly-token", 10).await.unwrap();
        assert!(hits.iter().all(|hit| hit.note.id != written.note.id));
    }

    fn frontmatter_block(file: &str) -> &str {
        let rest = file
            .strip_prefix("---\n")
            .expect("file starts with frontmatter");
        let end = rest.find("\n---\n").expect("frontmatter closes");
        &rest[..end]
    }

    async fn note_bodies(core: &Headless, ids: &[String]) -> Vec<String> {
        let mut bodies = Vec::new();
        for id in ids {
            bodies.push(core.get_note(id).await.unwrap().content);
        }
        bodies
    }

    async fn vault_with_indexed_chunks(
    ) -> (tempfile::TempDir, tempfile::TempDir, Headless, Note, Note) {
        let (vault, data, core) = open_temp();
        let passage = |label: &str| {
            let words = (0..48)
                .map(|index| format!("{label}{index}"))
                .collect::<Vec<_>>()
                .join(" ");
            format!("{words} zephyrquartz")
        };
        let alpha = core
            .create_note(
                "Alpha Passage".into(),
                passage("alpha"),
                Vec::new(),
                "draft",
            )
            .await
            .unwrap()
            .note;
        let beta = core
            .create_note("Beta Passage".into(), passage("beta"), Vec::new(), "draft")
            .await
            .unwrap()
            .note;
        drop(core);

        {
            let mut chunks = ChunkIndex::new(data.path().to_path_buf()).unwrap();
            chunks.index_note_chunks(&alpha).unwrap();
            chunks.index_note_chunks(&beta).unwrap();
            chunks.commit().unwrap();
        }

        let reopened = Headless::open(vault.path().to_path_buf(), data.path().to_path_buf())
            .unwrap_or_else(|err| panic!("{err}"));
        (vault, data, reopened, alpha, beta)
    }

    #[tokio::test]
    async fn results_never_carry_text_of_another_vault_in_the_shared_index() {
        let (_vault, data, core) = open_temp();
        let stored = core
            .create_note(
                "Shared".into(),
                "own words about salaryfigure".into(),
                vec![],
                "draft",
            )
            .await
            .unwrap()
            .note;
        // The app switched vaults and refilled the index this server reads.
        let foreign = |id: &str| Note {
            id: id.to_string(),
            title: "Private".to_string(),
            content: "salaryfigure 90000 for client".to_string(),
            ..Default::default()
        };
        SearchService::new(data.path().to_path_buf())
            .unwrap()
            .reindex_all(&[foreign("private"), foreign(&stored.id)])
            .unwrap();
        for _ in 0..100 {
            let index = core.search_service.read().await;
            if index.search("client", 10).unwrap().len() == 2 {
                break;
            }
            drop(index);
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }

        let hits = core.search_notes("salaryfigure", 10).await.unwrap();
        let recalled = core
            .recall_relevant("salaryfigure", &[], 10, None)
            .await
            .unwrap();
        let RecallOutcome::Notes(recalled) = recalled else {
            panic!("expected notes");
        };

        let own = [(stored.id, "Shared".to_string(), stored.content)];
        assert_eq!(
            hits.into_iter()
                .map(|hit| (hit.note.id, hit.note.title, hit.snippet.unwrap()))
                .collect::<Vec<_>>(),
            own
        );
        assert_eq!(
            recalled
                .into_iter()
                .map(|hit| (hit.note.id, hit.note.title, hit.snippet))
                .collect::<Vec<_>>(),
            own
        );
    }

    #[tokio::test]
    async fn a_new_note_does_not_reuse_the_id_of_a_file_another_program_added() {
        let (vault, _data, core) = open_temp();
        std::fs::create_dir(vault.path().join("sub")).unwrap();
        std::fs::write(
            vault.path().join("sub/harbor.md"),
            "---\nnote_id: harbor\n---\n\nold note",
        )
        .unwrap();

        let created = core
            .create_note("Harbor".into(), "new note".into(), vec![], "draft")
            .await
            .unwrap();

        assert_ne!(created.note.id, "harbor");
        assert_eq!(core.get_note("harbor").await.unwrap().content, "old note");
    }
}
