use crate::models::note::{Note, NoteMeta, SearchResult};
use crate::services::canvas_block;
use crate::services::index_commit::commit_and_reload;
use crate::services::words::{cut_query, is_cjk, is_filler, pieces, register_tokenizer};
use anyhow::{Context, Result};
use std::path::PathBuf;
use tantivy::collector::TopDocs;
use tantivy::query::QueryParser;
use tantivy::schema::*;
use tantivy::{doc, Index, IndexReader, IndexWriter, ReloadPolicy};

/// `text` as bare words. Prose is not query syntax, where a colon or a lone bracket is
/// an error and `NOT` or `-word` excludes notes.
pub fn plain_query(text: &str) -> String {
    text.to_lowercase()
        .replace(|c: char| !c.is_alphanumeric(), " ")
}

/// True when `err` (from `SearchService::new` / `ChunkIndex::new`) means another
/// `IndexWriter` holds the directory's writer lock — e.g. the bundled grafyn-mcp
/// binary — rather than a damaged index. Callers must not delete the index then.
pub fn is_writer_lock_busy(err: &anyhow::Error) -> bool {
    // anyhow's downcast sees through `.context(...)` to the TantivyError underneath.
    matches!(
        err.downcast_ref::<tantivy::TantivyError>(),
        Some(tantivy::TantivyError::LockFailure(
            tantivy::directory::error::LockError::LockBusy,
            _
        ))
    )
}

/// Full-text search service using Tantivy
pub struct SearchService {
    index: Index,
    reader: IndexReader,
    writer: Option<IndexWriter>,
    // Field references
    id_field: Field,
    title_field: Field,
    content_field: Field,
    tags_field: Field,
    status_field: Field,
}

impl SearchService {
    pub fn new(data_path: PathBuf) -> Result<Self> {
        let index_path = data_path.join("search_index");
        std::fs::create_dir_all(&index_path)?;

        // Define schema
        let mut schema_builder = Schema::builder();

        let id_field = schema_builder.add_text_field("id", STRING | STORED);
        let title_field = schema_builder.add_text_field("title", TEXT | STORED);
        let content_field = schema_builder.add_text_field("content", TEXT | STORED);
        let tags_field = schema_builder.add_text_field("tags", TEXT | STORED);
        let status_field = schema_builder.add_text_field("status", STRING | STORED);

        let schema = schema_builder.build();

        // Open or create index
        let index = if index_path.join("meta.json").exists() {
            Index::open_in_dir(&index_path).context("Failed to open existing index")?
        } else {
            Index::create_in_dir(&index_path, schema.clone())
                .context("Failed to create new index")?
        };
        register_tokenizer(&index);

        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::OnCommitWithDelay)
            .try_into()
            .context("Failed to create index reader")?;

        let writer = index
            .writer(50_000_000)
            .context("Failed to create index writer")?;

        Ok(Self {
            index,
            reader,
            writer: Some(writer),
            id_field,
            title_field,
            content_field,
            tags_field,
            status_field,
        })
    }

    /// Open the search index in read-only mode (no writer lock acquired).
    ///
    /// This allows the MCP binary to coexist with a running Tauri app, since
    /// Tantivy only permits one IndexWriter per directory. In read-only mode,
    /// search queries work normally but index_note/remove_note/reindex_all are
    /// no-ops (they require the writer).
    pub fn new_readonly(data_path: PathBuf) -> Result<Self> {
        let index_path = data_path.join("search_index");

        // In read-only mode, the index must already exist
        if !index_path.join("meta.json").exists() {
            anyhow::bail!(
                "Search index not found at {}. Run the Grafyn app first to create it.",
                index_path.display()
            );
        }

        let index = Index::open_in_dir(&index_path)
            .context("Failed to open existing index in read-only mode")?;
        register_tokenizer(&index);

        let schema = index.schema();
        let id_field = schema.get_field("id").context("Missing id field")?;
        let title_field = schema.get_field("title").context("Missing title field")?;
        let content_field = schema
            .get_field("content")
            .context("Missing content field")?;
        let tags_field = schema.get_field("tags").context("Missing tags field")?;
        let status_field = schema.get_field("status").context("Missing status field")?;

        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::OnCommitWithDelay)
            .try_into()
            .context("Failed to create index reader")?;

        Ok(Self {
            index,
            reader,
            writer: None, // No writer — read-only mode
            id_field,
            title_field,
            content_field,
            tags_field,
            status_field,
        })
    }

    /// Give the writer lock back and stay open for searching. Waits for merges: dropping
    /// the writer cancels them, so one-note commits would pile up segments.
    #[allow(dead_code)] // only the MCP binary uses it; the Tauri binary shares this module
    pub fn release_writer(&mut self) {
        if let Some(writer) = self.writer.take() {
            let _ = writer.wait_merging_threads(); // tantivy logs a failed merge
        }
    }

    /// Whether this service has write capabilities (index updates).
    pub fn is_readonly(&self) -> bool {
        self.writer.is_none()
    }

    /// Index a note
    pub fn index_note(&mut self, note: &Note) -> Result<()> {
        let writer = self.writer.as_mut().context("Writer not available")?;

        // Delete existing document with this ID
        let term = tantivy::Term::from_field_text(self.id_field, &note.id);
        writer.delete_term(term);

        // Add new document
        writer.add_document(doc!(
            self.id_field => note.id.clone(),
            self.title_field => note.title.clone(),
            self.content_field => canvas_block::without_markers(&note.content),
            self.tags_field => note.tags.join(" "),
            self.status_field => note.status.to_string(),
        ))?;

        Ok(())
    }

    /// Remove a note from the index
    pub fn remove_note(&mut self, note_id: &str) -> Result<()> {
        let writer = self.writer.as_mut().context("Writer not available")?;
        let term = tantivy::Term::from_field_text(self.id_field, note_id);
        writer.delete_term(term);
        Ok(())
    }

    /// Commit pending changes and reload the reader.
    ///
    /// The reader uses `ReloadPolicy::OnCommitWithDelay`, which reloads
    /// asynchronously on a background thread after commit — there's no
    /// guarantee a `search()` immediately following `commit()` sees the new
    /// segment. Reloading synchronously here closes that race so a note is
    /// guaranteed searchable as soon as `commit()` returns (mirrors
    /// `ChunkIndex::commit()`, which already does this).
    pub fn commit(&mut self) -> Result<()> {
        if let Some(writer) = self.writer.as_mut() {
            commit_and_reload(writer, &self.reader)?;
        }
        Ok(())
    }

    /// Reindex all notes
    pub fn reindex_all(&mut self, notes: &[Note]) -> Result<()> {
        // Read-only (another process owns the writer): its index is served as-is,
        // so boot and rebuild_all_indexes must not fail here.
        let Some(writer) = self.writer.as_mut() else {
            log::warn!("Search index is read-only; skipping reindex of {} notes", notes.len());
            return Ok(());
        };

        // Clear existing index
        writer.delete_all_documents()?;

        // Index all notes
        for note in notes {
            writer.add_document(doc!(
                self.id_field => note.id.clone(),
                self.title_field => note.title.clone(),
                self.content_field => canvas_block::without_markers(&note.content),
                self.tags_field => note.tags.join(" "),
                self.status_field => note.status.to_string(),
            ))?;
        }

        // Route through commit() so the reader is reloaded synchronously.
        self.commit()
    }

    /// Search notes by query string
    pub fn search(&self, query_str: &str, limit: usize) -> Result<Vec<SearchResult>> {
        let searcher = self.reader.searcher();

        // Parse query across title and content fields
        let query_parser =
            QueryParser::for_index(&self.index, vec![self.title_field, self.content_field]);

        let query = query_parser
            .parse_query(&cut_query(query_str))
            .or_else(|_| query_parser.parse_query(&cut_query(&plain_query(query_str))))
            .context("Failed to parse query")?;

        let top_docs = searcher
            .search(&query, &TopDocs::with_limit(limit.max(1)))
            .context("Search failed")?;

        let mut results = Vec::new();

        for (score, doc_address) in top_docs {
            let doc: TantivyDocument = searcher.doc(doc_address)?;

            let id = doc
                .get_first(self.id_field)
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();

            let title = doc
                .get_first(self.title_field)
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();

            let content = doc
                .get_first(self.content_field)
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();

            let tags: Vec<String> = doc
                .get_first(self.tags_field)
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .split_whitespace()
                .map(String::from)
                .collect();

            let status = doc
                .get_first(self.status_field)
                .and_then(|v| v.as_str())
                .unwrap_or("draft")
                .parse()
                .unwrap_or_default();

            // Create snippet from content
            let snippet = create_snippet(&content, query_str, 150);

            results.push(SearchResult {
                note: NoteMeta {
                    id,
                    title,
                    relative_path: String::new(),
                    aliases: Vec::new(),
                    status,
                    tags,
                    created_at: chrono::Utc::now(), // Not stored in index
                    updated_at: chrono::Utc::now(),
                    schema_version: crate::models::note::CURRENT_NOTE_SCHEMA_VERSION,
                    migration_source: None,
                },
                score,
                snippet: Some(snippet),
            });
        }

        Ok(results)
    }

    /// Find notes similar to a given note (by content overlap)
    pub fn find_similar(
        &self,
        note_id: &str,
        content: &str,
        limit: usize,
    ) -> Result<Vec<SearchResult>> {
        // Use important words from the content as a query
        let query_words: Vec<&str> = content
            .split_whitespace()
            .flat_map(|w| {
                if w.contains(is_cjk) {
                    pieces(w).filter(|piece| !is_filler(piece)).collect()
                } else {
                    vec![w]
                }
            })
            .filter(|w| w.len() > 4) // Skip short words
            .take(20) // Use first 20 significant words
            .collect();

        if query_words.is_empty() {
            return Ok(Vec::new());
        }

        let query_str = plain_query(&query_words.join(" "));
        let mut results = self.search(&query_str, limit + 1)?;

        // Filter out the source note
        results.retain(|r| r.note.id != note_id);
        results.truncate(limit);

        Ok(results)
    }
}

/// Create a text snippet around matching terms.
///
/// All offsets are in chars (not bytes) so non-ASCII content can't displace
/// the window or split a codepoint.
pub(crate) fn create_snippet(content: &str, query: &str, max_len: usize) -> String {
    let chars: Vec<char> = content.chars().collect();
    let content_lower = content.to_lowercase();
    let query_lower = query.to_lowercase();
    let cut = if query.contains(is_cjk) {
        cut_query(&plain_query(query))
    } else {
        String::new()
    };

    // Char index of the first occurrence of any query term.
    // shortcut: assumes lowercasing keeps char count (true except rare chars like 'İ'); drift is a few chars.
    let best_pos = query_lower
        .split_whitespace()
        .chain(cut.split_whitespace().filter(|pair| !is_filler(pair)))
        .chain(cut.split_whitespace())
        .find_map(|term| content_lower.find(term))
        .map(|byte_pos| content_lower[..byte_pos].chars().count().min(chars.len()))
        .unwrap_or(0);

    // Extract snippet around the match
    let start = best_pos.saturating_sub(max_len / 2);
    let end = (start + max_len).min(chars.len());

    let mut snippet: String = chars[start..end].iter().collect();

    // Add ellipsis if truncated
    if start > 0 {
        snippet = format!("...{}", snippet.trim_start());
    }
    if end < chars.len() {
        snippet = format!("{}...", snippet.trim_end());
    }

    snippet
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::note::NoteStatus;
    use tempfile::{tempdir, TempDir};

    fn note(id: &str, content: &str) -> Note {
        Note {
            id: id.to_string(),
            title: id.to_string(),
            content: content.to_string(),
            relative_path: format!("{}.md", id),
            status: NoteStatus::Draft,
            ..Default::default()
        }
    }

    #[test]
    fn search_with_zero_limit_returns_results_instead_of_panicking() {
        let tmp = TempDir::new().unwrap();
        let mut search = SearchService::new(tmp.path().to_path_buf()).unwrap();
        search
            .index_note(&note("a", "quantum entanglement"))
            .unwrap();
        search.commit().unwrap();

        let results = search.search("quantum", 0).unwrap();
        assert_eq!(results.len(), 1);
    }

    #[test]
    fn reindex_all_is_immediately_searchable() {
        let tmp = TempDir::new().unwrap();
        let mut search = SearchService::new(tmp.path().to_path_buf()).unwrap();
        search
            .reindex_all(&[note("a", "photosynthesis"), note("b", "mitochondria")])
            .unwrap();
        assert_eq!(search.search("photosynthesis", 5).unwrap().len(), 1);
    }

    #[test]
    fn snippet_centers_on_match_in_non_ascii_content() {
        // 100 two-byte chars before the match: byte offset 200, char offset 100.
        let content = format!("{}target word here", "é".repeat(100));
        let snippet = create_snippet(&content, "target", 20);
        assert!(snippet.contains("target"), "snippet was {snippet:?}");
        assert!(snippet.starts_with("..."));
    }

    #[test]
    fn snippet_handles_multibyte_without_match() {
        let content = "日本語のテキスト".repeat(50);
        let snippet = create_snippet(&content, "missing", 10);
        assert_eq!(snippet, format!("{}...", "日本語のテキスト日本"));
    }

    #[test]
    fn writer_lock_contention_is_classified_and_leaves_index_intact() {
        let dir = tempdir().unwrap();
        let data = dir.path().to_path_buf();
        let holder = SearchService::new(data.clone()).unwrap(); // stands in for grafyn-mcp

        let err = SearchService::new(data.clone()).err().expect("second writer must fail");
        assert!(is_writer_lock_busy(&err), "unexpected error: {err:#}");
        assert!(data.join("search_index").join("meta.json").exists());

        let readonly = SearchService::new_readonly(data.clone()).unwrap();
        assert!(readonly.is_readonly());
        drop(holder);
    }

    #[test]
    fn non_lock_errors_are_not_classified_as_lock_busy() {
        assert!(!is_writer_lock_busy(&anyhow::anyhow!("corrupt meta.json")));
    }

    #[test]
    fn readonly_reindex_is_a_noop() {
        let dir = tempdir().unwrap();
        let data = dir.path().to_path_buf();
        let _holder = SearchService::new(data.clone()).unwrap();
        let mut readonly = SearchService::new_readonly(data).unwrap();
        assert!(readonly.reindex_all(&[]).is_ok());
    }

    #[test]
    fn unparsable_text_still_searches_and_valid_syntax_keeps_working() {
        let tmp = TempDir::new().unwrap();
        let mut search = SearchService::new(tmp.path().to_path_buf()).unwrap();
        search
            .reindex_all(&[
                note("a", "The project plan covers pricing"),
                note("b", "Zebra stripes"),
            ])
            .unwrap();
        let ids = |query: &str| {
            search
                .search(query, 5)
                .map(|hits| hits.into_iter().map(|hit| hit.note.id).collect::<Vec<_>>())
                .unwrap_or_else(|error| vec![format!("{error:#}")])
        };

        for query in ["Project: plan", "\"project plan", "(pricing", "https://x.y/pricing"] {
            assert_eq!(ids(query), ["a"], "{query}");
        }
        assert_eq!(ids("\"project plan\""), ["a"]);
        assert!(ids("\"plan project\"").is_empty());
        assert!(ids("pricing -project").is_empty());
    }

    fn cjk_index(tmp: &TempDir) -> SearchService {
        let mut search = SearchService::new(tmp.path().to_path_buf()).unwrap();
        search
            .reindex_all(&[
                note(
                    "zh",
                    "关于知识管理的一点想法：先把读书笔记整理成卡片。喝茶。",
                ),
                note("ja", "コーヒーの淹れ方。お湯は九十度、豆は二十グラム。"),
                note("ko", "프로젝트 예산을 다시 계산했습니다."),
                note("en", "Budget for the iPhone手机 launch"),
            ])
            .unwrap();
        search
    }

    #[test]
    fn cjk_text_is_found_by_word_question_phrase_and_character() {
        let tmp = TempDir::new().unwrap();
        let search = cjk_index(&tmp);
        let readonly = SearchService::new_readonly(tmp.path().to_path_buf()).unwrap();
        let ids = |query: &str| -> Vec<String> {
            let found = |service: &SearchService| -> Vec<String> {
                let hits = service.search(query, 5).unwrap();
                hits.into_iter().map(|hit| hit.note.id).collect()
            };
            assert_eq!(found(&readonly), found(&search), "{query}");
            found(&search)
        };
        for (query, id) in [
            ("知识", "zh"),
            ("知识管理怎么做", "zh"),
            ("知识管理: 怎么做", "zh"),
            ("\"知识管理\"", "zh"),
            ("知识管理怎么做 -手机", "zh"),
            ("知识管理怎么做 'x'", "zh"),
            ("茶怎么泡", "zh"),
            ("茶", "zh"),
            ("コーヒー", "ja"),
            ("コーヒーの作り方は？", "ja"),
            ("예산", "ko"),
            ("프로젝트를", "ko"),
            ("手机", "en"),
            ("iphone", "en"),
        ] {
            assert_eq!(ids(query).first().map(String::as_str), Some(id), "{query}");
        }
        assert!(ids("\"知识整理\"").is_empty());
        assert!(ids("理知").is_empty());
        assert!(ids("budget -手机").is_empty());
    }

    #[test]
    fn cjk_snippet_is_at_the_match() {
        let content = format!(
            "{}旅行预算是三千元。{}",
            "我怎么知道。".repeat(50),
            "其他。".repeat(50)
        );
        for query in ["旅行预算怎么定", "\"旅行预算\"", "预算"] {
            let snippet = create_snippet(&content, query, 30);
            assert!(snippet.contains("预算"), "{query}: {snippet}");
        }
    }

    #[test]
    fn find_similar_uses_pieces_of_cjk_text() {
        let tmp = TempDir::new().unwrap();
        let search = cjk_index(&tmp);
        let similar = search.find_similar("source", "我的知识管理怎么越做越乱", 5).unwrap();
        assert_eq!(similar[0].note.id, "zh");
        assert_eq!(similar.len(), 1);
    }

    #[test]
    fn find_similar_reads_markdown_as_prose() {
        let tmp = TempDir::new().unwrap();
        let mut search = SearchService::new(tmp.path().to_path_buf()).unwrap();
        search
            .reindex_all(&[note("other", "Pricing tiers we could offer")])
            .unwrap();

        for content in [
            "# Decision: pricing tiers [[Offer Plan]] (draft",
            "pricing tiers -offer",
        ] {
            let similar = search.find_similar("source", content, 5).unwrap();
            assert_eq!(similar.len(), 1, "{content}");
        }
    }
}
