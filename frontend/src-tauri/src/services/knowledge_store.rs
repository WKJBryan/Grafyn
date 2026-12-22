use crate::models::note::{
    Note, NoteCreate, NoteFrontmatter, NoteMeta, NoteUpdate, ParsedLink, RelationType,
    CURRENT_NOTE_SCHEMA_VERSION,
};
use crate::services::atomic_io::write_atomic;
use crate::services::note_versions::{self, NoteVersion};
use crate::services::twin::shared::fnv1a64;
use anyhow::{Context, Result};
use chrono::Utc;
use gray_matter::{
    engine::{Engine, YAML},
    Matter,
};
use lazy_static::lazy_static;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

lazy_static! {
    /// Regex for extracting typed wikilinks: [[Target]] (relation_type)
    static ref TYPED_WIKILINK_REGEX: Regex =
        Regex::new(r"\[\[([^\]|]+)(?:\|[^\]]+)?\]\]\s*(?:\((\w+)\))?").unwrap();
    /// Regex for extracting relative markdown links like [text](../note.md)
    static ref MARKDOWN_LINK_REGEX: Regex =
        Regex::new(r"\[[^\]]+\]\(([^)]+?\.md(?:#[^)]+)?)\)").unwrap();
    /// First markdown H1 heading.
    static ref H1_REGEX: Regex = Regex::new(r"(?m)^\#\s+(.+?)\s*$").unwrap();
    /// Inline hashtags. A `#` after one of the excluded characters is a link target
    /// (`(#part)`, `[[#Part]]`), a character entity (`&#x27;`) or a heading.
    static ref HASHTAG_REGEX: Regex =
        Regex::new(r"(?m)(?:^|[^\w/(\[&#])#([A-Za-z][\w/-]+)").unwrap();
    /// Fenced and inline code (same patterns as link_discovery::clean_markdown).
    static ref FENCED_CODE_REGEX: Regex = Regex::new(r"(?s)```.*?```").unwrap();
    static ref INLINE_CODE_REGEX: Regex = Regex::new(r"`[^`]+`").unwrap();
}

/// Inserts `key -> id` unless a note with a smaller id already owns the key.
fn insert_first_wins(index: &mut HashMap<String, String>, key: String, id: &str) {
    match index.get(&key) {
        Some(existing) if existing.as_str() <= id => {}
        _ => {
            index.insert(key, id.to_string());
        }
    }
}

/// Removes fenced and inline code so link and tag syntax inside code samples is ignored.
fn strip_code(content: &str) -> String {
    let without_fences = FENCED_CODE_REGEX.replace_all(content, " ");
    INLINE_CODE_REGEX
        .replace_all(&without_fences, " ")
        .into_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct OverlayNoteData {
    #[serde(default)]
    aliases: Vec<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    schema_version: Option<u32>,
    #[serde(default)]
    migration_source: Option<String>,
    #[serde(default)]
    properties: HashMap<String, Value>,
}

#[cfg(test)]
thread_local! {
    pub(crate) static NOTE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// File (mtime, length) as reported by the directory listing.
type FileStamp = (Option<std::time::SystemTime>, u64);

#[derive(Debug, Clone)]
struct CachedNote {
    note: Note,
    stamp: FileStamp,
    file_created: Option<std::time::SystemTime>,
    overlay_stamp: Option<FileStamp>,
}

/// Service for managing markdown notes with YAML frontmatter and migration overlays.
#[derive(Debug, Clone)]
pub struct KnowledgeStore {
    vault_path: PathBuf,
    overlay_notes_dir: PathBuf,
    overlays_apply: bool,
    versions_root: PathBuf,
    /// In-memory cache of note metadata, kept in sync with disk.
    meta_cache: Vec<NoteMeta>,
    /// Parsed notes by file path; `refresh_cache` re-reads only files whose stamp moved.
    note_cache: HashMap<PathBuf, CachedNote>,
    path_index: HashMap<String, PathBuf>,
    title_index: HashMap<String, String>,
    alias_index: HashMap<String, String>,
    relative_path_index: HashMap<String, String>,
    /// Ids whose files `refresh_cache` re-read or found missing, until a hub sync
    /// carries them into the search and chunk indexes.
    externally_changed: HashSet<String>,
}

impl KnowledgeStore {
    pub fn new(vault_path: PathBuf, data_path: PathBuf) -> Self {
        if let Err(error) = std::fs::create_dir_all(&vault_path) {
            log::error!(
                "Failed to create vault directory {}: {}",
                vault_path.display(),
                error
            );
        }

        let overlay_notes_dir = data_path
            .join("vault_migration")
            .join("overlay")
            .join("notes");

        let mut store = Self {
            overlays_apply: overlays_belong_to(&overlay_notes_dir, &vault_path),
            vault_path,
            overlay_notes_dir,
            versions_root: data_path.join("note_versions"),
            meta_cache: Vec::new(),
            note_cache: HashMap::new(),
            path_index: HashMap::new(),
            title_index: HashMap::new(),
            alias_index: HashMap::new(),
            relative_path_index: HashMap::new(),
            externally_changed: HashSet::new(),
        };
        store.refresh_cache();
        // Whoever opens a vault indexes all of it.
        store.externally_changed.clear();
        store
    }

    /// Update the vault path at runtime (e.g., after settings change).
    pub fn set_vault_path(&mut self, vault_path: PathBuf) {
        if let Err(error) = std::fs::create_dir_all(&vault_path) {
            log::error!(
                "Failed to create vault directory {}: {}",
                vault_path.display(),
                error
            );
        }
        self.overlays_apply = overlays_belong_to(&self.overlay_notes_dir, &vault_path);
        self.vault_path = vault_path;
        self.refresh_cache();
        self.externally_changed.clear();
    }

    pub(crate) fn take_externally_changed(&mut self) -> HashSet<String> {
        std::mem::take(&mut self.externally_changed)
    }

    /// Rebuild the metadata cache and lookups from disk. Walks the vault (and the
    /// overlay dir) for stamps, but only re-reads/parses files whose note or
    /// overlay stamp changed since the last refresh.
    /// shortcut: an external rewrite with identical mtime and length is missed until
    /// that file's stamp moves again; this process's own writes evict explicitly.
    pub(crate) fn refresh_cache(&mut self) {
        let overlay_stamps = self.overlay_stamps();
        let mut previous = std::mem::take(&mut self.note_cache);
        let mut cache = HashMap::with_capacity(previous.len());

        for entry in WalkDir::new(&self.vault_path)
            .min_depth(1)
            .into_iter()
            .filter_map(|entry| entry.ok())
        {
            if !entry.file_type().is_file() {
                continue;
            }

            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("md") {
                continue;
            }

            if self.is_reserved_program_path(path) {
                continue;
            }

            let meta = entry.metadata().ok();
            let stamp = meta.as_ref().map(|meta| (meta.modified().ok(), meta.len()));
            if let Some(cached) = previous.remove(path) {
                if Some(cached.stamp) == stamp
                    && overlay_stamps.get(&cached.note.id) == cached.overlay_stamp.as_ref()
                {
                    cache.insert(path.to_path_buf(), cached);
                    continue;
                }
                // The edit may have given the file another id.
                self.externally_changed.insert(cached.note.id);
            }

            match self.read_note_file(path, None) {
                Ok(note) => {
                    self.externally_changed.insert(note.id.clone());
                    let overlay_stamp = overlay_stamps.get(&note.id).copied();
                    cache.insert(
                        path.to_path_buf(),
                        CachedNote {
                            note,
                            // An unknown stamp never matches again, so the file is re-read next time.
                            stamp: stamp.unwrap_or((None, u64::MAX)),
                            file_created: meta.as_ref().and_then(creation_time),
                            overlay_stamp,
                        },
                    );
                }
                Err(error) => {
                    log::warn!(
                        "Failed to read markdown note '{}': {}",
                        path.display(),
                        error
                    );
                }
            }
        }

        self.externally_changed
            .extend(previous.into_values().map(|cached| cached.note.id));
        self.note_cache = cache;
        self.rebuild_lookups();
    }

    /// Leaves an id that several files share with the file that already had it and gives
    /// the others their own, so no edit or delete can land on another note's file.
    fn separate_shared_ids(&mut self) {
        let mut owners = self
            .note_cache
            .iter()
            .map(|(path, cached)| (cached.note.id.clone(), path.clone()))
            .collect::<Vec<_>>();
        // Without a known owner the older file wins, then the shorter path: a copy is
        // younger and its name is usually the longer one.
        owners.sort_by_cached_key(|(id, path)| {
            let is_owner = self.path_index.get(id) == Some(path);
            let created = self.note_cache[path].file_created;
            let path_len = path.as_os_str().len();
            (id.clone(), !is_owner, created, path_len, path.clone())
        });
        let mut taken = HashSet::new();
        for (shared_id, path) in owners {
            let mut id = shared_id.clone();
            while !taken.insert(id.clone()) {
                let relative_path = &self.note_cache[&path].note.relative_path;
                id = format!("{id}-{:016x}", fnv1a64(relative_path));
            }
            if id == shared_id {
                continue;
            }
            self.externally_changed.insert(id.clone());
            // Re-read rather than rename: the parse merged the overlay of the shared id.
            match self.read_cached_note(&path, &id) {
                Some(cached) => self.note_cache.insert(path, cached),
                None => self.note_cache.remove(&path),
            };
        }
    }

    /// Rebuilds the id/title/alias/path lookups from `note_cache`. Sorted by id
    /// with first-wins, matching `GraphIndex`'s duplicate-title rule.
    fn rebuild_lookups(&mut self) {
        self.separate_shared_ids();
        self.path_index.clear();
        self.title_index.clear();
        self.alias_index.clear();
        self.relative_path_index.clear();

        let mut entries = self.note_cache.iter().collect::<Vec<_>>();
        entries.sort_by(|(_, left), (_, right)| left.note.id.cmp(&right.note.id));
        let mut notes = Vec::with_capacity(entries.len());
        for (path, cached) in entries {
            let note = &cached.note;
            self.path_index.insert(note.id.clone(), path.clone());
            self.relative_path_index
                .insert(normalize_lookup_key(&note.relative_path), note.id.clone());
            self.title_index
                .entry(normalize_lookup_key(&note.title))
                .or_insert_with(|| note.id.clone());
            for alias in &note.aliases {
                self.alias_index
                    .entry(normalize_lookup_key(alias))
                    .or_insert_with(|| note.id.clone());
            }
            notes.push(NoteMeta::from(note));
        }

        notes.sort_by_key(|note| std::cmp::Reverse(note.updated_at));
        self.meta_cache = notes;
    }

    /// Applies this process's own write (or delete, when `new_path` is `None`) of note
    /// `id` to the cache without walking the vault. A full `refresh_cache` on every
    /// write made each save O(vault) and every batch of writes (import, first topic-hub
    /// sync) O(vault^2). Falls back to the full refresh for the rare cases the
    /// incremental path doesn't model: a path owned by another note, or an unreadable file.
    fn apply_own_write(&mut self, id: &str, new_path: Option<&Path>) {
        let new_entry = match new_path {
            Some(path) => match self.read_cached_note(path, id) {
                Some(cached) => Some((path.to_path_buf(), cached)),
                None => {
                    self.evict_cached_note(id);
                    self.refresh_cache();
                    return;
                }
            },
            None => None,
        };
        if let Some((path, _)) = &new_entry {
            if let Some(existing) = self.note_cache.get(path) {
                if existing.note.id != id {
                    self.evict_cached_note(id);
                    self.refresh_cache();
                    return;
                }
            }
        }

        let old_note = self
            .path_index
            .get(id)
            .and_then(|path| self.note_cache.remove(path))
            .map(|cached| cached.note);
        if let Some((path, cached)) = &new_entry {
            self.note_cache.insert(path.clone(), cached.clone());
        }

        self.update_lookups(
            id,
            old_note.as_ref(),
            new_entry
                .as_ref()
                .map(|(path, cached)| (path, &cached.note)),
        );
    }

    /// Reads one note file plus its stamps, as `refresh_cache` would cache it.
    fn read_cached_note(&self, path: &Path, id: &str) -> Option<CachedNote> {
        let meta = std::fs::metadata(path).ok()?;
        let stamp = (meta.modified().ok(), meta.len());
        let note = self.read_note_file(path, Some(id)).ok()?;
        let overlay_stamp = std::fs::metadata(self.overlay_path(&note.id))
            .ok()
            .map(|meta| (meta.modified().ok(), meta.len()));
        Some(CachedNote {
            note,
            stamp,
            file_created: creation_time(&meta),
            overlay_stamp,
        })
    }

    /// Incremental form of `rebuild_lookups` for one note changing from `old` to `new`.
    /// Keeps the same first-wins-by-id rule for duplicate titles and aliases.
    fn update_lookups(&mut self, id: &str, old: Option<&Note>, new: Option<(&PathBuf, &Note)>) {
        if old.is_some() {
            self.path_index.remove(id);
            self.meta_cache.retain(|meta| meta.id != id);
        }
        if let Some(old) = old {
            let key = normalize_lookup_key(&old.relative_path);
            if self.relative_path_index.get(&key).map(String::as_str) == Some(id) {
                self.relative_path_index.remove(&key);
            }
        }

        let old_title = old.map(|note| normalize_lookup_key(&note.title));
        let new_title = new.map(|(_, note)| normalize_lookup_key(&note.title));
        let old_aliases = old
            .map(|note| {
                note.aliases
                    .iter()
                    .map(|a| normalize_lookup_key(a))
                    .collect::<HashSet<_>>()
            })
            .unwrap_or_default();
        let new_aliases = new
            .map(|(_, note)| {
                note.aliases
                    .iter()
                    .map(|a| normalize_lookup_key(a))
                    .collect::<HashSet<_>>()
            })
            .unwrap_or_default();

        if old_title != new_title {
            if let Some(key) = old_title {
                if self.title_index.get(&key).map(String::as_str) == Some(id) {
                    self.title_index.remove(&key);
                    if let Some(winner) =
                        self.min_id_where(|note| normalize_lookup_key(&note.title) == key)
                    {
                        self.title_index.insert(key, winner);
                    }
                }
            }
        }
        for key in old_aliases.difference(&new_aliases) {
            if self.alias_index.get(key).map(String::as_str) == Some(id) {
                self.alias_index.remove(key);
                if let Some(winner) = self.min_id_where(|note| {
                    note.aliases
                        .iter()
                        .any(|alias| normalize_lookup_key(alias) == *key)
                }) {
                    self.alias_index.insert(key.clone(), winner);
                }
            }
        }

        let Some((path, note)) = new else {
            return;
        };
        self.path_index.insert(id.to_string(), path.clone());
        self.relative_path_index
            .insert(normalize_lookup_key(&note.relative_path), id.to_string());
        if let Some(key) = new_title {
            insert_first_wins(&mut self.title_index, key, id);
        }
        for key in new_aliases {
            insert_first_wins(&mut self.alias_index, key, id);
        }

        let meta = NoteMeta::from(note);
        let position = self.meta_cache.partition_point(|existing| {
            existing.updated_at > meta.updated_at
                || (existing.updated_at == meta.updated_at && existing.id < meta.id)
        });
        self.meta_cache.insert(position, meta);
    }

    /// Smallest note id (the first-wins winner) among cached notes matching `predicate`.
    fn min_id_where(&self, predicate: impl Fn(&Note) -> bool) -> Option<String> {
        self.note_cache
            .values()
            .filter(|cached| predicate(&cached.note))
            .map(|cached| cached.note.id.as_str())
            .min()
            .map(str::to_string)
    }

    /// Overlay sidecar stamps by note id (overlays are written under a read lock,
    /// so they cannot evict the cache themselves).
    fn overlay_stamps(&self) -> HashMap<String, FileStamp> {
        let Ok(entries) = std::fs::read_dir(&self.overlay_notes_dir) else {
            return HashMap::new();
        };
        entries
            .flatten()
            .filter_map(|entry| {
                let path = entry.path();
                if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                    return None;
                }
                let note_id = path.file_stem()?.to_str()?.to_string();
                let meta = entry.metadata().ok()?;
                Some((note_id, (meta.modified().ok(), meta.len())))
            })
            .collect()
    }

    /// Every cached note, in `list_notes` order, without touching disk. Callers that
    /// need freshness against external edits call `refresh_cache` first.
    pub(crate) fn cached_full_notes(&self) -> Vec<Note> {
        self.meta_cache
            .iter()
            .filter_map(|meta| self.path_index.get(&meta.id))
            .filter_map(|path| self.note_cache.get(path))
            .map(|cached| cached.note.clone())
            .collect()
    }

    /// The cached note, without touching disk.
    pub(crate) fn cached_note(&self, id: &str) -> Option<&Note> {
        let path = self.path_index.get(id)?;
        self.note_cache.get(path).map(|cached| &cached.note)
    }

    /// Drops a note's cached parse so the next refresh re-reads it even if its stamp looks unchanged.
    fn evict_cached_note(&mut self, id: &str) {
        self.note_cache.retain(|_, cached| cached.note.id != id);
    }

    /// The oldest note with this property value, by the last `refresh_cache`.
    pub(crate) fn oldest_with_property(&self, key: &str, value: &str) -> Option<Note> {
        self.note_cache
            .values()
            .map(|cached| &cached.note)
            .filter(|note| note.properties.get(key).and_then(Value::as_str) == Some(value))
            .min_by_key(|note| (note.created_at, note.id.as_str()))
            .cloned()
    }

    /// The note's file as it is on disk, frontmatter included.
    pub(crate) fn file_text(&self, id: &str) -> Result<String> {
        let path = self.note_path(id)?;
        std::fs::read_to_string(&path)
            .with_context(|| format!("Failed to read file: {}", path.display()))
    }

    /// The folder with a note's earlier versions. Its name comes from the note alone, so it is
    /// still found after the vault moves. Vaults share the data folder; the creation time
    /// tells their notes with the same id apart. Milliseconds, as some YAML tools drop the rest.
    pub(crate) fn versions_dir(&self, note: &Note) -> PathBuf {
        let created = note.created_at.timestamp_millis();
        let key = fnv1a64(&format!("{}\n{created}", note.id));
        self.versions_root.join(format!("{key:016x}"))
    }

    pub fn list_versions(&self, id: &str) -> Result<Vec<NoteVersion>> {
        note_versions::list(&self.versions_dir(&self.get_note(id)?))
    }

    /// The text of an earlier version, without its frontmatter.
    pub fn read_version(&self, id: &str, version: &str) -> Result<String> {
        let text = note_versions::read(&self.versions_dir(&self.get_note(id)?), version)?;
        Ok(parse_note_text(&text).content)
    }

    pub fn list_notes(&self) -> Result<Vec<NoteMeta>> {
        Ok(self.meta_cache.clone())
    }

    pub fn get_note(&self, id: &str) -> Result<Note> {
        Self::validate_note_id(id)?;
        let path = self.note_path(id)?;
        // An indexed id wins over the one in the file, which another file may share.
        let indexed_id = self.path_index.contains_key(id).then_some(id);
        self.read_note_file(&path, indexed_id)
            .with_context(|| format!("Note not found: {}", id))
    }

    #[cfg(test)]
    pub fn find_note_by_title_case_insensitive(&self, title: &str) -> Result<Option<Note>> {
        let normalized = normalize_lookup_key(title);
        if normalized.is_empty() {
            return Ok(None);
        }

        if let Some(note_id) = self.title_index.get(&normalized) {
            return self.get_note(note_id).map(Some);
        }

        if let Some(note_id) = self.alias_index.get(&normalized) {
            return self.get_note(note_id).map(Some);
        }

        Ok(None)
    }

    #[cfg(test)]
    pub fn find_note_by_relative_path(&self, relative_path: &str) -> Result<Option<Note>> {
        let normalized = normalize_lookup_key(relative_path);
        let Some(note_id) = self.relative_path_index.get(&normalized) else {
            return Ok(None);
        };
        self.get_note(note_id).map(Some)
    }

    pub fn create_note(&mut self, create: NoteCreate) -> Result<Note> {
        let id = self.generate_note_id(&create.title);
        let relative_path = match create.relative_path {
            Some(path) => self.make_unique_relative_path(&normalize_note_relative_path(&path)?),
            None => self.make_unique_relative_path(&format!("{}.md", id)),
        };
        let now = Utc::now();

        let mut note = Note {
            id,
            title: create.title,
            content: create.content,
            relative_path,
            aliases: dedupe_strings(create.aliases),
            status: create.status,
            tags: dedupe_strings(create.tags),
            created_at: now,
            updated_at: now,
            schema_version: create.schema_version.max(CURRENT_NOTE_SCHEMA_VERSION),
            migration_source: create.migration_source,
            parsed_links: Vec::new(),
            properties: create.properties,
            has_broken_frontmatter: false,
        };

        note.parsed_links = self.extract_links(&note.content, &note.relative_path);

        self.write_note_file(&note, &Note::default(), "")?;
        let path = self.resolve_vault_relative_path(&note.relative_path)?;
        self.apply_own_write(&note.id, Some(&path));
        self.get_note(&note.id)
    }

    pub fn update_note(&mut self, id: &str, update: NoteUpdate) -> Result<Note> {
        Self::validate_note_id(id)?;
        let mut note = self.get_note(id)?;
        let old_path = self.note_path(id)?;

        let mut loaded = note.clone();
        let keeps_content = update.content.is_none();
        // The topic-hub sync only sets `properties`; that is not an edit by the user.
        let properties_only = matches!(
            update,
            NoteUpdate {
                title: None,
                content: None,
                relative_path: None,
                aliases: None,
                status: None,
                tags: None,
                schema_version: None,
                migration_source: None,
                properties: Some(_),
            }
        );

        if let Some(title) = update.title {
            if title.to_lowercase() != note.title.to_lowercase() {
                // Keeps `[[old title]]` links in other notes resolving.
                note.aliases.push(std::mem::take(&mut note.title));
                note.aliases = dedupe_strings(note.aliases);
            }
            note.title = title;
        }
        if let Some(content) = update.content {
            note.content = content;
        }
        // True when the new path is a different spelling of this note's own file
        // (case-only rename on a case-insensitive FS): no collision, and no old-file removal.
        let mut renamed_onto_self = false;
        if let Some(relative_path) = update.relative_path {
            note.relative_path = normalize_note_relative_path(&relative_path)?;
            let target = self.resolve_vault_relative_path(&note.relative_path)?;
            renamed_onto_self = target != old_path
                && target.exists()
                && std::fs::canonicalize(&target).ok() == std::fs::canonicalize(&old_path).ok();
            if target != old_path && target.exists() && !renamed_onto_self {
                anyhow::bail!(
                    "Cannot move note '{}' to '{}': another file already exists there",
                    id,
                    note.relative_path
                );
            }
            if target != old_path {
                // The old file name stops being an alias by itself, so the aliases are rewritten.
                loaded.aliases.clear();
            }
        }
        if let Some(aliases) = update.aliases {
            note.aliases = dedupe_strings(aliases);
        }
        if let Some(status) = update.status {
            note.status = status;
        }
        if let Some(tags) = update.tags {
            note.tags = dedupe_strings(tags);
        }
        if let Some(schema_version) = update.schema_version {
            note.schema_version = schema_version.max(CURRENT_NOTE_SCHEMA_VERSION);
        }
        if update.migration_source.is_some() {
            note.migration_source = update.migration_source;
        }
        if let Some(properties) = update.properties {
            note.properties = properties;
        }

        if !properties_only {
            note.updated_at = Utc::now();
        }
        note.parsed_links = self.extract_links(&note.content, &note.relative_path);

        let original = std::fs::read_to_string(&old_path)
            .with_context(|| format!("Failed to read file: {}", old_path.display()))?;
        // Reading a note drops its last line break; an edit of other fields must not.
        if keeps_content && !note.content.is_empty() && original.ends_with('\n') {
            note.content.push('\n');
        }
        self.write_note_file(&note, &loaded, &original)?;
        let new_path = self.resolve_vault_relative_path(&note.relative_path)?;
        if old_path != new_path && old_path.exists() && !renamed_onto_self {
            std::fs::remove_file(&old_path).with_context(|| {
                format!(
                    "Failed to remove original note after move: {}",
                    old_path.display()
                )
            })?;
        }

        self.apply_own_write(&note.id, Some(&new_path));
        self.get_note(&note.id)
    }

    pub fn delete_note(&mut self, id: &str) -> Result<()> {
        Self::validate_note_id(id)?;
        let path = self.note_path(id)?;
        // First, so a failure leaves the note to try again instead of hidden copies of it.
        // A damaged note must still be deletable; as last read, it still names its versions.
        let note = self.get_note(id).ok();
        if let Some(note) = note.or_else(|| self.cached_note(id).cloned()) {
            note_versions::remove(&self.versions_dir(&note))?;
        }
        std::fs::remove_file(&path).with_context(|| format!("Failed to delete note: {}", id))?;
        if self.overlays_apply {
            let _ = std::fs::remove_file(self.overlay_path(id));
        }
        self.apply_own_write(id, None);
        Ok(())
    }

    fn overlay_path(&self, note_id: &str) -> PathBuf {
        self.overlay_notes_dir.join(format!("{}.json", note_id))
    }

    pub fn extract_links(&self, content: &str, source_relative_path: &str) -> Vec<ParsedLink> {
        let mut links = self.extract_typed_wikilinks(content);
        links.extend(self.extract_markdown_links(content, source_relative_path));
        links
    }

    /// Extract typed wikilinks with relationship information.
    pub fn extract_typed_wikilinks(&self, content: &str) -> Vec<ParsedLink> {
        TYPED_WIKILINK_REGEX
            .captures_iter(&strip_code(content))
            .filter_map(|cap| {
                let target_title = cap.get(1)?.as_str().trim().to_string();
                if target_title.is_empty() {
                    return None;
                }
                let relation = cap
                    .get(2)
                    .map(|m| RelationType::from_str_lossy(m.as_str()))
                    .unwrap_or(RelationType::Untyped);
                Some(ParsedLink {
                    target_title,
                    target_path: None,
                    relation,
                })
            })
            .collect()
    }

    fn extract_markdown_links(&self, content: &str, source_relative_path: &str) -> Vec<ParsedLink> {
        let source_path = Path::new(source_relative_path);
        let base_dir = source_path.parent().unwrap_or_else(|| Path::new(""));

        MARKDOWN_LINK_REGEX
            .captures_iter(&strip_code(content))
            .filter_map(|cap| {
                let raw_target = cap.get(1)?.as_str().split('#').next()?.trim();
                if raw_target.contains("://") || raw_target.starts_with("mailto:") {
                    return None;
                }
                let joined = base_dir.join(raw_target.replace("%20", " "));
                let in_vault = resolve_dot_segments(&joined.to_string_lossy())?;
                let target_path = normalize_note_relative_path(&in_vault).ok()?;
                let title = Path::new(&target_path)
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .map(humanize_filename)
                    .unwrap_or_default();
                Some(ParsedLink {
                    target_title: title,
                    target_path: Some(target_path),
                    relation: RelationType::Untyped,
                })
            })
            .collect()
    }

    fn generate_note_id(&self, title: &str) -> String {
        let slug = slugify(title);
        let base = if slug.is_empty() {
            "note".to_string()
        } else {
            slug
        };
        let mut id = base.clone();
        let mut counter = 1;
        let existing_ids = self
            .meta_cache
            .iter()
            .map(|note| note.id.as_str())
            .collect::<HashSet<_>>();
        // Disk check catches notes created by another process (grafyn-mcp) since our last refresh.
        while existing_ids.contains(id.as_str())
            || self.vault_path.join(format!("{}.md", id)).exists()
        {
            id = format!("{}-{}", base, counter);
            counter += 1;
        }
        id
    }

    fn validate_note_id(id: &str) -> Result<()> {
        if id.is_empty()
            || id.contains('/')
            || id.contains('\\')
            || id.contains("..")
            || id.contains(':')
        {
            anyhow::bail!("Invalid note ID: {}", id);
        }
        if is_reserved_windows_component(id) {
            anyhow::bail!("Invalid note ID: {} (reserved device name)", id);
        }
        Ok(())
    }

    fn note_path(&self, id: &str) -> Result<PathBuf> {
        match self.path_index.get(id) {
            Some(cached) => Ok(cached.clone()),
            None => self.resolve_vault_relative_path(&format!("{}.md", id)),
        }
    }

    /// Joins `relative` onto the vault root and verifies the result cannot
    /// have escaped the vault (belt-and-braces on top of the string-level
    /// validators in `validate_note_id` / `normalize_note_relative_path`).
    fn resolve_vault_relative_path(&self, relative: &str) -> Result<PathBuf> {
        let joined = self.vault_path.join(relative);
        ensure_path_within_vault(&self.vault_path, &joined)?;
        Ok(joined)
    }

    /// `id` overrides the id in the file, for a note the store has indexed under another one.
    fn read_note_file(&self, path: &Path, id: Option<&str>) -> Result<Note> {
        #[cfg(test)]
        NOTE_READS.with(|reads| reads.set(reads.get() + 1));
        let content = std::fs::read_to_string(path)
            .with_context(|| format!("Failed to read file: {}", path.display()))?;

        let parsed = parse_note_text(&content);
        let values = frontmatter_values(&parsed.matter);
        let has_broken_frontmatter = values.is_none();
        if has_broken_frontmatter {
            log::warn!(
                "Frontmatter for note '{}' is not valid YAML; edits will only touch their own lines",
                path.display()
            );
        }
        let frontmatter =
            NoteFrontmatter::from(values.unwrap_or_else(|| readable_entries(&parsed.matter)));

        let file_metadata = std::fs::metadata(path)?;
        let file_modified = file_metadata.modified().ok();
        let relative_path = path
            .strip_prefix(&self.vault_path)
            .ok()
            .and_then(|value| value.to_str())
            .map(normalize_relative_path_for_output)
            .unwrap_or_else(|| {
                path.file_name()
                    .and_then(|value| value.to_str())
                    .unwrap_or("note.md")
                    .to_string()
            });
        let file_stem = path
            .file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or("note");

        let now = Utc::now();
        let created_at = frontmatter
            .created_at
            .or_else(|| {
                let file_dates = [file_metadata.created().ok(), file_modified];
                let earliest = file_dates.into_iter().flatten().min();
                earliest.map(chrono::DateTime::<Utc>::from)
            })
            .unwrap_or(now);
        let updated_at = frontmatter
            .updated_at
            .or_else(|| file_modified.map(chrono::DateTime::<Utc>::from))
            .unwrap_or(now);

        let body = parsed.content;
        let title = if !frontmatter.title.trim().is_empty() {
            frontmatter.title.trim().to_string()
        } else if let Some(caps) = H1_REGEX.captures(&body) {
            caps.get(1)
                .map(|value| value.as_str().trim().to_string())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| humanize_filename(file_stem))
        } else {
            humanize_filename(file_stem)
        };

        // Every hub page is named index.md, so its file name says nothing about the hub.
        let file_aliases = if relative_path.starts_with("_grafyn/hubs/") {
            Vec::new()
        } else {
            alias_candidates(&title, file_stem)
        };
        let aliases = dedupe_strings(frontmatter.aliases.into_iter().chain(file_aliases));
        let tags = dedupe_strings(
            frontmatter
                .tags
                .into_iter()
                .chain(extract_inline_hashtags(&body)),
        );
        let note_id = id
            .map(str::to_string)
            .or(frontmatter.note_id)
            .filter(|value| !value.trim().is_empty() && Self::validate_note_id(value).is_ok())
            .unwrap_or_else(|| slugify(&relative_path));

        let mut note = Note {
            id: note_id,
            title,
            content: body.clone(),
            relative_path: relative_path.clone(),
            aliases,
            status: frontmatter.status.parse().unwrap_or_default(),
            tags,
            created_at,
            updated_at,
            schema_version: frontmatter.schema_version.max(CURRENT_NOTE_SCHEMA_VERSION),
            migration_source: frontmatter.migration_source,
            parsed_links: self.extract_links(&body, &relative_path),
            properties: frontmatter.extra,
            has_broken_frontmatter,
        };

        self.merge_overlay(&mut note);
        Ok(note)
    }

    fn merge_overlay(&self, note: &mut Note) {
        if !self.overlays_apply {
            return;
        }
        let overlay_path = self.overlay_path(&note.id);
        let overlay = std::fs::read_to_string(&overlay_path)
            .ok()
            .and_then(|content| serde_json::from_str::<OverlayNoteData>(&content).ok());
        let Some(overlay) = overlay else {
            return;
        };

        note.aliases = dedupe_strings(note.aliases.clone().into_iter().chain(overlay.aliases));
        note.tags = dedupe_strings(note.tags.clone().into_iter().chain(overlay.tags));
        if let Some(schema_version) = overlay.schema_version {
            note.schema_version = note.schema_version.max(schema_version);
        }
        if overlay.migration_source.is_some() {
            note.migration_source = overlay.migration_source;
        }
        for (key, value) in overlay.properties {
            note.properties.insert(key, value);
        }
    }

    /// `loaded` is the note before this change and `original` the file text it came from,
    /// empty for a new note.
    fn write_note_file(&self, note: &Note, loaded: &Note, original: &str) -> Result<()> {
        let relative_path = if note.relative_path.trim().is_empty() {
            format!("{}.md", note.id)
        } else {
            normalize_note_relative_path(&note.relative_path)?
        };
        let path = self.resolve_vault_relative_path(&relative_path)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let yaml = edit_frontmatter(&parse_note_text(original).matter, loaded, note)?;
        let byte_order_mark = if original.starts_with('\u{feff}') {
            "\u{feff}"
        } else {
            ""
        };
        let file_content = format!("{byte_order_mark}---\n{yaml}---\n\n{}", note.content);
        write_atomic(
            &path,
            with_line_endings_of(original, file_content).as_bytes(),
        )
        .with_context(|| format!("Failed to write note: {}", path.display()))?;

        Ok(())
    }

    fn make_unique_relative_path(&self, preferred_path: &str) -> String {
        let normalized = normalize_note_relative_path(preferred_path).unwrap_or_else(|_| {
            let filename = Path::new(preferred_path)
                .file_name()
                .and_then(|value| value.to_str())
                .unwrap_or("note.md");
            filename.to_string()
        });

        if !self.vault_path.join(&normalized).exists() {
            return normalized;
        }

        let path = Path::new(&normalized);
        let stem = path
            .file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or("note");
        let ext = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("md");
        let parent = path.parent().and_then(|value| value.to_str()).unwrap_or("");

        let mut counter = 1;
        loop {
            let filename = format!("{}-{}.{}", stem, counter, ext);
            let candidate = if parent.is_empty() {
                filename.clone()
            } else {
                format!(
                    "{}/{}",
                    normalize_relative_path_for_output(parent),
                    filename
                )
            };
            if !self.vault_path.join(&candidate).exists() {
                return candidate;
            }
            counter += 1;
        }
    }

    fn is_reserved_program_path(&self, path: &Path) -> bool {
        let Some(relative) = path
            .strip_prefix(&self.vault_path)
            .ok()
            .and_then(|p| p.to_str())
        else {
            return false;
        };
        normalize_relative_path_for_output(relative).eq_ignore_ascii_case("_grafyn/program.md")
    }
}

/// Overlay files, left by removed features, are keyed by note id alone, so they count
/// for one vault only: the first one opened with them, recorded beside them.
fn overlays_belong_to(overlay_notes_dir: &Path, vault_path: &Path) -> bool {
    if !overlay_notes_dir.exists() {
        return true;
    }
    let vault = std::fs::canonicalize(vault_path).unwrap_or_else(|_| vault_path.to_path_buf());
    let vault = vault.to_string_lossy();
    let marker = overlay_notes_dir.with_file_name("vault.txt");
    if let Ok(owner) = std::fs::read_to_string(&marker) {
        return owner == vault;
    }
    if let Err(error) = write_atomic(&marker, vault.as_bytes()) {
        log::warn!("Failed to record the vault of the note overlays: {error}");
    }
    true
}

/// `None` on Linux, where `write_atomic` cannot keep the creation time: a saved original
/// would count as younger than its copy.
fn creation_time(meta: &std::fs::Metadata) -> Option<std::time::SystemTime> {
    meta.created().ok().filter(|_| !cfg!(target_os = "linux"))
}

fn with_line_endings_of(original: &str, text: String) -> String {
    if original.matches("\r\n").count() * 2 > original.matches('\n').count() {
        text.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        text
    }
}

fn parse_note_text(text: &str) -> gray_matter::ParsedEntity {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut matter = Matter::<YAML>::new();
    if text.contains("\n...") {
        // YAML may end a document with `...`. In a note that only starts with a rule, or lacks
        // the closing line, those dots are part of the text.
        matter.close_delimiter = Some("...".to_string());
        let parsed = with_shared_indent_removed(text, matter.parse(text));
        if !parsed.matter.is_empty() && frontmatter_values(&parsed.matter).is_some() {
            return parsed;
        }
        matter.close_delimiter = None;
    }
    let mut parsed = matter.parse(text);
    // The parser returns nothing for a text no longer than `---`, such as one CJK character.
    if text.len() <= 3 {
        parsed.content = text.trim_end().to_string();
    }
    with_shared_indent_removed(text, parsed)
}

/// The parser trims the block, so of indented keys only the first one loses its indent.
fn with_shared_indent_removed(
    text: &str,
    mut parsed: gray_matter::ParsedEntity,
) -> gray_matter::ParsedEntity {
    let block = text
        .lines()
        .skip(1)
        .skip_while(|line| line.trim().is_empty())
        .take(parsed.matter.lines().count())
        .collect::<Vec<_>>();
    let mut entries = block
        .iter()
        .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'));
    let first = entries.next().copied().unwrap_or_default();
    let indent = &first[..first.len() - first.trim_start().len()];
    if !indent.is_empty() && entries.all(|line| line.starts_with(indent)) {
        parsed.matter = block
            .iter()
            .map(|line| line.strip_prefix(indent).unwrap_or(line))
            .collect::<Vec<_>>()
            .join("\n");
    }
    parsed
}

/// The values of a frontmatter block, `None` when it is not a valid YAML mapping.
fn frontmatter_values(block: &str) -> Option<HashMap<String, Value>> {
    if block.is_empty() {
        return Some(HashMap::new());
    }
    YAML::parse(block).deserialize().ok()
}

/// The entries that can be read on their own in a block that is not valid YAML.
fn readable_entries(block: &str) -> HashMap<String, Value> {
    let mut entries = Vec::new();
    let mut is_entry = false;
    for line in block.lines() {
        if top_level_key(line).is_some() {
            entries.push(String::new());
            is_entry = true;
        } else if !can_continue(line) {
            is_entry = false;
        }
        if let Some(entry) = entries.last_mut().filter(|_| is_entry) {
            entry.extend([line, "\n"]);
        }
    }
    entries
        .iter()
        .filter_map(|entry| {
            // Lines that do not belong to the key must not make its own line unreadable.
            frontmatter_values(entry).or_else(|| frontmatter_values(entry.lines().next()?))
        })
        .flatten()
        .collect()
}

/// The frontmatter of `note`, in the order a new file gets it.
fn frontmatter_fields(note: &Note) -> Vec<(&str, Value)> {
    let mut fields = vec![
        ("note_id", json!(note.id)),
        ("title", json!(note.title)),
        ("aliases", json!(note.aliases)),
        ("status", json!(note.status)),
        ("tags", json!(note.tags)),
        ("schema_version", json!(note.schema_version)),
        ("migration_source", json!(note.migration_source)),
        ("created_at", json!(note.created_at.to_rfc3339())),
        ("updated_at", json!(note.updated_at.to_rfc3339())),
    ];
    for (key, value) in &note.properties {
        if !fields.iter().any(|(known, _)| known == key) {
            fields.push((key, value.clone()));
        }
    }
    fields.retain(|(key, value)| *key != "migration_source" || !value.is_null());
    fields
}

/// `block` with only the lines replaced of the fields that differ between `loaded` and
/// `note`: reading and writing a value can alter it (`0042` becomes 42), and comments would
/// be lost. Required keys that are missing are added, unless the block is not valid YAML.
fn edit_frontmatter(block: &str, loaded: &Note, note: &Note) -> Result<String> {
    let on_disk = frontmatter_values(block);
    let old = HashMap::<_, _>::from_iter(frontmatter_fields(loaded));
    let fields = frontmatter_fields(note);
    let new = HashMap::<_, _>::from_iter(fields.iter().map(|(key, value)| (*key, value)));
    // A copied file still names the id of its original; a save gives it its own.
    let has_foreign_id = NoteFrontmatter::from(on_disk.clone().unwrap_or_default())
        .note_id
        .is_some_and(|id| id != note.id && KnowledgeStore::validate_note_id(&id).is_ok());
    let changed =
        |key: &str| old.get(key) != new.get(key).copied() || (key == "note_id" && has_foreign_id);
    let is_missing = |key: &str| {
        on_disk
            .as_ref()
            .is_some_and(|on_disk| !on_disk.contains_key(key) && !note.properties.contains_key(key))
    };

    let entry = |key: &str| {
        new.get(key)
            .map_or(Ok(String::new()), |value| yaml_entry(key, value))
    };

    let mut edited = String::new();
    let mut seen = HashSet::new();
    let mut keep = true;
    for line in block.lines() {
        let key = top_level_key(line);
        if let Some(key) = key {
            keep = !changed(key);
            if seen.insert(key) && !keep {
                edited.push_str(&entry(key)?);
            }
        } else if !can_continue(line) && (on_disk.is_none() || !line.is_empty()) {
            // In a broken block this may be the user's text.
            keep = true;
        }
        if keep || line.starts_with('#') {
            edited.extend([line, "\n"]);
        }
        // In a broken block, what follows a key with a value on its own line may be anything.
        if on_disk.is_none() && key.is_some() && !line.trim_end().ends_with(':') {
            keep = true;
        }
    }

    let mut whole = BTreeMap::new();
    for (key, value) in on_disk.iter().flatten() {
        if !changed(key) {
            whole.insert(key.as_str(), value);
        }
    }
    for (key, value) in &fields {
        if changed(key) || is_missing(key) {
            whole.insert(key, value);
            // An unreadable block stays as it is when only the content changes.
            if !seen.contains(key) && (on_disk.is_some() || *key != "updated_at") {
                edited.push_str(&entry(key)?);
            }
        }
    }
    // A block with an anchor or in `{...}` form cannot be edited by line, so it is written whole.
    let is_intact = frontmatter_values(&edited).is_some_and(|edited| {
        edited.len() == whole.len()
            && whole
                .iter()
                .all(|(key, value)| edited.get(*key) == Some(value))
    });
    if on_disk.is_some() && !is_intact {
        return whole
            .iter()
            .map(|(key, value)| yaml_entry(key, value))
            .collect();
    }
    Ok(edited)
}

/// `key: value` as YAML that reads back as the same value.
fn yaml_entry(key: &str, value: &Value) -> Result<String> {
    let entry = serde_yaml::to_string(&HashMap::from([(key, value)]))?;
    let is_faithful = frontmatter_values(&entry).is_some_and(|read| read.get(key) == Some(value));
    // The writer leaves text such as `NaN` unquoted. JSON is YAML too and quotes all text.
    Ok(if is_faithful {
        entry
    } else {
        format!("{}: {value}\n", json!(key))
    })
}

/// Whether `line` can belong to the value of the key above it. An empty line can too, but only
/// a valid block tells.
fn can_continue(line: &str) -> bool {
    line.starts_with([' ', '\t', '-', '#'])
}

/// The key when `line` starts a top-level `key: value` entry.
fn top_level_key(line: &str) -> Option<&str> {
    if line.starts_with([' ', '\t', '#', '-']) {
        return None;
    }
    let end = line
        .find(": ")
        .or_else(|| line.trim_end().strip_suffix(':').map(str::len))?;
    Some(line[..end].trim().trim_matches(['"', '\'']))
}

fn normalize_lookup_key(value: &str) -> String {
    value.trim().replace('\\', "/").to_lowercase()
}

fn normalize_relative_path_for_output(value: &str) -> String {
    value
        .replace('\\', "/")
        .trim_start_matches("./")
        .to_string()
}

/// Windows reserved device names — invalid as a file/directory stem
/// regardless of extension (e.g. `con`, `CON.md`, `con.backup.md`).
/// Checked platform-independently: a vault synced across OSes must not
/// contain files that are unopenable on Windows.
const RESERVED_WINDOWS_STEMS: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Returns true if `component` (an id or a single path segment, with or
/// without an extension) is a Windows-reserved device name. The reserved
/// stem is the text before the *first* dot, matched case-insensitively, so
/// `con.backup.md` is still reserved. Windows additionally strips trailing
/// spaces and dots before device-name resolution (`con .md` still reaches
/// the CON device), so the stem is trimmed of those before comparison.
fn is_reserved_windows_component(component: &str) -> bool {
    let stem = component.split('.').next().unwrap_or(component);
    let stem = stem.trim_end_matches([' ', '.']);
    RESERVED_WINDOWS_STEMS
        .iter()
        .any(|reserved| stem.eq_ignore_ascii_case(reserved))
}

/// Belt-and-braces check run after joining a (validated) relative path onto
/// the vault root: confirms the resolved path is still lexically nested
/// under `vault_path`. This is a pure component walk — no filesystem
/// canonicalize, since the target may not exist yet (e.g. a note being
/// created). Catches anything the string-level validators might miss,
/// including Windows drive-relative joins (`PathBuf::join` replaces the
/// base entirely when the argument carries its own drive prefix).
fn ensure_path_within_vault(vault_path: &Path, resolved: &Path) -> Result<()> {
    let remainder = resolved.strip_prefix(vault_path).map_err(|_| {
        anyhow::anyhow!(
            "Resolved note path escapes the vault: {}",
            resolved.display()
        )
    })?;
    for component in remainder.components() {
        match component {
            std::path::Component::Prefix(_)
            | std::path::Component::RootDir
            | std::path::Component::ParentDir => {
                anyhow::bail!(
                    "Resolved note path escapes the vault: {}",
                    resolved.display()
                );
            }
            _ => {}
        }
    }
    Ok(())
}

fn normalize_note_relative_path(value: &str) -> Result<String> {
    let normalized = normalize_relative_path_for_output(value)
        .trim_matches('/')
        .to_string();
    if normalized.is_empty() {
        anyhow::bail!("Relative note path cannot be empty");
    }
    if Path::new(&normalized).is_absolute() {
        anyhow::bail!("Absolute note paths are not allowed");
    }
    if normalized.contains(':') {
        anyhow::bail!(
            "Note paths must not contain ':' (drive-relative or alternate-data-stream syntax is not allowed): {}",
            normalized
        );
    }
    for segment in normalized.split('/') {
        if segment.is_empty() || segment == ".." {
            anyhow::bail!("Path traversal is not allowed in note paths");
        }
        if is_reserved_windows_component(segment) {
            anyhow::bail!(
                "Note paths must not use a reserved device name: {}",
                segment
            );
        }
    }
    if normalized.to_lowercase().ends_with(".md") {
        Ok(normalized)
    } else {
        Ok(format!("{}.md", normalized))
    }
}

/// Resolves `.` and `..` by name only; `None` when the path leaves the vault.
fn resolve_dot_segments(path: &str) -> Option<String> {
    let path = path.replace('\\', "/");
    let mut segments = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop()?;
            }
            _ => segments.push(segment),
        }
    }
    Some(segments.join("/"))
}

fn slugify(value: &str) -> String {
    value
        .to_lowercase()
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character
            } else if character.is_whitespace()
                || character == '-'
                || character == '_'
                || character == '/'
            {
                '-'
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-")
}

fn humanize_filename(value: &str) -> String {
    value
        .replace(['-', '_'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn alias_candidates(title: &str, file_stem: &str) -> Vec<String> {
    let mut candidates = vec![
        file_stem.to_string(),
        humanize_filename(file_stem),
        file_stem.replace(['-', '_'], ""),
    ];
    candidates.retain(|candidate| !candidate.eq_ignore_ascii_case(title.trim()));
    candidates
}

pub(crate) fn extract_inline_hashtags(content: &str) -> Vec<String> {
    HASHTAG_REGEX
        .captures_iter(&strip_code(content))
        .filter_map(|caps| caps.get(1).map(|value| value.as_str().trim().to_string()))
        .filter(|value| !value.is_empty())
        .collect()
}

fn dedupe_strings<I>(values: I) -> Vec<String>
where
    I: IntoIterator<Item = String>,
{
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for value in values {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            continue;
        }
        let owned = trimmed.to_string();
        let key = owned.to_lowercase();
        if seen.insert(key) {
            result.push(owned);
        }
    }
    result
}

#[cfg(test)]
mod tests;
