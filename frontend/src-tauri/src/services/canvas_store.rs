use crate::models::canvas::{
    CanvasSession, CanvasViewport, CanvasWorkingMemory, ContextMode, Debate, LLMNodePositionUpdate,
    PromptTile, PromptType, ResponseStatus, SessionCreate, SessionMeta, SessionUpdate,
    TileContextNote, TilePosition, TilePositionUpdate,
};
use crate::services::atomic_io::write_atomic;
use crate::services::openrouter::is_openrouter_model_id;
use anyhow::{Context, Result};
use chrono::Utc;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use walkdir::WalkDir;

/// Service for managing canvas sessions (JSON file storage) with in-memory cache.
///
/// The cache eliminates repeated disk reads — every get_session/list_sessions call
/// returns from memory. Additions reach the cache only once they are on disk; changes to
/// saved items update the cache first, so an answer whose write fails goes out with the next.
#[derive(Debug, Clone)]
pub struct CanvasStore {
    data_path: PathBuf,
    /// Full session cache, populated lazily on first access per session.
    session_cache: HashMap<String, CanvasSession>,
    /// Whether the session list cache has been populated from disk.
    list_cache_ready: bool,
}

/// Persisted fields for one model response on a canvas tile.
#[derive(Debug, Clone)]
pub struct TileResponseUpdate {
    pub model_id: String,
    /// The model that wrote it, which differs from `model_id` when the local model
    /// answers again for an old cloud one.
    pub model_name: String,
    /// The runtime it came from.
    pub provider: String,
    pub content: String,
    pub status: ResponseStatus,
    pub error: Option<String>,
    pub cost_usd: Option<f64>,
    /// The notes this answer was given.
    pub context_notes: Vec<TileContextNote>,
}

impl CanvasStore {
    pub fn new(data_path: PathBuf) -> Self {
        // Ensure directory exists
        std::fs::create_dir_all(&data_path).ok();
        Self {
            data_path,
            session_cache: HashMap::new(),
            list_cache_ready: false,
        }
    }

    fn collect_descendant_tile_ids(
        session: &CanvasSession,
        tile_id: &str,
        parent_model_id: Option<&str>,
    ) -> HashSet<String> {
        let mut descendants = HashSet::new();
        let mut frontier: Vec<String> = session
            .prompt_tiles
            .iter()
            .filter(|tile| {
                tile.parent_tile_id.as_deref() == Some(tile_id)
                    && parent_model_id.is_none_or(|model_id| {
                        tile.parent_model_id.as_deref() == Some(model_id)
                    })
            })
            .map(|tile| tile.id.clone())
            .collect();

        while let Some(current_id) = frontier.pop() {
            if !descendants.insert(current_id.clone()) {
                continue;
            }

            for child_id in session
                .prompt_tiles
                .iter()
                .filter(|tile| tile.parent_tile_id.as_deref() == Some(current_id.as_str()))
                .map(|tile| tile.id.clone())
            {
                frontier.push(child_id);
            }
        }

        descendants
    }

    fn debate_uses_removed_tiles(debate: &Debate, removed_tile_ids: &HashSet<String>) -> bool {
        !removed_tile_ids.is_empty()
            && debate
                .source_tile_ids
                .iter()
                .any(|source_tile_id| removed_tile_ids.contains(source_tile_id))
    }

    fn debate_uses_deleted_response(debate: &Debate, tile_id: &str, model_id: &str) -> bool {
        debate
            .source_tile_ids
            .iter()
            .any(|source_tile_id| source_tile_id == tile_id)
            && debate
                .participating_models
                .iter()
                .any(|participating_model| participating_model == model_id)
    }

    /// Ensure all sessions are loaded into cache (called once, on first list)
    fn ensure_list_cache(&mut self) {
        if self.list_cache_ready {
            return;
        }
        for entry in WalkDir::new(&self.data_path)
            .min_depth(1)
            .max_depth(1)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "json") {
                if let Ok(session) = self.read_session_file(path) {
                    // A cached session may have answers still streaming; the file cannot say so.
                    self.session_cache
                        .entry(session.id.clone())
                        .or_insert(session);
                }
            }
        }
        self.list_cache_ready = true;
    }

    /// List all sessions (metadata only)
    pub fn list_sessions(&mut self) -> Result<Vec<SessionMeta>> {
        self.ensure_list_cache();
        let mut sessions: Vec<SessionMeta> =
            self.session_cache.values().map(SessionMeta::from).collect();

        // Sort by updated_at descending
        sessions.sort_by_key(|session| std::cmp::Reverse(session.updated_at));
        Ok(sessions)
    }

    /// Get a full session by ID (from cache, falls back to disk)
    pub fn get_session(&mut self, id: &str) -> Result<CanvasSession> {
        Self::validate_session_id(id)?;
        if let Some(session) = self.session_cache.get(id) {
            return Ok(session.clone());
        }
        // Cache miss: load from disk
        let path = self.session_path(id);
        let session = self
            .read_session_file(&path)
            .with_context(|| format!("Session not found: {}", id))?;
        self.session_cache.insert(id.to_string(), session.clone());
        Ok(session)
    }

    /// Get a mutable reference to a cached session, loading from disk if needed
    fn get_session_mut(&mut self, id: &str) -> Result<&mut CanvasSession> {
        if !self.session_cache.contains_key(id) {
            let path = self.session_path(id);
            let session = self
                .read_session_file(&path)
                .with_context(|| format!("Session not found: {}", id))?;
            self.session_cache.insert(id.to_string(), session);
        }
        Ok(self.session_cache.get_mut(id).unwrap())
    }

    /// Create a new session
    pub fn create_session(&mut self, create: SessionCreate) -> Result<CanvasSession> {
        let now = Utc::now();
        let id = uuid::Uuid::new_v4().to_string();

        let session = CanvasSession {
            id: id.clone(),
            title: create.title,
            description: create.description,
            prompt_tiles: Vec::new(),
            debates: Vec::new(),
            viewport: Default::default(),
            created_at: now,
            updated_at: now,
            tags: create.tags,
            status: "draft".to_string(),
            pinned_note_ids: Vec::new(),
            branch_memories: HashMap::new(),
        };

        self.write_session_file(&session)?;
        self.session_cache.insert(id, session.clone());
        Ok(session)
    }

    /// Update an existing session
    pub fn update_session(&mut self, id: &str, update: SessionUpdate) -> Result<CanvasSession> {
        let session = self.get_session_mut(id)?;

        if let Some(title) = update.title {
            session.title = title;
        }
        if let Some(description) = update.description {
            session.description = Some(description);
        }
        if let Some(tags) = update.tags {
            session.tags = tags;
        }
        if let Some(status) = update.status {
            session.status = status;
        }
        if let Some(viewport) = update.viewport {
            session.viewport = viewport;
        }
        if let Some(pinned_note_ids) = update.pinned_note_ids {
            session.pinned_note_ids = pinned_note_ids;
        }

        session.updated_at = Utc::now();
        let session = session.clone();
        self.write_session_file(&session)?;
        Ok(session)
    }

    /// Delete a session
    pub fn delete_session(&mut self, id: &str) -> Result<()> {
        Self::validate_session_id(id)?;
        let path = self.session_path(id);
        std::fs::remove_file(&path).with_context(|| format!("Failed to delete session: {}", id))?;
        self.session_cache.remove(id);
        Ok(())
    }

    /// Add a prompt tile to a session
    pub fn add_tile(&mut self, session_id: &str, tile: PromptTile) -> Result<CanvasSession> {
        let mut session = self.get_session(session_id)?;
        session.prompt_tiles.push(tile);
        session.updated_at = Utc::now();
        self.save_session(&session)?;
        Ok(session)
    }

    /// Delete a prompt tile and its children, or a debate, from a session
    pub fn delete_tile(&mut self, session_id: &str, tile_id: &str) -> Result<()> {
        let session = self.get_session_mut(session_id)?;
        let mut removed_tile_ids = Self::collect_descendant_tile_ids(session, tile_id, None);
        removed_tile_ids.insert(tile_id.to_string());

        // Remove tile and its full descendant tree.
        session
            .prompt_tiles
            .retain(|tile| !removed_tile_ids.contains(&tile.id));

        // Remove direct debate nodes and any debates tied to the deleted subtree.
        session.debates.retain(|debate| {
            debate.id != tile_id && !Self::debate_uses_removed_tiles(debate, &removed_tile_ids)
        });
        Self::prune_branch_memories(session);

        session.updated_at = Utc::now();
        let session = session.clone();
        self.write_session_file(&session)?;
        Ok(())
    }

    /// Delete a single model response from a tile
    pub fn delete_response(
        &mut self,
        session_id: &str,
        tile_id: &str,
        model_id: &str,
    ) -> Result<()> {
        let session = self.get_session_mut(session_id)?;
        let descendants = Self::collect_descendant_tile_ids(session, tile_id, Some(model_id));

        if let Some(tile) = session.prompt_tiles.iter_mut().find(|t| t.id == tile_id) {
            tile.responses.remove(model_id);
            tile.models.retain(|m| m != model_id);
        }

        session
            .prompt_tiles
            .retain(|tile| !descendants.contains(&tile.id));
        session.debates.retain(|debate| {
            !Self::debate_uses_removed_tiles(debate, &descendants)
                && !Self::debate_uses_deleted_response(debate, tile_id, model_id)
        });
        session
            .branch_memories
            .remove(&format!("{tile_id}::{model_id}"));
        Self::prune_branch_memories(session);

        session.updated_at = Utc::now();
        let session = session.clone();
        self.write_session_file(&session)?;
        Ok(())
    }

    /// Drop branch dreams (`{tile_id}::{model_id}`) whose tile no longer exists.
    fn prune_branch_memories(session: &mut CanvasSession) {
        let live: HashSet<&str> = session.prompt_tiles.iter().map(|t| t.id.as_str()).collect();
        session.branch_memories.retain(|key, _| {
            key.split_once("::")
                .is_some_and(|(tile_id, _)| live.contains(tile_id))
        });
    }

    /// Drop the branch dreams that quote one model's answer: its own and those of
    /// every tile below it.
    fn clear_branch_memories(session: &mut CanvasSession, tile_id: &str, model_id: &str) {
        let below = Self::collect_descendant_tile_ids(session, tile_id, Some(model_id));
        let own_key = format!("{tile_id}::{model_id}");
        session.branch_memories.retain(|key, _| {
            *key != own_key
                && !key
                    .split_once("::")
                    .is_some_and(|(tile_id, _)| below.contains(tile_id))
        });
    }

    pub fn update_branch_memory(
        &mut self,
        session_id: &str,
        branch_key: &str,
        memory: CanvasWorkingMemory,
    ) -> Result<()> {
        let session = self.get_session_mut(session_id)?;
        session.branch_memories.insert(branch_key.to_string(), memory);
        session.updated_at = Utc::now();
        let session = session.clone();
        self.write_session_file(&session)?;
        Ok(())
    }

    /// Update viewport zoom/pan state
    pub fn update_viewport(&mut self, session_id: &str, viewport: CanvasViewport) -> Result<()> {
        let session = self.get_session_mut(session_id)?;
        session.viewport = viewport;
        let session = session.clone();
        self.write_session_file(&session)?;
        Ok(())
    }

    /// Update a tile's position
    pub fn update_tile_position(
        &mut self,
        session_id: &str,
        tile_id: &str,
        position: TilePositionUpdate,
    ) -> Result<CanvasSession> {
        let session = self.get_session_mut(session_id)?;

        // Check prompt tiles
        if let Some(tile) = session.prompt_tiles.iter_mut().find(|t| t.id == tile_id) {
            tile.position.x = position.x;
            tile.position.y = position.y;
            if let Some(width) = position.width {
                tile.position.width = width;
            }
            if let Some(height) = position.height {
                tile.position.height = height;
            }
        }

        // Also check debates
        if let Some(debate) = session.debates.iter_mut().find(|d| d.id == tile_id) {
            debate.position.x = position.x;
            debate.position.y = position.y;
            if let Some(width) = position.width {
                debate.position.width = width;
            }
            if let Some(height) = position.height {
                debate.position.height = height;
            }
        }

        session.updated_at = Utc::now();
        let session = session.clone();
        self.write_session_file(&session)?;
        Ok(session)
    }

    /// Update an individual LLM response node's position
    pub fn update_llm_node_position(
        &mut self,
        session_id: &str,
        tile_id: &str,
        model_id: &str,
        position: LLMNodePositionUpdate,
    ) -> Result<()> {
        let session = self.get_session_mut(session_id)?;

        if let Some(tile) = session.prompt_tiles.iter_mut().find(|t| t.id == tile_id) {
            if let Some(response) = tile.responses.get_mut(model_id) {
                response.position.x = position.x;
                response.position.y = position.y;
                if let Some(width) = position.width {
                    response.position.width = width;
                }
                if let Some(height) = position.height {
                    response.position.height = height;
                }
            }
        }

        session.updated_at = Utc::now();
        let session = session.clone();
        self.write_session_file(&session)?;
        Ok(())
    }

    /// Batch update positions for auto-arrange
    pub fn batch_update_positions(
        &mut self,
        session_id: &str,
        positions: HashMap<String, TilePosition>,
    ) -> Result<()> {
        let session = self.get_session_mut(session_id)?;

        for (node_id, position) in &positions {
            let parts: Vec<&str> = node_id.splitn(3, ':').collect();

            match parts.first().copied() {
                Some("prompt") if parts.len() >= 2 => {
                    let tile_id = parts[1];
                    if let Some(tile) = session.prompt_tiles.iter_mut().find(|t| t.id == tile_id) {
                        tile.position = position.clone();
                    }
                }
                Some("llm") if parts.len() >= 3 => {
                    let tile_id = parts[1];
                    let model_id = parts[2];
                    if let Some(tile) = session.prompt_tiles.iter_mut().find(|t| t.id == tile_id) {
                        if let Some(response) = tile.responses.get_mut(model_id) {
                            response.position = position.clone();
                        }
                    }
                }
                Some("debate") if parts.len() >= 2 => {
                    let debate_id = parts[1];
                    if let Some(debate) = session.debates.iter_mut().find(|d| d.id == debate_id) {
                        debate.position = position.clone();
                    }
                }
                _ => {}
            }
        }

        session.updated_at = Utc::now();
        let session = session.clone();
        self.write_session_file(&session)?;
        Ok(())
    }

    /// Add a debate to a session
    pub fn add_debate(&mut self, session_id: &str, debate: Debate) -> Result<()> {
        let mut session = self.get_session(session_id)?;
        session.debates.push(debate);
        session.updated_at = Utc::now();
        self.save_session(&session)
    }

    /// Update a debate's rounds. Its position stays as saved: the caller's copy
    /// predates any move the user made while the debate ran.
    pub fn update_debate(&mut self, session_id: &str, debate: &Debate) -> Result<()> {
        let session = self.get_session_mut(session_id)?;

        let existing = session
            .debates
            .iter_mut()
            .find(|d| d.id == debate.id)
            .with_context(|| format!("Debate not found: {}", debate.id))?;
        *existing = Debate {
            position: existing.position.clone(),
            ..debate.clone()
        };

        session.updated_at = Utc::now();
        let session = session.clone();
        self.write_session_file(&session)?;
        Ok(())
    }

    /// Save one model's answer and the notes it was given. A failed regenerate
    /// leaves the earlier answer and its notes in place.
    pub fn update_tile_response(
        &mut self,
        session_id: &str,
        tile_id: &str,
        update: TileResponseUpdate,
    ) -> Result<()> {
        let session = self.get_session_mut(session_id)?;
        let completed = update.status == ResponseStatus::Completed;
        if completed {
            Self::clear_branch_memories(session, tile_id, &update.model_id);
        }

        if let Some(tile) = session.prompt_tiles.iter_mut().find(|t| t.id == tile_id) {
            if let Some(response) = tile.responses.get_mut(&update.model_id) {
                if completed {
                    tile.context_notes = update.context_notes;
                }
                if completed || response.status == ResponseStatus::Pending {
                    // Old tiles have no provider, and the model id of this one may name the other.
                    tile.twin_llm_provider.get_or_insert(update.provider);
                    response.model_name = update.model_name;
                    response.content = update.content;
                    response.status = update.status;
                    response.error = update.error;
                    response.cost_usd = update.cost_usd;
                    response.created_at = Utc::now();
                }
            }
        }

        let session = session.clone();
        self.write_session_file(&session)?;
        Ok(())
    }

    /// Save a full session object. A failed write leaves the cached one as it was.
    pub fn save_session(&mut self, session: &CanvasSession) -> Result<()> {
        self.write_session_file(session)?;
        self.session_cache
            .insert(session.id.clone(), session.clone());
        Ok(())
    }

    /// Validate that a session ID doesn't contain path traversal sequences
    fn validate_session_id(id: &str) -> Result<()> {
        if id.is_empty() || id.contains('/') || id.contains('\\') || id.contains("..") {
            anyhow::bail!("Invalid session ID: {}", id);
        }
        Ok(())
    }

    /// Get the file path for a session ID
    fn session_path(&self, id: &str) -> PathBuf {
        self.data_path.join(format!("{}.json", id))
    }

    /// Read and parse a session file. Nothing can be streaming in a session that
    /// is only now being read, so work still marked as running was cut off.
    fn read_session_file(&self, path: &std::path::Path) -> Result<CanvasSession> {
        let content = std::fs::read_to_string(path)
            .with_context(|| format!("Failed to read file: {:?}", path))?;

        let mut session: CanvasSession = serde_json::from_str(&content)
            .with_context(|| format!("Failed to parse session: {:?}", path))?;
        let responses = session.prompt_tiles.iter_mut().flat_map(|t| t.responses.values_mut());
        for response in responses {
            if matches!(response.status, ResponseStatus::Pending | ResponseStatus::Streaming) {
                response.status = ResponseStatus::Error;
                response.error = Some("Interrupted".to_string());
            }
        }
        for debate in &mut session.debates {
            if debate.status == "active" {
                debate.status = "completed".to_string();
                debate.stop_reason = Some("error".to_string());
            }
        }
        Self::name_tile_providers(&mut session);
        Ok(session)
    }

    /// Older versions saved tiles without a provider, and those would follow the
    /// setting: local text to the cloud, or a cloud model id to Ollama.
    fn name_tile_providers(session: &mut CanvasSession) {
        // A tile is saved after the tile it replies to, so parents come first.
        for index in 0..session.prompt_tiles.len() {
            let tile = &session.prompt_tiles[index];
            if tile.twin_llm_provider.is_some() {
                continue;
            }
            let sent_alone = tile.prompt_type == PromptType::Standard
                && tile.context_mode == ContextMode::None
                && tile.parent_debate_id.is_none();
            let carries_local_text = !sent_alone
                && session
                    .ancestors(
                        tile.parent_tile_id.as_deref(),
                        tile.parent_debate_id.as_deref(),
                    )
                    .iter()
                    .any(|parent| parent.twin_llm_provider.as_deref() == Some("ollama"));
            let has_local_answer = !tile.responses.keys().all(|id| is_openrouter_model_id(id));
            let provider = if carries_local_text || has_local_answer {
                "ollama"
            } else if tile.responses.values().all(|r| r.content.is_empty()) {
                // Nobody answered, so nothing shows that the cloud has seen this text.
                continue;
            } else {
                "openrouter"
            };
            session.prompt_tiles[index].twin_llm_provider = Some(provider.to_string());
        }
    }

    /// Write a session to file
    fn write_session_file(&self, session: &CanvasSession) -> Result<()> {
        let path = self.session_path(&session.id);
        let content = serde_json::to_string_pretty(session)?;

        write_atomic(&path, content.as_bytes())
            .with_context(|| format!("Failed to write session: {:?}", path))?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::canvas::{
        CanvasWorkingMemory, ContextMode, Debate, ModelResponse, PromptTile, ResponseStatus,
        SessionCreate,
    };
    use crate::services::atomic_io::assert_no_tmp_siblings;
    use tempfile::tempdir;

    #[test]
    fn session_writes_are_atomic_with_no_tmp_litter() {
        let temp_dir = tempdir().expect("temp dir should be created");
        let mut store = CanvasStore::new(temp_dir.path().to_path_buf());

        let session = store
            .create_session(SessionCreate {
                title: "Atomic Session".to_string(),
                description: Some("adoption test".to_string()),
                tags: Vec::new(),
            })
            .expect("session should be created");

        let session_file = temp_dir.path().join(format!("{}.json", session.id));
        let persisted = std::fs::read_to_string(&session_file).expect("session file should exist");
        assert!(persisted.contains("Atomic Session"));
        assert_no_tmp_siblings(temp_dir.path());
    }

    fn build_response(model_id: &str) -> ModelResponse {
        ModelResponse {
            model_id: model_id.to_string(),
            model_name: model_id.to_string(),
            status: ResponseStatus::Completed,
            ..ModelResponse::default()
        }
    }

    fn build_tile(
        id: &str,
        parent_tile_id: Option<&str>,
        parent_model_id: Option<&str>,
        model_ids: &[&str],
    ) -> PromptTile {
        let mut tile = PromptTile {
            id: id.to_string(),
            parent_tile_id: parent_tile_id.map(str::to_string),
            parent_model_id: parent_model_id.map(str::to_string),
            ..PromptTile::default()
        };

        tile.models = model_ids
            .iter()
            .map(|model_id| model_id.to_string())
            .collect();
        for model_id in model_ids {
            tile.responses
                .insert((*model_id).to_string(), build_response(model_id));
        }

        tile
    }

    fn build_debate(id: &str, source_tile_ids: &[&str], participating_models: &[&str]) -> Debate {
        Debate {
            id: id.to_string(),
            source_tile_ids: source_tile_ids
                .iter()
                .map(|tile_id| tile_id.to_string())
                .collect(),
            participating_models: participating_models
                .iter()
                .map(|model_id| model_id.to_string())
                .collect(),
            ..Debate::default()
        }
    }

    #[test]
    fn delete_tile_removes_all_descendants() {
        let temp_dir = tempdir().expect("temp dir should be created");
        let mut store = CanvasStore::new(temp_dir.path().to_path_buf());
        let session = store
            .create_session(SessionCreate {
                title: "Tree".to_string(),
                description: None,
                tags: Vec::new(),
            })
            .expect("session should be created");

        let root = PromptTile {
            id: "root".to_string(),
            ..PromptTile::default()
        };
        let child = PromptTile {
            id: "child".to_string(),
            parent_tile_id: Some("root".to_string()),
            ..PromptTile::default()
        };
        let grandchild = PromptTile {
            id: "grandchild".to_string(),
            parent_tile_id: Some("child".to_string()),
            ..PromptTile::default()
        };
        let unrelated = PromptTile {
            id: "unrelated".to_string(),
            ..PromptTile::default()
        };

        store
            .add_tile(&session.id, root)
            .expect("root should be added");
        store
            .add_tile(&session.id, child)
            .expect("child should be added");
        store
            .add_tile(&session.id, grandchild)
            .expect("grandchild should be added");
        store
            .add_tile(&session.id, unrelated)
            .expect("unrelated should be added");

        store
            .delete_tile(&session.id, "root")
            .expect("delete should succeed");

        let remaining_ids: Vec<String> = store
            .get_session(&session.id)
            .expect("session should still load")
            .prompt_tiles
            .into_iter()
            .map(|tile| tile.id)
            .collect();

        assert_eq!(remaining_ids, vec!["unrelated".to_string()]);
    }

    #[test]
    fn delete_tile_removes_debates_for_removed_subtree() {
        let temp_dir = tempdir().expect("temp dir should be created");
        let mut store = CanvasStore::new(temp_dir.path().to_path_buf());
        let session = store
            .create_session(SessionCreate {
                title: "Debates".to_string(),
                description: None,
                tags: Vec::new(),
            })
            .expect("session should be created");

        store
            .add_tile(&session.id, build_tile("root", None, None, &["model-a"]))
            .expect("root should be added");
        store
            .add_tile(
                &session.id,
                build_tile("child", Some("root"), Some("model-a"), &["model-a"]),
            )
            .expect("child should be added");
        store
            .add_tile(&session.id, build_tile("sibling", None, None, &["model-b"]))
            .expect("sibling should be added");
        store
            .add_debate(
                &session.id,
                build_debate("debate-root", &["child"], &["model-a"]),
            )
            .expect("root debate should be added");
        store
            .add_debate(
                &session.id,
                build_debate("debate-sibling", &["sibling"], &["model-b"]),
            )
            .expect("sibling debate should be added");

        store
            .delete_tile(&session.id, "root")
            .expect("delete should succeed");

        let session = store
            .get_session(&session.id)
            .expect("session should still load");
        let remaining_tile_ids: Vec<String> = session
            .prompt_tiles
            .into_iter()
            .map(|tile| tile.id)
            .collect();
        let remaining_debate_ids: Vec<String> = session
            .debates
            .into_iter()
            .map(|debate| debate.id)
            .collect();

        assert_eq!(remaining_tile_ids, vec!["sibling".to_string()]);
        assert_eq!(remaining_debate_ids, vec!["debate-sibling".to_string()]);
    }

    #[test]
    fn delete_response_removes_only_the_deleted_model_branch() {
        let temp_dir = tempdir().expect("temp dir should be created");
        let mut store = CanvasStore::new(temp_dir.path().to_path_buf());
        let session = store
            .create_session(SessionCreate {
                title: "Responses".to_string(),
                description: None,
                tags: Vec::new(),
            })
            .expect("session should be created");

        store
            .add_tile(
                &session.id,
                build_tile("root", None, None, &["model-a", "model-b"]),
            )
            .expect("root should be added");
        store
            .add_tile(
                &session.id,
                build_tile("branch-a", Some("root"), Some("model-a"), &["model-a"]),
            )
            .expect("branch-a should be added");
        store
            .add_tile(
                &session.id,
                build_tile(
                    "branch-a-child",
                    Some("branch-a"),
                    Some("model-a"),
                    &["model-a"],
                ),
            )
            .expect("branch-a-child should be added");
        store
            .add_tile(
                &session.id,
                build_tile("branch-b", Some("root"), Some("model-b"), &["model-b"]),
            )
            .expect("branch-b should be added");
        store
            .add_debate(
                &session.id,
                build_debate("debate-a", &["root"], &["model-a"]),
            )
            .expect("debate-a should be added");
        store
            .add_debate(
                &session.id,
                build_debate("debate-branch-a", &["branch-a"], &["model-a"]),
            )
            .expect("debate-branch-a should be added");
        store
            .add_debate(
                &session.id,
                build_debate("debate-b", &["root"], &["model-b"]),
            )
            .expect("debate-b should be added");

        store
            .delete_response(&session.id, "root", "model-a")
            .expect("delete response should succeed");

        let session = store
            .get_session(&session.id)
            .expect("session should still load");
        let remaining_tile_ids: Vec<String> = session
            .prompt_tiles
            .iter()
            .map(|tile| tile.id.clone())
            .collect();
        let remaining_debate_ids: Vec<String> = session
            .debates
            .iter()
            .map(|debate| debate.id.clone())
            .collect();
        let root = session
            .prompt_tiles
            .iter()
            .find(|tile| tile.id == "root")
            .expect("root tile should remain");

        assert_eq!(
            remaining_tile_ids,
            vec!["root".to_string(), "branch-b".to_string()]
        );
        assert_eq!(root.models, vec!["model-b".to_string()]);
        assert!(!root.responses.contains_key("model-a"));
        assert_eq!(remaining_debate_ids, vec!["debate-b".to_string()]);
    }

    #[test]
    fn deletes_prune_branch_memories_of_removed_tiles_and_responses() {
        let temp_dir = tempdir().expect("temp dir should be created");
        let mut store = CanvasStore::new(temp_dir.path().to_path_buf());
        let session = store
            .create_session(SessionCreate {
                title: "Dreams".to_string(),
                description: None,
                tags: Vec::new(),
            })
            .expect("session should be created");
        for tile in [
            build_tile("root", None, None, &["model-a", "model-b"]),
            build_tile("branch-a", Some("root"), Some("model-a"), &["model-a"]),
            build_tile("branch-b", Some("root"), Some("model-b"), &["model-b"]),
            build_tile("other", None, None, &["model-a"]),
        ] {
            store.add_tile(&session.id, tile).expect("tile should be added");
        }
        let dream = CanvasWorkingMemory {
            goal: "dream".to_string(),
            ..CanvasWorkingMemory::default()
        };
        for key in [
            "root::model-a",
            "root::model-b",
            "branch-a::model-a",
            "branch-b::model-b",
            "other::model-a",
        ] {
            store
                .update_branch_memory(&session.id, key, dream.clone())
                .expect("memory should persist");
        }
        let sorted_keys = |store: &mut CanvasStore| {
            let mut keys: Vec<String> = store
                .get_session(&session.id)
                .expect("session should load")
                .branch_memories
                .into_keys()
                .collect();
            keys.sort();
            keys
        };

        store
            .delete_response(&session.id, "root", "model-a")
            .expect("delete response should succeed");
        assert_eq!(
            sorted_keys(&mut store),
            vec!["branch-b::model-b", "other::model-a", "root::model-b"]
        );

        store
            .delete_tile(&session.id, "root")
            .expect("delete tile should succeed");
        assert_eq!(sorted_keys(&mut store), vec!["other::model-a"]);
    }

    fn store_with_session() -> (tempfile::TempDir, CanvasStore, String) {
        let dir = tempdir().unwrap();
        let mut store = CanvasStore::new(dir.path().to_path_buf());
        let session = store
            .create_session(SessionCreate {
                title: "Session".to_string(),
                description: None,
                tags: Vec::new(),
            })
            .unwrap();
        (dir, store, session.id)
    }

    #[test]
    fn work_cut_off_by_a_shutdown_loads_as_ended() {
        let (dir, mut store, session_id) = store_with_session();
        let mut tile = build_tile("tile", None, None, &["done", "pending", "streaming"]);
        tile.responses.get_mut("pending").unwrap().status = ResponseStatus::Pending;
        tile.responses.get_mut("streaming").unwrap().status = ResponseStatus::Streaming;
        store.add_tile(&session_id, tile).unwrap();
        store
            .add_debate(&session_id, build_debate("debate", &["tile"], &["done"]))
            .unwrap();

        // Listing must not touch a session this store is already working on.
        store.list_sessions().unwrap();
        let live = store.get_session(&session_id).unwrap();
        assert_eq!(
            live.prompt_tiles[0].responses["pending"].status,
            ResponseStatus::Pending
        );
        assert_eq!(live.debates[0].status, "active");

        let reopened = CanvasStore::new(dir.path().to_path_buf())
            .get_session(&session_id)
            .unwrap();
        let responses = &reopened.prompt_tiles[0].responses;
        for model in ["pending", "streaming"] {
            assert_eq!(responses[model].status, ResponseStatus::Error);
            assert_eq!(responses[model].error.as_deref(), Some("Interrupted"));
        }
        assert_eq!(responses["done"].status, ResponseStatus::Completed);
        assert_eq!(responses["done"].error, None);
        assert_eq!(reopened.debates[0].status, "completed");
        assert_eq!(reopened.debates[0].stop_reason.as_deref(), Some("error"));
    }

    #[test]
    fn old_answers_load_with_the_provider_that_wrote_them() {
        use ContextMode::{FullHistory, None as Alone, Twin};
        let (dir, mut store, session_id) = store_with_session();
        let (local, cloud) = ("llama3.1:8b", "openai/gpt-4o");
        let (ollama, openrouter) = (Some("ollama"), Some("openrouter"));
        let tiles = [
            ("local", None, Twin, vec![local], None, ollama),
            ("cloud", None, FullHistory, vec![cloud], None, openrouter),
            ("variant", None, Twin, vec!["meta-llama/llama-3.1-8b-instruct:free"], None, openrouter),
            ("mixed", None, Twin, vec![cloud, local], None, ollama),
            ("no-answers", None, Twin, vec![], None, None),
            // Ollama was asked for a cloud model and failed, so the cloud never saw this text.
            ("failed", None, Twin, vec![cloud], None, None),
            ("failed-below-local", Some("twin"), Twin, vec![cloud], None, ollama),
            // Some Ollama ids have a slash too.
            ("hub", None, Twin, vec!["hf.co/org/model"], None, ollama),
            ("community", None, Twin, vec!["user/model:8b"], None, ollama),
            ("twin", None, Twin, vec![local], ollama, ollama),
            ("reply", Some("twin"), FullHistory, vec![cloud], None, ollama),
            ("reply-2", Some("reply"), FullHistory, vec![cloud], None, ollama),
            ("alone", Some("twin"), Alone, vec![cloud], None, openrouter),
            ("below-alone", Some("alone"), FullHistory, vec![cloud], None, ollama),
            ("sent-out", Some("twin"), FullHistory, vec![cloud], openrouter, openrouter),
            ("below-sent-out", Some("sent-out"), FullHistory, vec![cloud], None, ollama),
            ("below-cloud", Some("cloud"), Twin, vec![cloud], None, openrouter),
            // A debate reply sends the recap in every mode.
            ("debate-reply", Some("debate"), Alone, vec![cloud], None, ollama),
        ];
        store
            .add_debate(&session_id, build_debate("debate", &["twin"], &[local]))
            .unwrap();
        for (id, parent, mode, models, provider, _) in &tiles {
            let mut tile = build_tile(id, *parent, None, models);
            if *parent == Some("debate") {
                tile.parent_debate_id = tile.parent_tile_id.take();
            }
            tile.context_mode = mode.clone();
            tile.twin_llm_provider = provider.map(str::to_string);
            if !id.starts_with("failed") {
                for response in tile.responses.values_mut() {
                    response.content = "An answer.".to_string();
                }
            }
            store.add_tile(&session_id, tile).unwrap();
        }
        let file = dir.path().join(format!("{session_id}.json"));
        let saved = std::fs::read(&file).unwrap();

        let session = CanvasStore::new(dir.path().to_path_buf())
            .get_session(&session_id)
            .unwrap();

        for (tile, (id, .., expected)) in session.prompt_tiles.iter().zip(&tiles) {
            assert_eq!(tile.twin_llm_provider.as_deref(), *expected, "{id}");
        }
        assert_eq!(std::fs::read(&file).unwrap(), saved, "reading must not write");
    }

    #[test]
    fn an_addition_that_cannot_be_saved_is_not_kept() {
        let (dir, mut store, session_id) = store_with_session();
        let file = dir.path().join(format!("{session_id}.json"));
        // A folder in place of the file makes every write fail.
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();

        let tile = build_tile("tile", None, None, &["model"]);
        assert!(store.add_tile(&session_id, tile.clone()).is_err());
        let debate = build_debate("debate", &["tile"], &["model"]);
        assert!(store.add_debate(&session_id, debate).is_err());
        let mut changed = store.get_session(&session_id).unwrap();
        changed.title = "Changed".to_string();
        assert!(store.save_session(&changed).is_err());

        std::fs::remove_dir(&file).unwrap();
        store.add_tile(&session_id, tile).unwrap();
        let session = store.get_session(&session_id).unwrap();
        assert_eq!(session.prompt_tiles.len(), 1);
        assert!(session.debates.is_empty());
        assert_eq!(session.title, "Session");
    }

    #[test]
    fn looking_at_a_canvas_does_not_move_it_up_the_list() {
        let (_dir, mut store, session_id) = store_with_session();
        let before = store.list_sessions().unwrap()[0].updated_at;

        store
            .update_viewport(&session_id, CanvasViewport::default())
            .unwrap();

        assert_eq!(store.list_sessions().unwrap()[0].updated_at, before);
    }

    #[test]
    fn a_deleted_debate_is_gone_and_cannot_be_updated() {
        let (_dir, mut store, session_id) = store_with_session();
        let debate = build_debate("debate", &["tile"], &["model"]);
        store
            .add_tile(&session_id, build_tile("tile", None, None, &["model"]))
            .unwrap();
        store.add_debate(&session_id, debate.clone()).unwrap();

        store.delete_tile(&session_id, "debate").unwrap();

        let session = store.get_session(&session_id).unwrap();
        assert!(session.debates.is_empty());
        assert_eq!(session.prompt_tiles.len(), 1);
        assert!(store.update_debate(&session_id, &debate).is_err());
    }

    #[test]
    fn updating_a_debate_keeps_where_the_user_moved_it() {
        let (_dir, mut store, session_id) = store_with_session();
        let mut debate = build_debate("debate", &["tile"], &["model"]);
        store.add_debate(&session_id, debate.clone()).unwrap();
        store
            .update_tile_position(
                &session_id,
                "debate",
                TilePositionUpdate {
                    x: 900.0,
                    y: 0.0,
                    width: None,
                    height: None,
                },
            )
            .unwrap();

        debate.recap = Some("Recap".to_string());
        store.update_debate(&session_id, &debate).unwrap();

        let saved = &store.get_session(&session_id).unwrap().debates[0];
        assert_eq!(saved.position.x, 900.0);
        assert_eq!(saved.recap.as_deref(), Some("Recap"));
    }

    #[test]
    fn an_old_tile_keeps_the_runtime_that_answers_it_again() {
        let (dir, mut store, session_id) = store_with_session();
        // Ollama was asked for a cloud model and failed; the local model answers now.
        let failed = build_tile("failed", None, None, &["openai/gpt-4o"]);
        store.add_tile(&session_id, failed).unwrap();
        let answer = TileResponseUpdate {
            model_id: "openai/gpt-4o".to_string(),
            model_name: "llama3.1:8b".to_string(),
            provider: "ollama".to_string(),
            content: "A local answer.".to_string(),
            status: ResponseStatus::Completed,
            error: None,
            cost_usd: None,
            context_notes: Vec::new(),
        };
        store.update_tile_response(&session_id, "failed", answer).unwrap();

        let session = CanvasStore::new(dir.path().to_path_buf())
            .get_session(&session_id)
            .unwrap();
        let provider = session.prompt_tiles[0].twin_llm_provider.as_deref();
        assert_eq!(provider, Some("ollama"));
    }

    #[test]
    fn a_new_answer_clears_the_memories_that_quote_the_old_one() {
        let (_dir, mut store, session_id) = store_with_session();
        for tile in [
            build_tile("root", None, None, &["a", "b"]),
            build_tile("child-a", Some("root"), Some("a"), &["a"]),
            build_tile("grandchild-a", Some("child-a"), Some("a"), &["a"]),
            build_tile("child-b", Some("root"), Some("b"), &["b"]),
        ] {
            store.add_tile(&session_id, tile).unwrap();
        }
        for key in ["root::a", "root::b", "child-a::a", "grandchild-a::a", "child-b::b"] {
            store
                .update_branch_memory(&session_id, key, CanvasWorkingMemory::default())
                .unwrap();
        }

        let mut answer = TileResponseUpdate {
            model_id: "a".to_string(),
            model_name: "a".to_string(),
            provider: "openrouter".to_string(),
            content: String::new(),
            status: ResponseStatus::Error,
            error: Some("boom".to_string()),
            cost_usd: None,
            context_notes: Vec::new(),
        };
        store
            .update_tile_response(&session_id, "root", answer.clone())
            .unwrap();
        let session = store.get_session(&session_id).unwrap();
        assert_eq!(session.branch_memories.len(), 5, "the old answer is kept");
        let old_time = session.prompt_tiles[0].responses["b"].created_at;

        answer.status = ResponseStatus::Completed;
        store
            .update_tile_response(&session_id, "root", answer)
            .unwrap();

        let session = store.get_session(&session_id).unwrap();
        let mut keys: Vec<&str> = session.branch_memories.keys().map(String::as_str).collect();
        keys.sort();
        assert_eq!(keys, ["child-b::b", "root::b"]);
        let new_time = session.prompt_tiles[0].responses["a"].created_at;
        assert!(new_time > old_time, "a new answer gets its own time");
    }
}
