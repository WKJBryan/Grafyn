use crate::models::note::{
    GraphEdgeKind, GraphEdgeProvenance, GraphNeighbor, GraphNodeKind, LinkDirection, Note,
    NoteMeta, ParsedLink, RelationType, TypedEdge,
};
use std::collections::{HashMap, HashSet};

/// Service for managing the note link graph (backlinks and outgoing links)
#[derive(Debug, Clone, Default)]
pub struct GraphIndex {
    /// Cached full notes so incremental updates can rebuild the graph accurately.
    notes: HashMap<String, Note>,
    /// Map from note ID to typed edges it links to
    outgoing: HashMap<String, Vec<TypedEdge>>,
    /// Map from note ID to typed edges that link to it (with reverse relation)
    backlinks: HashMap<String, Vec<TypedEdge>>,
    /// Map from note title to note ID for resolving wikilinks
    title_to_id: HashMap<String, String>,
    /// Map aliases to note IDs for resolving plain-text mentions
    alias_to_id: HashMap<String, String>,
    /// Map relative markdown paths to note IDs
    path_to_id: HashMap<String, String>,
    /// Cached note metadata for quick lookups
    note_meta: HashMap<String, NoteMeta>,
    /// Regular note ID -> topic hub IDs
    topic_memberships: HashMap<String, Vec<String>>,
    /// Topic hub ID -> member note IDs
    topic_hub_members: HashMap<String, Vec<String>>,
    /// Topic hub ID -> adjacent topic hub IDs
    topic_related: HashMap<String, Vec<String>>,
    /// Co-occurrence scores behind `topic_related`, kept so a link-only edit can
    /// subtract one note's contribution instead of rescoring the whole vault.
    topic_pairs: HashMap<(String, String), usize>,
}

impl GraphIndex {
    pub fn new() -> Self {
        Self::default()
    }

    /// Build the graph from full notes
    pub fn build_from_notes(&mut self, notes: &[Note]) {
        self.clear();
        for note in notes {
            self.notes.insert(note.id.clone(), note.clone());
        }
        self.rebuild_from_cached_notes();
    }

    fn rebuild_from_cached_notes(&mut self) {
        self.outgoing.clear();
        self.backlinks.clear();
        self.title_to_id.clear();
        self.alias_to_id.clear();
        self.path_to_id.clear();
        self.note_meta.clear();
        self.topic_memberships.clear();
        self.topic_hub_members.clear();
        self.topic_related.clear();

        // Sorted ids + first-wins so duplicate titles resolve the same way on every rebuild.
        let mut ordered = self.notes.values().collect::<Vec<_>>();
        ordered.sort_by(|left, right| left.id.cmp(&right.id));
        for note in ordered {
            self.title_to_id
                .entry(note.title.to_lowercase())
                .or_insert_with(|| note.id.clone());
            self.path_to_id
                .insert(note.relative_path.to_lowercase(), note.id.clone());
            for alias in &note.aliases {
                self.alias_to_id
                    .entry(alias.to_lowercase())
                    .or_insert_with(|| note.id.clone());
            }
            self.note_meta.insert(note.id.clone(), NoteMeta::from(note));
        }

        let ids = self.notes.keys().cloned().collect::<Vec<_>>();
        for id in ids {
            let edges = self.compute_outgoing(&self.notes[&id]);
            self.insert_outgoing(&id, edges);
        }

        let hub_ids = self
            .notes
            .values()
            .filter(|note| note.is_topic_hub())
            .map(|note| note.id.clone())
            .collect::<HashSet<_>>();

        for note in self.notes.values().filter(|note| !note.is_topic_hub()) {
            let membership = note
                .topic_hub_ids()
                .into_iter()
                .filter(|hub_id| hub_ids.contains(hub_id))
                .collect::<Vec<_>>();
            if membership.is_empty() {
                continue;
            }

            self.topic_memberships
                .insert(note.id.clone(), membership.clone());
            for hub_id in membership {
                self.topic_hub_members
                    .entry(hub_id)
                    .or_default()
                    .push(note.id.clone());
            }
        }

        let mut topic_pairs: HashMap<(String, String), usize> = HashMap::new();
        for note in self.notes.values() {
            for (pair, amount) in self.topic_contribution(note) {
                *topic_pairs.entry(pair).or_default() += amount;
            }
        }
        self.topic_pairs = topic_pairs;
        self.rebuild_topic_related();
    }

    /// Typed outgoing edges for one note, deduped by target: explicit links first,
    /// then inferred ones.
    fn compute_outgoing(&self, note: &Note) -> Vec<TypedEdge> {
        let auto_inserted = note.auto_inserted_link_ids();
        let mut edges: Vec<TypedEdge> = Vec::new();
        for parsed_link in &note.parsed_links {
            let Some(target_id) = self.resolve_target_id(parsed_link) else {
                continue;
            };
            if edges.iter().any(|edge| edge.target_id == target_id) {
                continue;
            }
            let provenance = if auto_inserted.iter().any(|id| id == &target_id) {
                GraphEdgeProvenance::AutoInserted
            } else {
                GraphEdgeProvenance::Explicit
            };
            edges.push(TypedEdge {
                target_id,
                relation: parsed_link.relation.clone(),
                provenance,
            });
        }
        for inferred_target_id in note.inferred_link_ids() {
            if inferred_target_id == note.id
                || edges
                    .iter()
                    .any(|edge| edge.target_id == inferred_target_id)
            {
                continue;
            }
            edges.push(TypedEdge {
                target_id: inferred_target_id,
                relation: RelationType::Untyped,
                provenance: GraphEdgeProvenance::Inferred,
            });
        }
        edges
    }

    /// Records `edges` as `source_id`'s outgoing edges plus their reverse backlinks.
    fn insert_outgoing(&mut self, source_id: &str, edges: Vec<TypedEdge>) {
        for edge in &edges {
            self.backlinks
                .entry(edge.target_id.clone())
                .or_default()
                .push(TypedEdge {
                    target_id: source_id.to_string(),
                    relation: edge.relation.reverse(),
                    provenance: edge.provenance.clone(),
                });
        }
        self.outgoing.insert(source_id.to_string(), edges);
    }

    /// Removes `source_id`'s outgoing edges and the backlinks they created.
    fn remove_outgoing(&mut self, source_id: &str) {
        let Some(edges) = self.outgoing.remove(source_id) else {
            return;
        };
        for edge in edges {
            if let Some(backlinks) = self.backlinks.get_mut(&edge.target_id) {
                backlinks.retain(|backlink| backlink.target_id != source_id);
                if backlinks.is_empty() {
                    self.backlinks.remove(&edge.target_id);
                }
            }
        }
    }

    /// The topic-hub pair scores one regular note adds: +1 for each pair of hubs it
    /// belongs to, +2 for each (own hub, linked note's hub) pair.
    fn topic_contribution(&self, note: &Note) -> Vec<((String, String), usize)> {
        if note.is_topic_hub() {
            return Vec::new();
        }
        let mut pairs = Vec::new();
        let source_hubs = self
            .topic_memberships
            .get(&note.id)
            .cloned()
            .unwrap_or_default();
        for index in 0..source_hubs.len() {
            for next in (index + 1)..source_hubs.len() {
                pairs.push((topic_pair_key(&source_hubs[index], &source_hubs[next]), 1));
            }
        }
        if source_hubs.is_empty() {
            return pairs;
        }
        for parsed_link in &note.parsed_links {
            let Some(target_id) = self.resolve_target_id(parsed_link) else {
                continue;
            };
            let target_hubs = self.effective_topic_hubs(&target_id);
            for source_hub in &source_hubs {
                for target_hub in &target_hubs {
                    if source_hub != target_hub {
                        pairs.push((topic_pair_key(source_hub, target_hub), 2));
                    }
                }
            }
        }
        pairs
    }

    fn rebuild_topic_related(&mut self) {
        self.topic_related.clear();
        for ((left, right), score) in &self.topic_pairs {
            if *score == 0 {
                continue;
            }
            self.topic_related
                .entry(left.clone())
                .or_default()
                .push(right.clone());
            self.topic_related
                .entry(right.clone())
                .or_default()
                .push(left.clone());
        }
        for neighbors in self.topic_related.values_mut() {
            neighbors.sort();
            neighbors.dedup();
        }
    }

    /// Applies an edit that changed only a note's links (not its title, aliases,
    /// path or topic metadata, which other notes' links resolve against): swaps
    /// that note's edges and topic-pair contribution without a full rebuild.
    fn apply_link_only_change(&mut self, note: &Note) {
        if let Some(old) = self.notes.get(&note.id).cloned() {
            for (pair, amount) in self.topic_contribution(&old) {
                if let Some(score) = self.topic_pairs.get_mut(&pair) {
                    *score = score.saturating_sub(amount);
                    if *score == 0 {
                        self.topic_pairs.remove(&pair);
                    }
                }
            }
        }
        self.remove_outgoing(&note.id);
        self.notes.insert(note.id.clone(), note.clone());
        self.note_meta.insert(note.id.clone(), NoteMeta::from(note));
        let edges = self.compute_outgoing(note);
        self.insert_outgoing(&note.id, edges);
        for (pair, amount) in self.topic_contribution(note) {
            *self.topic_pairs.entry(pair).or_default() += amount;
        }
        self.rebuild_topic_related();
    }

    /// Clear the index
    pub fn clear(&mut self) {
        self.notes.clear();
        self.outgoing.clear();
        self.backlinks.clear();
        self.title_to_id.clear();
        self.alias_to_id.clear();
        self.path_to_id.clear();
        self.note_meta.clear();
        self.topic_memberships.clear();
        self.topic_hub_members.clear();
        self.topic_related.clear();
        self.topic_pairs.clear();
    }

    /// Add or update a note in the index
    pub fn update_note(&mut self, note: &Note) {
        self.update_notes(std::slice::from_ref(note));
    }

    /// Upserts notes; adjacency is rebuilt (from the cache, no disk) only when a
    /// change can move an edge or a title/alias/path resolution.
    pub fn update_notes(&mut self, notes: &[Note]) {
        let mut rebuild = false;
        for note in notes {
            match self.notes.get(&note.id) {
                Some(old) if old == note => continue,
                Some(old) if same_graph_shape(old, note) => {
                    self.note_meta.insert(note.id.clone(), NoteMeta::from(note));
                }
                Some(old) if !rebuild && same_resolution_shape(old, note) => {
                    self.apply_link_only_change(note);
                    continue;
                }
                _ => rebuild = true,
            }
            self.notes.insert(note.id.clone(), note.clone());
        }
        if rebuild {
            self.rebuild_from_cached_notes();
        }
    }

    /// Same result as `build_from_notes`, but only clones and re-resolves what changed.
    pub fn sync_notes(&mut self, notes: &[Note]) {
        let ids = notes
            .iter()
            .map(|note| note.id.as_str())
            .collect::<HashSet<_>>();
        if ids.len() != self.notes.len() || !self.notes.keys().all(|id| ids.contains(id.as_str())) {
            self.build_from_notes(notes);
            return;
        }
        self.update_notes(notes);
    }

    /// Remove a note from the index
    pub fn remove_note(&mut self, note_id: &str) {
        self.notes.remove(note_id);
        self.rebuild_from_cached_notes();
    }

    /// Get all notes that link to the given note (backlinks)
    pub fn get_backlinks(&self, note_id: &str) -> Vec<NoteMeta> {
        self.backlinks
            .get(note_id)
            .map(|edges| {
                edges
                    .iter()
                    .filter_map(|e| self.note_meta.get(&e.target_id).cloned())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Get all notes that the given note links to (outgoing links)
    #[cfg(test)]
    pub fn get_outgoing(&self, note_id: &str) -> Vec<NoteMeta> {
        self.outgoing
            .get(note_id)
            .map(|edges| {
                edges
                    .iter()
                    .filter_map(|e| self.note_meta.get(&e.target_id).cloned())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Get typed backlinks with relationship information
    pub fn get_typed_backlinks(&self, note_id: &str) -> Vec<(NoteMeta, RelationType)> {
        self.backlinks
            .get(note_id)
            .map(|edges| {
                edges
                    .iter()
                    .filter_map(|e| {
                        self.note_meta
                            .get(&e.target_id)
                            .map(|meta| (meta.clone(), e.relation.clone()))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Get typed outgoing links with relationship information
    pub fn get_typed_outgoing(&self, note_id: &str) -> Vec<(NoteMeta, RelationType)> {
        self.outgoing
            .get(note_id)
            .map(|edges| {
                edges
                    .iter()
                    .filter_map(|e| {
                        self.note_meta
                            .get(&e.target_id)
                            .map(|meta| (meta.clone(), e.relation.clone()))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Get all neighbors (both backlinks and outgoing) with typed relationships
    pub fn get_neighbors(&self, note_id: &str) -> Vec<GraphNeighbor> {
        let mut neighbors = Vec::new();

        // Add outgoing links
        if let Some(outgoing) = self.outgoing.get(note_id) {
            for edge in outgoing {
                if let Some(meta) = self.note_meta.get(&edge.target_id) {
                    neighbors.push(GraphNeighbor {
                        note: meta.clone(),
                        direction: LinkDirection::Outgoing,
                        relation: edge.relation.clone(),
                    });
                }
            }
        }

        // Add backlinks
        if let Some(backlinks) = self.backlinks.get(note_id) {
            for edge in backlinks {
                if let Some(meta) = self.note_meta.get(&edge.target_id) {
                    neighbors.push(GraphNeighbor {
                        note: meta.clone(),
                        direction: LinkDirection::Backlink,
                        relation: edge.relation.clone(),
                    });
                }
            }
        }

        neighbors
    }

    /// Get notes with no incoming or outgoing links
    pub fn get_unlinked(&self) -> Vec<NoteMeta> {
        self.note_meta
            .iter()
            .filter(|(id, _)| {
                let has_outgoing = self
                    .outgoing
                    .get(*id)
                    .map(|s| !s.is_empty())
                    .unwrap_or(false);
                let has_backlinks = self
                    .backlinks
                    .get(*id)
                    .map(|s| !s.is_empty())
                    .unwrap_or(false);
                let has_topic_membership = self
                    .topic_memberships
                    .get(*id)
                    .map(|s| !s.is_empty())
                    .unwrap_or(false);
                let has_topic_members = self
                    .topic_hub_members
                    .get(*id)
                    .map(|s| !s.is_empty())
                    .unwrap_or(false);
                let has_topic_related = self
                    .topic_related
                    .get(*id)
                    .map(|s| !s.is_empty())
                    .unwrap_or(false);
                !has_outgoing
                    && !has_backlinks
                    && !has_topic_membership
                    && !has_topic_members
                    && !has_topic_related
            })
            .map(|(_, meta)| meta.clone())
            .collect()
    }

    /// Get note metadata by ID
    pub fn get_note_meta(&self, note_id: &str) -> Option<NoteMeta> {
        self.note_meta.get(note_id).cloned()
    }

    pub fn get_note_topic_hub_ids(&self, note_id: &str) -> Vec<String> {
        if self
            .notes
            .get(note_id)
            .map(|note| note.is_topic_hub())
            .unwrap_or(false)
        {
            return vec![note_id.to_string()];
        }

        self.topic_memberships
            .get(note_id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn topic_relation_score(&self, source_note_id: &str, target_note_id: &str) -> f64 {
        let source_hubs = self.effective_topic_hubs(source_note_id);
        let target_hubs = self.effective_topic_hubs(target_note_id);

        if source_hubs.is_empty() || target_hubs.is_empty() {
            return 0.0;
        }

        if source_hubs
            .iter()
            .any(|hub_id| target_hubs.contains(hub_id))
        {
            return 1.0;
        }

        for source_hub in &source_hubs {
            for target_hub in &target_hubs {
                if self
                    .topic_related
                    .get(source_hub)
                    .map(|neighbors| neighbors.contains(target_hub))
                    .unwrap_or(false)
                {
                    return 0.55;
                }
            }
        }

        0.0
    }

    /// Get the full graph structure for visualization
    pub fn get_full_graph(&self) -> FullGraph {
        let mut nodes = Vec::new();
        let mut links = Vec::new();

        // Build nodes from all known notes
        for (id, meta) in &self.note_meta {
            let backlink_count = self.backlinks.get(id).map(|s| s.len()).unwrap_or(0);
            let is_topic_hub = self
                .notes
                .get(id)
                .map(|note| note.is_topic_hub())
                .unwrap_or(false);
            let topic_key = self.notes.get(id).and_then(|note| note.topic_key());

            nodes.push(GraphNode {
                id: id.clone(),
                label: meta.title.clone(),
                val: backlink_count + 1,
                note_type: if is_topic_hub {
                    "hub".to_string()
                } else {
                    "general".to_string()
                },
                tags: meta.tags.clone(),
                group: if is_topic_hub {
                    "#f59e0b".to_string()
                } else {
                    "#6b7280".to_string()
                },
                node_kind: if is_topic_hub {
                    GraphNodeKind::TopicHub
                } else {
                    GraphNodeKind::Note
                },
                topic_key,
            });
        }

        // Build links from outgoing map
        for (source, edges) in &self.outgoing {
            for edge in edges {
                if self.is_topic_membership_pair(source, &edge.target_id) {
                    continue;
                }
                links.push(GraphLink {
                    source: source.clone(),
                    target: edge.target_id.clone(),
                    relation: edge.relation.to_string(),
                    edge_kind: GraphEdgeKind::NoteLink,
                    provenance: edge.provenance.clone(),
                });
            }
        }

        for (note_id, hub_ids) in &self.topic_memberships {
            for hub_id in hub_ids {
                links.push(GraphLink {
                    source: note_id.clone(),
                    target: hub_id.clone(),
                    relation: "topic_membership".to_string(),
                    edge_kind: GraphEdgeKind::TopicMembership,
                    provenance: GraphEdgeProvenance::Topic,
                });
            }
        }

        let mut seen_topic_pairs = HashSet::new();
        for (hub_id, neighbors) in &self.topic_related {
            for neighbor_id in neighbors {
                let pair = if hub_id <= neighbor_id {
                    (hub_id.clone(), neighbor_id.clone())
                } else {
                    (neighbor_id.clone(), hub_id.clone())
                };
                if !seen_topic_pairs.insert(pair.clone()) {
                    continue;
                }

                links.push(GraphLink {
                    source: pair.0,
                    target: pair.1,
                    relation: "topic_related".to_string(),
                    edge_kind: GraphEdgeKind::TopicRelated,
                    provenance: GraphEdgeProvenance::Topic,
                });
            }
        }

        FullGraph { nodes, links }
    }

    /// Get statistics about the graph
    pub fn stats(&self) -> GraphStats {
        let total_notes = self.note_meta.len();
        let note_links: usize = self.outgoing.values().map(|edges| edges.len()).sum();
        let membership_links: usize = self
            .topic_memberships
            .values()
            .map(|edges| edges.len())
            .sum();
        let topic_links: usize = self
            .topic_related
            .values()
            .map(|edges| edges.len())
            .sum::<usize>()
            / 2;
        let total_links = note_links + membership_links + topic_links;
        let notes_with_backlinks = self.backlinks.values().filter(|s| !s.is_empty()).count();
        let orphan_notes = self.get_unlinked().len();

        GraphStats {
            total_notes,
            total_links,
            notes_with_backlinks,
            orphan_notes,
        }
    }

    fn effective_topic_hubs(&self, note_id: &str) -> Vec<String> {
        if self
            .notes
            .get(note_id)
            .map(|note| note.is_topic_hub())
            .unwrap_or(false)
        {
            return vec![note_id.to_string()];
        }

        self.topic_memberships
            .get(note_id)
            .cloned()
            .unwrap_or_default()
    }

    fn is_topic_membership_pair(&self, source_id: &str, target_id: &str) -> bool {
        self.topic_memberships
            .get(source_id)
            .map(|hub_ids| hub_ids.iter().any(|hub_id| hub_id == target_id))
            .unwrap_or(false)
            || self
                .topic_hub_members
                .get(source_id)
                .map(|member_ids| member_ids.iter().any(|member_id| member_id == target_id))
                .unwrap_or(false)
    }

    fn resolve_target_id(&self, parsed_link: &ParsedLink) -> Option<String> {
        parsed_link.lookup_keys().iter().find_map(|key| {
            self.path_to_id
                .get(key)
                .or_else(|| self.title_to_id.get(key))
                .or_else(|| self.alias_to_id.get(key))
                .cloned()
        })
    }
}

/// Full graph structure for visualization (nodes + links)
#[derive(Debug, Clone, serde::Serialize)]
pub struct FullGraph {
    pub nodes: Vec<GraphNode>,
    pub links: Vec<GraphLink>,
}

/// A node in the full graph visualization
#[derive(Debug, Clone, serde::Serialize)]
pub struct GraphNode {
    pub id: String,
    pub label: String,
    pub val: usize,
    pub note_type: String,
    pub tags: Vec<String>,
    pub group: String,
    pub node_kind: GraphNodeKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topic_key: Option<String>,
}

/// A directed link between two nodes with relationship type
#[derive(Debug, Clone, serde::Serialize)]
pub struct GraphLink {
    pub source: String,
    pub target: String,
    pub relation: String,
    pub edge_kind: GraphEdgeKind,
    pub provenance: GraphEdgeProvenance,
}

/// True when every input the adjacency/topic rebuild reads is identical, so only metadata moved.
fn same_graph_shape(old: &Note, new: &Note) -> bool {
    old.title == new.title
        && old.relative_path == new.relative_path
        && old.aliases == new.aliases
        && old.parsed_links == new.parsed_links
        && old.is_topic_hub() == new.is_topic_hub()
        && old.topic_key() == new.topic_key()
        && old.topic_hub_ids() == new.topic_hub_ids()
        && old.inferred_link_ids() == new.inferred_link_ids()
        && old.auto_inserted_link_ids() == new.auto_inserted_link_ids()
}

/// True when two versions of a note differ at most in their own outgoing links,
/// so no other note's link resolution or topic membership can change.
fn same_resolution_shape(old: &Note, new: &Note) -> bool {
    old.title == new.title
        && old.relative_path == new.relative_path
        && old.aliases == new.aliases
        && old.is_topic_hub() == new.is_topic_hub()
        && old.topic_key() == new.topic_key()
        && old.topic_hub_ids() == new.topic_hub_ids()
}

fn topic_pair_key(left: &str, right: &str) -> (String, String) {
    if left <= right {
        (left.to_string(), right.to_string())
    } else {
        (right.to_string(), left.to_string())
    }
}

/// Statistics about the note graph
#[derive(Debug, Clone, serde::Serialize)]
pub struct GraphStats {
    pub total_notes: usize,
    pub total_links: usize,
    pub notes_with_backlinks: usize,
    pub orphan_notes: usize,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::note::{NoteStatus, ParsedLink};
    use chrono::Utc;
    use std::collections::HashMap;

    fn make_note(id: &str, title: &str, links: Vec<(&str, RelationType)>) -> Note {
        Note {
            id: id.to_string(),
            title: title.to_string(),
            content: format!("Content of {}", title),
            relative_path: format!("{}.md", id),
            aliases: Vec::new(),
            status: NoteStatus::Draft,
            tags: Vec::new(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            schema_version: crate::models::note::CURRENT_NOTE_SCHEMA_VERSION,
            migration_source: None,
            parsed_links: links
                .into_iter()
                .map(|(target_title, relation)| ParsedLink {
                    target_title: target_title.to_string(),
                    target_path: None,
                    relation,
                })
                .collect(),
            properties: HashMap::new(),
            ..Default::default()
        }
    }

    #[test]
    fn update_note_resolves_links_from_existing_notes() {
        let mut graph = GraphIndex::new();
        let source = make_note("source", "Source", vec![("Target", RelationType::Related)]);

        graph.build_from_notes(&[source]);
        assert!(graph.get_outgoing("source").is_empty());

        graph.update_note(&make_note("target", "Target", vec![]));

        let outgoing = graph.get_outgoing("source");
        let backlinks = graph.get_backlinks("target");

        assert_eq!(outgoing.len(), 1);
        assert_eq!(outgoing[0].id, "target");
        assert_eq!(backlinks.len(), 1);
        assert_eq!(backlinks[0].id, "source");
    }

    #[test]
    fn update_note_rebuilds_links_after_title_change() {
        let mut graph = GraphIndex::new();
        let source = make_note(
            "source",
            "Source",
            vec![("Renamed Target", RelationType::Supports)],
        );
        let target = make_note("target", "Old Target", vec![]);

        graph.build_from_notes(&[source, target]);
        assert!(graph.get_backlinks("target").is_empty());

        graph.update_note(&make_note("target", "Renamed Target", vec![]));

        let backlinks = graph.get_backlinks("target");
        assert_eq!(backlinks.len(), 1);
        assert_eq!(backlinks[0].id, "source");
    }

    #[test]
    fn duplicate_titles_resolve_to_lowest_id_on_every_rebuild() {
        // Fresh HashMaps get fresh random seeds, so repeated builds exercise many iteration orders.
        for round in 0..32 {
            let mut notes = vec![
                make_note(
                    "source",
                    "Source",
                    vec![("Meeting Notes", RelationType::Related)],
                ),
                make_note("meeting-b", "Meeting Notes", vec![]),
                make_note("meeting-a", "Meeting Notes", vec![]),
            ];
            notes.rotate_left(round % 3);
            let mut graph = GraphIndex::new();
            graph.build_from_notes(&notes);
            let outgoing = graph.get_outgoing("source");
            assert_eq!(outgoing.len(), 1);
            assert_eq!(outgoing[0].id, "meeting-a", "round {round}");
        }
    }

    fn backlink_ids(graph: &GraphIndex, id: &str) -> Vec<String> {
        let mut ids = graph
            .get_backlinks(id)
            .into_iter()
            .map(|meta| meta.id)
            .collect::<Vec<_>>();
        ids.sort();
        ids
    }

    #[test]
    fn sync_notes_patches_content_edits_and_rebuilds_link_edits() {
        let a = make_note("a", "A", vec![("B", RelationType::Related)]);
        let b = make_note("b", "B", vec![]);
        let c = make_note("c", "C", vec![]);
        let mut graph = GraphIndex::new();
        graph.build_from_notes(&[a.clone(), b.clone(), c.clone()]);

        // Content-only edit: edges unchanged, metadata refreshed.
        let mut a_edit = a.clone();
        a_edit.content = "new body".into();
        a_edit.tags = vec!["fresh".into()];
        graph.sync_notes(&[a_edit.clone(), b.clone(), c.clone()]);
        assert_eq!(backlink_ids(&graph, "b"), vec!["a"]);
        assert_eq!(graph.get_backlinks("b")[0].tags, vec!["fresh".to_string()]);

        // Link edit: the backlink moves from B to C.
        let a_relinked = make_note("a", "A", vec![("C", RelationType::Related)]);
        graph.sync_notes(&[a_relinked.clone(), b.clone(), c.clone()]);
        assert!(backlink_ids(&graph, "b").is_empty());
        assert_eq!(backlink_ids(&graph, "c"), vec!["a"]);

        // Removal falls back to a full build.
        graph.sync_notes(&[b.clone(), c.clone()]);
        assert!(backlink_ids(&graph, "c").is_empty());
        assert!(graph.get_outgoing("a").is_empty());
    }

    type EdgeSnapshot = Vec<(String, Vec<String>)>;

    fn edge_snapshot(map: &HashMap<String, Vec<TypedEdge>>) -> EdgeSnapshot {
        let mut entries = map
            .iter()
            .filter(|(_, edges)| !edges.is_empty())
            .map(|(id, edges)| {
                let mut rendered = edges
                    .iter()
                    .map(|edge| {
                        format!(
                            "{}|{:?}|{:?}",
                            edge.target_id, edge.relation, edge.provenance
                        )
                    })
                    .collect::<Vec<_>>();
                rendered.sort();
                (id.clone(), rendered)
            })
            .collect::<Vec<_>>();
        entries.sort();
        entries
    }

    fn graph_snapshot(
        graph: &GraphIndex,
    ) -> (EdgeSnapshot, EdgeSnapshot, Vec<(String, Vec<String>)>) {
        let mut related = graph
            .topic_related
            .iter()
            .map(|(id, hubs)| (id.clone(), hubs.clone()))
            .collect::<Vec<_>>();
        related.sort();
        (
            edge_snapshot(&graph.outgoing),
            edge_snapshot(&graph.backlinks),
            related,
        )
    }

    #[test]
    fn link_only_edits_match_a_full_rebuild() {
        let mut hub_one = make_note("hub-one", "Hub One", vec![]);
        hub_one.set_topic_hub_metadata(true, Some("one".to_string()), Vec::new(), Vec::new());
        let mut hub_two = make_note("hub-two", "Hub Two", vec![]);
        hub_two.set_topic_hub_metadata(true, Some("two".to_string()), Vec::new(), Vec::new());
        let mut alpha = make_note("alpha", "Alpha", vec![("Beta", RelationType::Supports)]);
        alpha.set_topic_hub_metadata(false, None, vec!["hub-one".to_string()], Vec::new());
        let mut beta = make_note("beta", "Beta", vec![("Gamma", RelationType::Related)]);
        beta.set_topic_hub_metadata(false, None, vec!["hub-two".to_string()], Vec::new());
        let mut gamma = make_note("gamma", "Gamma", vec![]);
        gamma.set_topic_hub_metadata(
            false,
            None,
            vec!["hub-one".to_string(), "hub-two".to_string()],
            Vec::new(),
        );

        let mut graph = GraphIndex::new();
        graph.build_from_notes(&[
            hub_one.clone(),
            hub_two.clone(),
            alpha.clone(),
            beta.clone(),
            gamma.clone(),
        ]);

        // Alpha drops its link to Beta and gains typed links to Gamma and a missing note.
        let mut edited_alpha = make_note(
            "alpha",
            "Alpha",
            vec![
                ("Gamma", RelationType::Questions),
                ("Nowhere", RelationType::Related),
            ],
        );
        edited_alpha.set_topic_hub_metadata(false, None, vec!["hub-one".to_string()], Vec::new());
        graph.update_note(&edited_alpha);
        // Beta stops linking anywhere.
        let mut edited_beta = make_note("beta", "Beta", vec![]);
        edited_beta.set_topic_hub_metadata(false, None, vec!["hub-two".to_string()], Vec::new());
        graph.update_note(&edited_beta);

        let mut rebuilt = GraphIndex::new();
        rebuilt.build_from_notes(&[hub_one, hub_two, edited_alpha, edited_beta, gamma]);
        assert_eq!(graph_snapshot(&graph), graph_snapshot(&rebuilt));
        assert_eq!(graph.get_backlinks("gamma").len(), 1);
        assert!(graph.get_backlinks("beta").is_empty());
    }

    #[test]
    fn heading_embed_alias_and_relative_links_create_edges() {
        let vault = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(vault.path().join("sub")).unwrap();
        for (path, content) in [
            ("target.md", "# Target\n\nBody"),
            ("my note.md", "# Spaced\n\nBody"),
            (
                "c.md",
                "---\ntitle: 'C# notes'\naliases: [Sharp]\n---\n\nBody",
            ),
            ("outside.md", "# Outside\n\nBody"),
            ("sub/heading.md", "[[Target#Some Heading]]"),
            ("sub/block.md", "[[Target#^abc|shown]]"),
            ("sub/embed.md", "![[Target#Some Heading]]"),
            ("sub/relative.md", "[x](../target.md#part)"),
            ("sub/path.md", "[[sub/heading]]"),
            ("sub/encoded.md", "[x](./../my%20note.md)"),
            ("sub/titled.md", "[[C# notes]]"),
            ("sub/alias.md", "[[Sharp#Intro]]"),
            ("sub/own.md", "[[#Some Heading]]"),
            ("sub/escape.md", "[x](../../outside.md)"),
        ] {
            std::fs::write(vault.path().join(path), content).unwrap();
        }
        let store = crate::services::knowledge_store::KnowledgeStore::new(
            vault.path().to_path_buf(),
            data.path().to_path_buf(),
        );
        let notes = store.cached_full_notes();
        let mut graph = GraphIndex::new();
        graph.build_from_notes(&notes);
        let linked = |path: &str| {
            let id = &notes.iter().find(|n| n.relative_path == path).unwrap().id;
            let outgoing = graph.get_outgoing(id);
            outgoing.into_iter().map(|n| n.title).collect::<Vec<_>>()
        };

        for path in ["heading", "block", "embed", "relative"] {
            assert_eq!(linked(&format!("sub/{path}.md")), ["Target"], "{path}");
        }
        assert_eq!(linked("sub/path.md"), ["heading"]);
        assert_eq!(linked("sub/encoded.md"), ["Spaced"]);
        assert_eq!(linked("sub/titled.md"), ["C# notes"]);
        assert_eq!(linked("sub/alias.md"), ["C# notes"]);
        assert!(linked("sub/own.md").is_empty());
        assert!(linked("sub/escape.md").is_empty());
    }
}
