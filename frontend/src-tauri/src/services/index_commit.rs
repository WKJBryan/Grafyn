//! Shared search-index-commit primitives used by BOTH the Tauri desktop app
//! (`main.rs` / `commands/mod.rs`) and the standalone MCP binary
//! (`headless.rs`, reached from `mcp.rs` / `mcp_tools.rs`).
//!
//! Both binaries share the `services/` module tree verbatim (each declares
//! its own `mod services;` pointing at the same directory — see `main.rs`
//! and `mcp.rs`), so a plain function here compiles into both without any
//! feature-gating, as long as it depends only on other `services`/`models`
//! types and never on `AppState`, `tauri::State`, or anything Tauri-specific.
//!
//! Covers only the search index: grafyn-mcp never writes the chunk index.
use crate::models::note::Note;
use crate::services::atomic_io::retry_while_locked;
use crate::services::search::SearchService;
use tantivy::directory::error::OpenReadError;
use tantivy::{IndexReader, IndexWriter, TantivyError};

/// Indexes a single note into `search`.
///
/// A no-op (returns `Ok(())` without touching the index) when `search` is in
/// read-only mode — the Tauri app's fallback when another process still holds
/// the Tantivy writer lock after its startup retries (`open_index` in
/// `main.rs`). The MCP binary only gets here with a writer it opened for the
/// one write.
///
/// Does NOT call `search.commit()` — batched call sites (e.g. Tauri's
/// `commit_note_writes`, which indexes several notes before committing once)
/// need to control exactly when the commit happens. Call [`commit_search`]
/// when the caller is done indexing for this batch.
pub fn index_note_for_search(search: &mut SearchService, note: &Note) -> Result<(), String> {
    if search.is_readonly() {
        return Ok(());
    }
    search.index_note(note).map_err(|error| error.to_string())
}

/// Removes a single note from `search` by id. Same read-only no-op and
/// commit-is-separate contract as [`index_note_for_search`].
pub fn remove_note_for_search(search: &mut SearchService, note_id: &str) -> Result<(), String> {
    if search.is_readonly() {
        return Ok(());
    }
    search
        .remove_note(note_id)
        .map_err(|error| error.to_string())
}

/// Commits pending index writes and reloads the reader so they're
/// immediately searchable. A no-op when `search` is in read-only mode (there
/// is no writer to commit).
pub fn commit_search(search: &mut SearchService) -> Result<(), String> {
    if search.is_readonly() {
        return Ok(());
    }
    search.commit().map_err(|error| error.to_string())
}

/// Commit a Tantivy index and reload its reader, so the change is searchable on return.
///
/// Tantivy publishes a commit by renaming a file over `meta.json` and does not retry when
/// Windows reports it locked. Its writer keeps the finished work, so committing again is safe.
pub(super) fn commit_and_reload(
    writer: &mut IndexWriter,
    reader: &IndexReader,
) -> tantivy::Result<()> {
    retry_while_locked(
        || {
            writer.commit()?;
            reader.reload()
        },
        |error| match error {
            TantivyError::IoError(error) => Some(error.as_ref()),
            TantivyError::OpenReadError(OpenReadError::IoError { io_error, .. }) => {
                Some(io_error.as_ref())
            }
            _ => None,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::note::{NoteStatus, CURRENT_NOTE_SCHEMA_VERSION};
    use std::collections::HashMap;
    use tempfile::tempdir;

    fn make_note(id: &str, title: &str) -> Note {
        let now = chrono::Utc::now();
        Note {
            id: id.to_string(),
            title: title.to_string(),
            content: format!("Content of {}", title),
            relative_path: format!("{}.md", id),
            aliases: Vec::new(),
            status: NoteStatus::Draft,
            tags: Vec::new(),
            created_at: now,
            updated_at: now,
            schema_version: CURRENT_NOTE_SCHEMA_VERSION,
            migration_source: None,
            parsed_links: Vec::new(),
            properties: HashMap::new(),
            ..Default::default()
        }
    }

    #[test]
    fn index_note_for_search_makes_note_searchable_after_commit() {
        let data_dir = tempdir().expect("temp dir should be created");
        let mut search =
            SearchService::new(data_dir.path().to_path_buf()).expect("search service should init");

        let note = make_note("note-1", "Shared Helper Topic");
        index_note_for_search(&mut search, &note).expect("index should succeed");
        commit_search(&mut search).expect("commit should succeed");

        let results = search
            .search("Shared Helper Topic", 10)
            .expect("search should not error");
        assert!(results.iter().any(|r| r.note.id == "note-1"));
    }

    #[cfg(windows)]
    #[test]
    fn a_commit_waits_for_a_scanner_that_briefly_holds_the_index() {
        use crate::services::atomic_io::ON_LOCKED_ATTEMPT;
        use std::os::windows::fs::OpenOptionsExt;

        let data_dir = tempdir().expect("temp dir should be created");
        let mut search =
            SearchService::new(data_dir.path().to_path_buf()).expect("search service should init");
        index_note_for_search(&mut search, &make_note("note-1", "Scanned Topic")).unwrap();

        let meta = data_dir.path().join("search_index").join("meta.json");
        // Tantivy's own watcher may be reading the file.
        let open_exclusively = || {
            let mut options = std::fs::OpenOptions::new();
            options.read(true).share_mode(0).open(&meta)
        };
        let held = retry_while_locked(open_exclusively, |error| Some(error))
            .expect("meta.json should open");
        ON_LOCKED_ATTEMPT.set(Some(Box::new(move || drop(held))));

        commit_search(&mut search).expect("commit should wait for the scanner");
        assert!(ON_LOCKED_ATTEMPT.take().is_none(), "never met the lock");
        assert_eq!(search.search("Scanned Topic", 10).unwrap().len(), 1);
    }

    #[test]
    fn remove_note_for_search_drops_note_from_results() {
        let data_dir = tempdir().expect("temp dir should be created");
        let mut search =
            SearchService::new(data_dir.path().to_path_buf()).expect("search service should init");

        let note = make_note("note-2", "Removable Helper Topic");
        index_note_for_search(&mut search, &note).expect("index should succeed");
        commit_search(&mut search).expect("commit should succeed");

        remove_note_for_search(&mut search, "note-2").expect("remove should succeed");
        commit_search(&mut search).expect("commit should succeed");

        let results = search
            .search("Removable Helper Topic", 10)
            .expect("search should not error");
        assert!(!results.iter().any(|r| r.note.id == "note-2"));
    }

    #[test]
    fn readonly_search_service_is_a_no_op_instead_of_erroring() {
        let data_dir = tempdir().expect("temp dir should be created");
        // A readonly SearchService requires an existing index — create one
        // first via a writable instance, then reopen readonly.
        {
            let mut writer = SearchService::new(data_dir.path().to_path_buf())
                .expect("search service should init");
            writer.commit().expect("initial commit should succeed");
        }

        let mut readonly = SearchService::new_readonly(data_dir.path().to_path_buf())
            .expect("readonly search service should open");

        let note = make_note("note-3", "Readonly Helper Topic");
        assert!(index_note_for_search(&mut readonly, &note).is_ok());
        assert!(remove_note_for_search(&mut readonly, "note-3").is_ok());
        assert!(commit_search(&mut readonly).is_ok());
    }
}
