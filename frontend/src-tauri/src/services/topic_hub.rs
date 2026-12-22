use crate::models::note::{
    Note, NoteCreate, NoteStatus, NoteUpdate, PROP_IS_TOPIC_HUB, PROP_TOPIC_ALIASES, PROP_TOPIC_KEY,
};
use crate::services::canvas_block;
use crate::services::knowledge_store::KnowledgeStore;
use anyhow::Result;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

#[derive(Debug, Clone, Default)]
pub struct TopicHubSyncResult {
    pub all_notes: Vec<Note>,
    pub changed_note_ids: Vec<String>,
    pub removed_note_ids: Vec<String>,
}

#[derive(Debug, Clone)]
struct HubRecord {
    hub_id: String,
    topic_key: String,
    aliases: HashSet<String>,
}

#[derive(Debug, Clone, Default)]
struct HubRegistry {
    by_id: BTreeMap<String, HubRecord>,
    by_alias: HashMap<String, String>,
}

impl HubRegistry {
    fn insert(&mut self, note: &Note) {
        let topic_key = note
            .topic_key()
            .unwrap_or_else(|| normalize_topic_key(&strip_hub_prefix(&note.title)));
        let aliases = note
            .topic_aliases()
            .into_iter()
            .chain(std::iter::once(topic_key.clone()))
            .chain(std::iter::once(normalize_topic_key(&strip_hub_prefix(
                &note.title,
            ))))
            .filter(|value| !value.is_empty())
            .collect::<HashSet<_>>();

        let record = HubRecord {
            hub_id: note.id.clone(),
            topic_key: topic_key.clone(),
            aliases: aliases.clone(),
        };

        for alias in &aliases {
            self.by_alias
                .entry(alias.clone())
                .or_insert_with(|| note.id.clone());
        }
        self.by_alias
            .entry(topic_key)
            .or_insert_with(|| note.id.clone());
        self.by_id.insert(note.id.clone(), record);
    }

    fn get(&self, hub_id: &str) -> Option<&HubRecord> {
        self.by_id.get(hub_id)
    }

    fn resolve(&self, seed: &str) -> Option<String> {
        let normalized = canonical_topic_key(seed)?;

        if let Some(hub_id) = self.by_alias.get(&normalized) {
            return Some(hub_id.clone());
        }

        let mut best_match: Option<(&HubRecord, f64)> = None;
        for hub in self.by_id.values() {
            let score = hub
                .aliases
                .iter()
                .map(|alias| fuzzy_topic_score(&normalized, alias))
                .fold(0.0_f64, f64::max);
            if score < 0.74 {
                continue;
            }

            match best_match {
                Some((_, current_score)) if current_score >= score => {}
                _ => best_match = Some((hub, score)),
            }
        }

        best_match.map(|(hub, _)| hub.hub_id.clone())
    }
}

/// Hub upkeep is derived data, so a file that cannot be written is logged and skipped.
pub fn sync_topic_hubs(store: &mut KnowledgeStore) -> TopicHubSyncResult {
    let mut changed_note_ids = BTreeSet::new();
    let mut removed_note_ids = BTreeSet::new();
    update_topic_hubs(store, &mut changed_note_ids, &mut removed_note_ids);

    TopicHubSyncResult {
        all_notes: store.cached_full_notes(),
        changed_note_ids: changed_note_ids.into_iter().collect(),
        removed_note_ids: removed_note_ids.into_iter().collect(),
    }
}

fn update_topic_hubs(
    store: &mut KnowledgeStore,
    changed_note_ids: &mut BTreeSet<String>,
    removed_note_ids: &mut BTreeSet<String>,
) {
    // One stamp walk picks up external edits; every later read is from the store's
    // cache, which each store write below refreshes itself. Maps are ordered by id
    // so ties resolve the same way on every sync.
    store.refresh_cache();
    let mut notes_by_id = store
        .cached_full_notes()
        .into_iter()
        .map(|note| (note.id.clone(), note))
        .collect::<BTreeMap<_, _>>();

    let existing_hub_ids = notes_by_id
        .values()
        .filter(|note| note.is_topic_hub())
        .map(|note| note.id.clone())
        .collect::<Vec<_>>();

    for hub_id in existing_hub_ids {
        let Some(current) = notes_by_id.get(&hub_id).cloned() else {
            continue;
        };
        if should_remove_noisy_auto_hub(&current) {
            if delete_hub(store, &current.id, removed_note_ids) {
                notes_by_id.remove(&current.id);
            }
            continue;
        }
        // User-authored notes that merely look like hubs (tag `hub`, "Hub: " title) are never rewritten.
        if !is_auto_topic_hub(&current) {
            continue;
        }

        let desired = standardize_existing_hub(&current);
        if let Some(updated) = persist_or_log(store, &current, &desired) {
            changed_note_ids.insert(updated.id.clone());
            notes_by_id.insert(updated.id.clone(), updated);
        }
    }

    remove_duplicate_auto_hubs(store, &mut notes_by_id, removed_note_ids);

    let mut registry = build_hub_registry(notes_by_id.values());
    let graph_cluster_seeds = infer_graph_cluster_topic_seeds(&notes_by_id);

    // A note whose frontmatter is not valid YAML is never edited here, so it gets no hub.
    let note_seeds = notes_by_id
        .values()
        .filter(|note| !note.is_topic_hub() && !note.has_broken_frontmatter)
        .map(|note| {
            let seeds = candidate_topic_seeds(note, graph_cluster_seeds.get(&note.id));
            (note.id.clone(), seeds)
        })
        .collect::<Vec<_>>();

    // Create every missing hub before assigning notes: a fuzzy match made against a
    // half-built registry could change on the next sync.
    for seed in note_seeds.iter().flat_map(|(_, seeds)| seeds) {
        if registry.resolve(seed).is_none() {
            match create_topic_hub_note(store, seed) {
                Ok(created) => {
                    changed_note_ids.insert(created.id.clone());
                    registry.insert(&created);
                }
                Err(error) => log::error!("Failed to create topic hub '{seed}': {error:#}"),
            }
        }
    }

    let mut unsaved = Vec::new();
    for (note_id, topic_seeds) in note_seeds {
        let Some(current) = notes_by_id.get(&note_id).cloned() else {
            continue;
        };

        let mut resolved_hub_ids = Vec::new();
        let mut primary_topic_key = None;

        for seed in topic_seeds {
            let Some(hub_id) = registry.resolve(&seed) else {
                continue;
            };

            if resolved_hub_ids.contains(&hub_id) {
                continue;
            }

            if primary_topic_key.is_none() {
                primary_topic_key = registry.get(&hub_id).map(|hub| hub.topic_key.clone());
            }
            resolved_hub_ids.push(hub_id);
        }

        let mut desired = current.clone();
        desired.set_topic_hub_metadata(false, primary_topic_key, resolved_hub_ids, Vec::new());
        match persist_if_changed(store, &current, &desired) {
            Ok(Some(updated)) => {
                changed_note_ids.insert(updated.id);
            }
            Ok(None) => {}
            Err(error) => {
                log::error!("Failed to store the topics of note '{note_id}': {error:#}");
                unsaved.push(desired);
            }
        }
    }

    // An unsaved note still counts as a member: its hub would otherwise be created and
    // deleted again on every sync.
    let refreshed_notes = store.cached_full_notes();
    notes_by_id = refreshed_notes
        .into_iter()
        .chain(unsaved)
        .map(|note| (note.id.clone(), note))
        .collect::<BTreeMap<_, _>>();

    let memberships = build_memberships(notes_by_id.values());
    let (current_hub_ids, empty_hub_ids): (Vec<_>, Vec<_>) = notes_by_id
        .values()
        .filter(|note| note.is_topic_hub() && is_auto_topic_hub(note))
        .map(|note| note.id.clone())
        .partition(|hub_id| memberships.contains_key(hub_id));
    // Before the related hubs are built, so no page lists a hub that is gone.
    for hub_id in empty_hub_ids {
        if delete_hub(store, &hub_id, removed_note_ids) {
            notes_by_id.remove(&hub_id);
            changed_note_ids.remove(&hub_id);
        }
    }
    // Rewriting a hub page below changes no title, path or alias, so one index serves all.
    let ref_to_id = build_note_reference_index(notes_by_id.values());
    let related_hubs = build_related_hubs(&notes_by_id, &memberships, &ref_to_id);

    for hub_id in current_hub_ids {
        let Some(current) = notes_by_id.get(&hub_id).cloned() else {
            continue;
        };
        let members = memberships.get(&hub_id).cloned().unwrap_or_default();
        let related = related_hubs.get(&hub_id).cloned().unwrap_or_default();
        let desired = rewrite_hub_note(&current, &members, &related, &notes_by_id, &ref_to_id);
        if let Some(updated) = persist_or_log(store, &current, &desired) {
            changed_note_ids.insert(updated.id.clone());
            notes_by_id.insert(updated.id.clone(), updated);
        }
    }
}

fn delete_hub(
    store: &mut KnowledgeStore,
    hub_id: &str,
    removed_note_ids: &mut BTreeSet<String>,
) -> bool {
    match store.delete_note(hub_id) {
        Ok(()) => removed_note_ids.insert(hub_id.to_string()),
        Err(error) => {
            log::error!("Failed to delete topic hub '{hub_id}': {error:#}");
            false
        }
    }
}

pub fn normalize_topic_key(value: &str) -> String {
    let mut normalized = String::with_capacity(value.len());
    let mut previous_dash = false;

    for character in value.trim().chars() {
        let mapped = if character.is_ascii_alphanumeric() {
            previous_dash = false;
            character.to_ascii_lowercase()
        } else {
            if previous_dash {
                continue;
            }
            previous_dash = true;
            '-'
        };
        normalized.push(mapped);
    }

    normalized.trim_matches('-').to_string()
}

pub fn suggest_topic_hub_title(value: &str) -> Option<String> {
    canonical_topic_key(value).map(|topic_key| hub_title_from_key(&topic_key))
}

fn display_topic_name(topic_key: &str) -> String {
    topic_key
        .split('-')
        .filter(|segment| !segment.is_empty())
        .map(|segment| {
            let mut chars = segment.chars();
            match chars.next() {
                Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn standardize_existing_hub(note: &Note) -> Note {
    let mut desired = note.clone();
    let raw_topic_key = raw_topic_key_for_hub(note);
    let topic_key = canonical_topic_key(&raw_topic_key).unwrap_or(raw_topic_key.clone());

    let mut tags = note.tags.clone();
    ensure_tag(&mut tags, "hub");
    ensure_tag(&mut tags, "grafyn");
    if !topic_key.is_empty() {
        ensure_tag(&mut tags, &topic_key);
    }
    desired.tags = tags;
    if is_auto_topic_hub(note) && !topic_key.is_empty() {
        desired.title = hub_title_from_key(&topic_key);
        // Added to, never replaced: reading the file adds aliases of its own, and dropping
        // those would rewrite the hub on every sync.
        for name in [&topic_key, &raw_topic_key].map(|key| display_topic_name(key)) {
            if !desired
                .aliases
                .iter()
                .any(|alias| alias.eq_ignore_ascii_case(&name))
            {
                desired.aliases.push(name);
            }
        }
    }
    desired.set_topic_hub_metadata(
        true,
        if topic_key.is_empty() {
            None
        } else {
            Some(topic_key.clone())
        },
        Vec::new(),
        sorted_unique(vec![
            topic_key,
            raw_topic_key,
            normalize_topic_key(&strip_hub_prefix(&note.title)),
        ]),
    );
    desired
}

fn remove_duplicate_auto_hubs(
    store: &mut KnowledgeStore,
    notes_by_id: &mut BTreeMap<String, Note>,
    removed_note_ids: &mut BTreeSet<String>,
) {
    let mut by_topic_key: HashMap<String, Vec<String>> = HashMap::new();
    for note in notes_by_id.values().filter(|note| note.is_topic_hub()) {
        if let Some(topic_key) = note.topic_key() {
            by_topic_key
                .entry(topic_key)
                .or_default()
                .push(note.id.clone());
        }
    }

    for (topic_key, mut hub_ids) in by_topic_key {
        if hub_ids.len() < 2 {
            continue;
        }

        hub_ids.sort_by(|left, right| {
            let left_note = notes_by_id.get(left);
            let right_note = notes_by_id.get(right);
            hub_keep_score(left_note, &topic_key)
                .cmp(&hub_keep_score(right_note, &topic_key))
                .then_with(|| left.cmp(right))
        });

        for duplicate_id in hub_ids.into_iter().skip(1) {
            let Some(duplicate) = notes_by_id.get(&duplicate_id).cloned() else {
                continue;
            };
            if !is_auto_topic_hub(&duplicate) {
                continue;
            }

            if delete_hub(store, &duplicate.id, removed_note_ids) {
                notes_by_id.remove(&duplicate.id);
            }
        }
    }
}

fn hub_keep_score(note: Option<&Note>, topic_key: &str) -> (u8, u8) {
    let Some(note) = note else {
        return (3, 3);
    };
    let expected_title = hub_title_from_key(topic_key);
    (
        if is_auto_topic_hub(note) { 1 } else { 0 },
        if note.title == expected_title { 0 } else { 1 },
    )
}

fn infer_graph_cluster_topic_seeds(
    notes_by_id: &BTreeMap<String, Note>,
) -> HashMap<String, String> {
    let regular_notes = notes_by_id
        .values()
        .filter(|note| !note.is_topic_hub())
        .collect::<Vec<_>>();
    if regular_notes.len() < 3 {
        return HashMap::new();
    }

    let adjacency = build_graph_cluster_adjacency(&regular_notes);
    if adjacency.is_empty() {
        return HashMap::new();
    }

    let communities = label_propagation_communities(&regular_notes, &adjacency);
    let mut seeds = HashMap::new();
    for member_ids in communities.values() {
        if member_ids.len() < 3 {
            continue;
        }
        let Some(topic_key) = choose_cluster_topic_key(member_ids, notes_by_id) else {
            continue;
        };
        for member_id in member_ids {
            seeds.insert(member_id.clone(), topic_key.clone());
        }
    }

    seeds
}

fn build_graph_cluster_adjacency(
    regular_notes: &[&Note],
) -> HashMap<String, HashMap<String, usize>> {
    let regular_ids = regular_notes
        .iter()
        .map(|note| note.id.clone())
        .collect::<HashSet<_>>();
    // Regular notes only: a hub's alias must not capture a link and change the clusters.
    let ref_to_id = build_note_reference_index(regular_notes.iter().copied());
    let mut adjacency = HashMap::<String, HashMap<String, usize>>::new();

    for note in regular_notes {
        for parsed_link in &note.parsed_links {
            let Some(target_id) = resolve_link_target(&ref_to_id, parsed_link) else {
                continue;
            };
            if !regular_ids.contains(target_id) || target_id == &note.id {
                continue;
            }
            add_cluster_edge(&mut adjacency, &note.id, target_id, 5);
        }
    }

    let mut notes_by_seed = HashMap::<String, Vec<String>>::new();
    for note in regular_notes {
        for seed in graph_cluster_note_seeds(note) {
            notes_by_seed.entry(seed).or_default().push(note.id.clone());
        }
    }

    for member_ids in notes_by_seed.values_mut() {
        member_ids.sort();
        member_ids.dedup();
        if member_ids.len() < 2 || member_ids.len() > 80 {
            continue;
        }
        for left_index in 0..member_ids.len() {
            for right_index in (left_index + 1)..member_ids.len() {
                add_cluster_edge(
                    &mut adjacency,
                    &member_ids[left_index],
                    &member_ids[right_index],
                    2,
                );
            }
        }
    }

    adjacency
}

fn label_propagation_communities(
    regular_notes: &[&Note],
    adjacency: &HashMap<String, HashMap<String, usize>>,
) -> HashMap<String, Vec<String>> {
    let mut labels = regular_notes
        .iter()
        .map(|note| (note.id.clone(), note.id.clone()))
        .collect::<HashMap<_, _>>();
    let mut ordered_ids = regular_notes
        .iter()
        .map(|note| note.id.clone())
        .collect::<Vec<_>>();
    ordered_ids.sort();

    for _ in 0..8 {
        let mut changed = false;
        for note_id in &ordered_ids {
            let Some(neighbors) = adjacency.get(note_id) else {
                continue;
            };

            let mut scores = HashMap::<String, usize>::new();
            for (neighbor_id, weight) in neighbors {
                let Some(label) = labels.get(neighbor_id) else {
                    continue;
                };
                *scores.entry(label.clone()).or_default() += *weight;
            }

            let Some((best_label, _)) = scores
                .into_iter()
                .max_by(|left, right| left.1.cmp(&right.1).then_with(|| right.0.cmp(&left.0)))
            else {
                continue;
            };

            if labels.get(note_id) != Some(&best_label) {
                labels.insert(note_id.clone(), best_label);
                changed = true;
            }
        }

        if !changed {
            break;
        }
    }

    let mut communities = HashMap::<String, Vec<String>>::new();
    for (note_id, label) in labels {
        communities.entry(label).or_default().push(note_id);
    }
    for member_ids in communities.values_mut() {
        member_ids.sort();
    }
    communities
}

fn choose_cluster_topic_key(
    member_ids: &[String],
    notes_by_id: &BTreeMap<String, Note>,
) -> Option<String> {
    let mut counts = HashMap::<String, usize>::new();
    for member_id in member_ids {
        let Some(note) = notes_by_id.get(member_id) else {
            continue;
        };
        for seed in graph_cluster_note_seeds(note) {
            *counts.entry(seed).or_default() += 1;
        }
    }

    counts
        .into_iter()
        .filter(|(_, count)| *count >= 2)
        .max_by(|left, right| {
            left.1
                .cmp(&right.1)
                .then_with(|| right.0.len().cmp(&left.0.len()))
                .then_with(|| right.0.cmp(&left.0))
        })
        .map(|(seed, _)| seed)
}

fn graph_cluster_note_seeds(note: &Note) -> Vec<String> {
    let mut seeds = note
        .tags
        .iter()
        .filter(|tag| !is_structural_tag(tag))
        .filter_map(|tag| canonical_topic_key(tag))
        .collect::<Vec<_>>();

    seeds.extend(
        ordered_topic_tokens(&note.title)
            .into_iter()
            .filter(|token| is_graph_cluster_token(token))
            .filter_map(|token| canonical_topic_key(&token)),
    );

    sorted_unique(seeds)
}

fn add_cluster_edge(
    adjacency: &mut HashMap<String, HashMap<String, usize>>,
    left: &str,
    right: &str,
    weight: usize,
) {
    if left == right {
        return;
    }
    *adjacency
        .entry(left.to_string())
        .or_default()
        .entry(right.to_string())
        .or_default() += weight;
    *adjacency
        .entry(right.to_string())
        .or_default()
        .entry(left.to_string())
        .or_default() += weight;
}

fn build_hub_registry<'a>(notes: impl Iterator<Item = &'a Note>) -> HubRegistry {
    let mut registry = HubRegistry::default();
    for note in notes.filter(|note| note.is_topic_hub()) {
        registry.insert(note);
    }
    registry
}

fn build_memberships<'a>(notes: impl Iterator<Item = &'a Note>) -> HashMap<String, Vec<String>> {
    let mut memberships: HashMap<String, Vec<String>> = HashMap::new();
    for note in notes.filter(|note| !note.is_topic_hub()) {
        for hub_id in note.topic_hub_ids() {
            memberships.entry(hub_id).or_default().push(note.id.clone());
        }
    }
    memberships
}

fn build_related_hubs(
    notes_by_id: &BTreeMap<String, Note>,
    memberships: &HashMap<String, Vec<String>>,
    ref_to_id: &HashMap<String, String>,
) -> HashMap<String, Vec<String>> {
    let mut pair_scores: HashMap<(String, String), usize> = HashMap::new();

    for note in notes_by_id.values().filter(|note| !note.is_topic_hub()) {
        let source_hubs = note.topic_hub_ids();
        if source_hubs.len() > 1 {
            for index in 0..source_hubs.len() {
                for next in (index + 1)..source_hubs.len() {
                    bump_pair(&mut pair_scores, &source_hubs[index], &source_hubs[next], 1);
                }
            }
        }

        for parsed_link in &note.parsed_links {
            let Some(target_id) = resolve_link_target(ref_to_id, parsed_link) else {
                continue;
            };
            let Some(target_note) = notes_by_id.get(target_id) else {
                continue;
            };

            let target_hubs = if target_note.is_topic_hub() {
                vec![target_note.id.clone()]
            } else {
                target_note.topic_hub_ids()
            };

            for source_hub in &source_hubs {
                for target_hub in &target_hubs {
                    if source_hub != target_hub {
                        bump_pair(&mut pair_scores, source_hub, target_hub, 2);
                    }
                }
            }
        }
    }

    let mut related: HashMap<String, Vec<String>> = HashMap::new();
    for ((left, right), score) in pair_scores {
        if score == 0 {
            continue;
        }
        related.entry(left.clone()).or_default().push(right.clone());
        related.entry(right).or_default().push(left);
    }

    for values in related.values_mut() {
        values.sort();
        values.dedup();
    }

    for hub_id in memberships.keys() {
        related.entry(hub_id.clone()).or_default();
    }

    related
}

fn rewrite_hub_note(
    note: &Note,
    member_ids: &[String],
    related_hub_ids: &[String],
    notes_by_id: &BTreeMap<String, Note>,
    ref_to_id: &HashMap<String, String>,
) -> Note {
    let mut desired = standardize_existing_hub(note);
    let topic_key = desired
        .topic_key()
        .unwrap_or_else(|| normalize_topic_key(&strip_hub_prefix(&desired.title)));
    let display_name = if desired.title.trim().is_empty() {
        hub_title_from_key(&topic_key)
    } else {
        desired.title.clone()
    };
    let summary = build_topic_summary(&display_name, &topic_key, member_ids, notes_by_id);
    let subtopic_lines = build_subtopic_lines(&topic_key, member_ids, notes_by_id);
    let member_lines = build_member_lines(member_ids, notes_by_id);
    let debate_lines = build_debate_lines(member_ids, notes_by_id, ref_to_id);
    let related_lines = build_related_lines(related_hub_ids, notes_by_id);

    let mut content = Vec::new();
    content.push(format!("# {}", display_name));
    content.push(String::new());
    content.push("## Summary".to_string());
    content.push(summary);
    content.push(String::new());
    content.push("## Subtopics".to_string());
    content.extend(subtopic_lines);
    content.push(String::new());
    content.push("## Notes In This Topic".to_string());
    content.extend(member_lines);
    content.push(String::new());
    content.push("## Debates And Questions".to_string());
    content.extend(debate_lines);
    content.push(String::new());
    content.push("## Go Deeper".to_string());
    content.extend(related_lines);

    desired.content = content.join("\n");
    desired
}

fn build_topic_summary(
    display_name: &str,
    topic_key: &str,
    member_ids: &[String],
    notes_by_id: &BTreeMap<String, Note>,
) -> String {
    let member_count = member_ids.len();
    let recurring_tags = member_ids
        .iter()
        .filter_map(|member_id| notes_by_id.get(member_id))
        .flat_map(|note| note.tags.iter())
        .filter(|tag| !is_structural_tag(tag) && normalize_topic_key(tag) != topic_key)
        .fold(HashMap::<String, usize>::new(), |mut acc, tag| {
            *acc.entry(tag.clone()).or_default() += 1;
            acc
        });

    let top_tags = recurring_tags.into_iter().collect::<Vec<_>>();
    let mut top_tags = top_tags;
    top_tags.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
    let tag_summary = top_tags
        .into_iter()
        .take(3)
        .map(|(tag, _)| tag)
        .collect::<Vec<_>>();

    if tag_summary.is_empty() {
        format!(
            "{} currently summarizes {} linked note{} around this topic.",
            display_name,
            member_count,
            if member_count == 1 { "" } else { "s" }
        )
    } else {
        format!(
            "{} currently summarizes {} linked note{} around this topic. Recurring themes: {}.",
            display_name,
            member_count,
            if member_count == 1 { "" } else { "s" },
            tag_summary.join(", ")
        )
    }
}

fn build_member_lines(member_ids: &[String], notes_by_id: &BTreeMap<String, Note>) -> Vec<String> {
    let mut lines = member_ids
        .iter()
        .filter_map(|member_id| notes_by_id.get(member_id))
        .map(|note| {
            let context = note_context_line(note);
            if context.is_empty() {
                format!("- [[{}]]", note.title)
            } else {
                format!("- [[{}]] — {}", note.title, context)
            }
        })
        .collect::<Vec<_>>();
    lines.sort();
    lines
}

fn build_subtopic_lines(
    topic_key: &str,
    member_ids: &[String],
    notes_by_id: &BTreeMap<String, Note>,
) -> Vec<String> {
    let mut counts = HashMap::<String, usize>::new();
    for member_id in member_ids {
        let Some(note) = notes_by_id.get(member_id) else {
            continue;
        };
        for tag in &note.tags {
            if is_structural_tag(tag) {
                continue;
            }
            let normalized = normalize_topic_key(tag);
            if normalized.is_empty() || normalized == topic_key {
                continue;
            }
            *counts.entry(normalized).or_default() += 1;
        }
    }

    if counts.is_empty() {
        return vec!["- No stable subtopics detected yet.".to_string()];
    }

    let mut ordered = counts.into_iter().collect::<Vec<_>>();
    ordered.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
    ordered
        .into_iter()
        .take(8)
        .map(|(tag, count)| format!("- {} ({})", display_topic_name(&tag), count))
        .collect()
}

fn build_debate_lines(
    member_ids: &[String],
    notes_by_id: &BTreeMap<String, Note>,
    ref_to_id: &HashMap<String, String>,
) -> Vec<String> {
    let members = member_ids.iter().cloned().collect::<HashSet<_>>();
    let mut lines = Vec::new();

    for member_id in member_ids {
        let Some(note) = notes_by_id.get(member_id) else {
            continue;
        };
        for parsed_link in &note.parsed_links {
            let Some(target_id) = resolve_link_target(ref_to_id, parsed_link) else {
                continue;
            };
            if !members.contains(target_id) {
                continue;
            }
            let Some(target) = notes_by_id.get(target_id) else {
                continue;
            };

            let line = match parsed_link.relation.to_string().as_str() {
                "contradicts" => Some(format!(
                    "- [[{}]] contradicts [[{}]]",
                    note.title, target.title
                )),
                "questions" => Some(format!(
                    "- [[{}]] raises a question for [[{}]]",
                    note.title, target.title
                )),
                "answers" => Some(format!(
                    "- [[{}]] answers a question from [[{}]]",
                    note.title, target.title
                )),
                "supports" => Some(format!(
                    "- [[{}]] supports [[{}]]",
                    note.title, target.title
                )),
                _ => None,
            };

            if let Some(line) = line {
                lines.push(line);
            }
        }
    }

    if lines.is_empty() {
        vec!["- No explicit debates or open questions are linked yet.".to_string()]
    } else {
        lines.sort();
        lines.dedup();
        lines
    }
}

fn build_related_lines(
    related_hub_ids: &[String],
    notes_by_id: &BTreeMap<String, Note>,
) -> Vec<String> {
    if related_hub_ids.is_empty() {
        return vec!["- No adjacent topics found yet.".to_string()];
    }

    let mut lines = related_hub_ids
        .iter()
        .filter_map(|hub_id| notes_by_id.get(hub_id))
        .map(|hub| format!("- [[{}]]", hub.title))
        .collect::<Vec<_>>();
    lines.sort();
    lines.dedup();
    lines
}

fn create_topic_hub_note(store: &mut KnowledgeStore, topic_key: &str) -> Result<Note> {
    let title = hub_title_from_key(topic_key);
    let mut properties = HashMap::new();
    properties.insert(PROP_IS_TOPIC_HUB.to_string(), Value::Bool(true));
    properties.insert(
        PROP_TOPIC_KEY.to_string(),
        Value::String(topic_key.to_string()),
    );
    properties.insert(
        PROP_TOPIC_ALIASES.to_string(),
        Value::Array(vec![Value::String(topic_key.to_string())]),
    );

    store.create_note(NoteCreate {
        title,
        content: String::new(),
        relative_path: Some(format!("_grafyn/hubs/{}/index.md", topic_key)),
        aliases: vec![display_topic_name(topic_key)],
        status: NoteStatus::Draft,
        tags: vec![
            "hub".to_string(),
            "grafyn".to_string(),
            topic_key.to_string(),
        ],
        schema_version: crate::models::note::CURRENT_NOTE_SCHEMA_VERSION,
        migration_source: Some("topic_hub".to_string()),
        properties,
    })
}

fn persist_or_log(store: &mut KnowledgeStore, current: &Note, desired: &Note) -> Option<Note> {
    persist_if_changed(store, current, desired).unwrap_or_else(|error| {
        log::error!("Failed to update topic hub '{}': {error:#}", current.id);
        None
    })
}

fn persist_if_changed(
    store: &mut KnowledgeStore,
    current: &Note,
    desired: &Note,
) -> Result<Option<Note>> {
    if notes_equal(current, desired) {
        return Ok(None);
    }
    // Only the user edits frontmatter that is not valid YAML.
    if current.has_broken_frontmatter {
        log::warn!(
            "Skipping topic hub sync for note '{}': original frontmatter is unparsable and preserved verbatim",
            current.id
        );
        return Ok(None);
    }

    let updated = store.update_note(
        &current.id,
        NoteUpdate {
            title: (current.title != desired.title).then_some(desired.title.clone()),
            content: (current.content != desired.content).then_some(desired.content.clone()),
            relative_path: (current.relative_path != desired.relative_path)
                .then_some(desired.relative_path.clone()),
            aliases: (current.aliases != desired.aliases).then_some(desired.aliases.clone()),
            status: (current.status != desired.status).then_some(desired.status.clone()),
            tags: (current.tags != desired.tags).then_some(desired.tags.clone()),
            schema_version: (current.schema_version != desired.schema_version)
                .then_some(desired.schema_version),
            migration_source: if current.migration_source != desired.migration_source {
                desired.migration_source.clone()
            } else {
                None
            },
            properties: (current.properties != desired.properties)
                .then_some(desired.properties.clone()),
        },
    )?;

    Ok(Some(updated))
}

fn notes_equal(left: &Note, right: &Note) -> bool {
    left.title == right.title
        && left.relative_path == right.relative_path
        && left.aliases == right.aliases
        && left.content == right.content
        && left.status == right.status
        && left.tags == right.tags
        && left.schema_version == right.schema_version
        && left.migration_source == right.migration_source
        && left.properties == right.properties
}

fn candidate_topic_seeds(note: &Note, graph_cluster_seed: Option<&String>) -> Vec<String> {
    if let Some(seed) = graph_cluster_seed.and_then(|seed| canonical_topic_key(seed)) {
        return vec![seed];
    }

    sorted_unique(
        note.tags
            .iter()
            .filter(|tag| !is_structural_tag(tag))
            .filter_map(|tag| canonical_topic_key(tag))
            .collect(),
    )
}

fn note_context_line(note: &Note) -> String {
    canvas_block::without_markers(&note.content)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#') && !line.starts_with("- "))
        // A copied link or tag would become an edge or a tag of the hub itself.
        .map(|line| truncate_text(&line.replace(['[', ']', '#'], ""), 120))
        .next()
        .unwrap_or_default()
}

fn truncate_text(value: &str, max_chars: usize) -> String {
    let trimmed = value.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }

    let truncated = trimmed.chars().take(max_chars).collect::<String>();
    format!("{}...", truncated.trim_end())
}

fn fuzzy_topic_score(left: &str, right: &str) -> f64 {
    let left_tokens = topic_tokens(left);
    let right_tokens = topic_tokens(right);
    if left_tokens.is_empty() || right_tokens.is_empty() {
        return 0.0;
    }
    if left_tokens == right_tokens {
        return 1.0;
    }
    if left_tokens.is_subset(&right_tokens) || right_tokens.is_subset(&left_tokens) {
        return 0.82;
    }

    let overlap = left_tokens.intersection(&right_tokens).count() as f64;
    let union = left_tokens.union(&right_tokens).count().max(1) as f64;
    overlap / union
}

fn build_note_reference_index<'a>(
    notes: impl Iterator<Item = &'a Note> + Clone,
) -> HashMap<String, String> {
    // Paths, then titles, then aliases: the same precedence as `GraphIndex`.
    let mut refs = HashMap::new();
    for note in notes.clone() {
        refs.entry(note.relative_path.to_lowercase())
            .or_insert_with(|| note.id.clone());
    }
    for note in notes.clone() {
        refs.entry(note.title.to_lowercase())
            .or_insert_with(|| note.id.clone());
    }
    for note in notes {
        for alias in &note.aliases {
            refs.entry(alias.to_lowercase())
                .or_insert_with(|| note.id.clone());
        }
    }
    refs
}

fn resolve_link_target<'a>(
    ref_to_id: &'a HashMap<String, String>,
    parsed_link: &crate::models::note::ParsedLink,
) -> Option<&'a String> {
    parsed_link
        .lookup_keys()
        .iter()
        .find_map(|key| ref_to_id.get(key))
}

/// Without one trailing `s`, so `robot` and `robots` are the same topic.
fn topic_tokens(value: &str) -> BTreeSet<String> {
    ordered_topic_tokens(value)
        .into_iter()
        .map(|token| token.strip_suffix('s').unwrap_or(&token).to_string())
        .collect()
}

fn bump_pair(
    scores: &mut HashMap<(String, String), usize>,
    left: &str,
    right: &str,
    amount: usize,
) {
    let key = if left <= right {
        (left.to_string(), right.to_string())
    } else {
        (right.to_string(), left.to_string())
    };
    *scores.entry(key).or_default() += amount;
}

fn ensure_tag(tags: &mut Vec<String>, tag: &str) {
    if !tags
        .iter()
        .any(|existing| existing.eq_ignore_ascii_case(tag))
    {
        tags.push(tag.to_string());
    }
}

fn sorted_unique(values: Vec<String>) -> Vec<String> {
    let mut cleaned = values
        .into_iter()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>();
    cleaned.sort();
    cleaned.dedup();
    cleaned
}

fn strip_hub_prefix(title: &str) -> String {
    title
        .trim()
        .strip_prefix("Hub: ")
        .unwrap_or(title.trim())
        .to_string()
}

fn hub_title_from_key(topic_key: &str) -> String {
    let display = topic_key
        .split('-')
        .filter(|part| !part.is_empty())
        .map(title_case_word)
        .collect::<Vec<_>>()
        .join(" ");
    format!("Hub: {}", display)
}

fn title_case_word(word: &str) -> String {
    if matches!(
        word,
        "ai" | "dai" | "llm" | "mcp" | "rag" | "ui" | "ux" | "vr"
    ) {
        return word.to_ascii_uppercase();
    }

    let mut chars = word.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };

    format!(
        "{}{}",
        first.to_ascii_uppercase(),
        chars.as_str().to_ascii_lowercase()
    )
}

fn raw_topic_key_for_hub(note: &Note) -> String {
    note.topic_key()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| {
            let from_title = normalize_topic_key(&strip_hub_prefix(&note.title));
            if from_title.is_empty() {
                note.tags
                    .iter()
                    .find(|tag| !is_structural_tag(tag))
                    .map(|tag| normalize_topic_key(tag))
                    .unwrap_or_default()
            } else {
                from_title
            }
        })
}

fn canonical_topic_key(value: &str) -> Option<String> {
    let normalized = normalize_topic_key(&strip_hub_prefix(value));
    if normalized.is_empty() {
        return None;
    }

    let tokens = ordered_topic_tokens(&normalized);
    if tokens.is_empty() || tokens.iter().all(|token| is_generic_topic_token(token)) {
        return None;
    }
    if is_model_only_topic(&tokens) || is_transcript_artifact_topic(&tokens) {
        return None;
    }
    if tokens.len() == 1 && tokens[0].len() <= 3 && !is_allowed_short_topic(&tokens[0]) {
        return None;
    }

    if tokens.iter().any(|token| token == "dai") {
        return Some("dai".to_string());
    }
    if tokens
        .iter()
        .any(|token| matches!(token.as_str(), "course" | "courses" | "credit" | "transfer"))
    {
        return Some("courses".to_string());
    }
    if tokens
        .iter()
        .any(|token| matches!(token.as_str(), "design" | "immersive" | "vr"))
    {
        return Some("design".to_string());
    }
    if tokens
        .iter()
        .any(|token| matches!(token.as_str(), "project" | "task" | "tasks"))
    {
        return Some("tasks".to_string());
    }
    if tokens.iter().any(|token| token == "device") {
        return Some("devices".to_string());
    }
    if tokens
        .iter()
        .any(|token| matches!(token.as_str(), "token" | "tokens"))
    {
        return Some("tokens".to_string());
    }
    if tokens
        .iter()
        .any(|token| matches!(token.as_str(), "llm" | "model" | "models" | "openrouter"))
    {
        return Some("ai-models".to_string());
    }
    if tokens.iter().any(|token| {
        matches!(
            token.as_str(),
            "decision" | "decisions" | "choice" | "choices"
        )
    }) {
        return Some("decision-making".to_string());
    }

    Some(normalized)
}

fn ordered_topic_tokens(value: &str) -> Vec<String> {
    value
        .split(|character: char| !character.is_ascii_alphanumeric())
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(|token| token.to_ascii_lowercase())
        .collect()
}

fn is_allowed_short_topic(token: &str) -> bool {
    matches!(token, "ai" | "dai" | "mcp" | "rag" | "ui" | "ux" | "vr")
}

fn is_graph_cluster_token(token: &str) -> bool {
    token.len() >= 4 && !is_generic_topic_token(token) && !is_model_or_provider_token(token)
}

fn is_model_only_topic(tokens: &[String]) -> bool {
    if tokens.len() <= 2
        && tokens.iter().any(|token| is_model_or_provider_token(token))
        && tokens.iter().all(|token| {
            is_model_or_provider_token(token)
                || matches!(token.as_str(), "api" | "assistant" | "code")
        })
    {
        return true;
    }

    tokens
        .iter()
        .all(|token| is_model_or_provider_token(token) || is_generic_topic_token(token))
}

fn is_model_or_provider_token(token: &str) -> bool {
    matches!(
        token,
        "anthropic"
            | "claude"
            | "codex"
            | "copilot"
            | "cursor"
            | "gemini"
            | "gpt"
            | "grok"
            | "llama"
            | "mistral"
            | "openai"
            | "qwen"
            | "sonnet"
    )
}

fn is_transcript_artifact_topic(tokens: &[String]) -> bool {
    tokens
        .iter()
        .any(|token| token.chars().all(|c| c.is_ascii_digit()))
        && tokens
            .iter()
            .any(|token| matches!(token.as_str(), "message" | "assistant" | "user"))
}

fn is_generic_topic_token(token: &str) -> bool {
    matches!(
        token,
        "a" | "an"
            | "and"
            | "answer"
            | "answers"
            | "approach"
            | "assistant"
            | "best"
            | "chat"
            | "comparison"
            | "correct"
            | "create"
            | "define"
            | "detailed"
            | "different"
            | "draft"
            | "example"
            | "good"
            | "hub"
            | "insight"
            | "message"
            | "note"
            | "notes"
            | "previous"
            | "question"
            | "response"
            | "results"
            | "since"
            | "summary"
            | "sure"
            | "task"
            | "the"
            | "topic"
            | "user"
            | "whole"
    )
}

/// A hub this app created, which it may rewrite and delete.
fn is_auto_topic_hub(note: &Note) -> bool {
    note.migration_source.as_deref() == Some("topic_hub")
        && note.relative_path.starts_with("_grafyn/hubs/")
}

fn should_remove_noisy_auto_hub(note: &Note) -> bool {
    is_auto_topic_hub(note) && canonical_topic_key(&raw_topic_key_for_hub(note)).is_none()
}

fn is_structural_tag(tag: &str) -> bool {
    matches!(
        tag.trim().to_ascii_lowercase().as_str(),
        "hub"
            | "grafyn"
            | "draft"
            | "evidence"
            | "canonical"
            | "import"
            | "chatgpt"
            | "claude"
            | "anthropic"
            | "openai"
            | "gemini"
            | "grok"
            | "qwen"
            | "chat"
            | "assistant"
            | "user"
            | "message"
            | "model"
            | "models"
            | "canvas-export"
            | "ai-generated"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use tempfile::tempdir;

    fn write_note(
        store: &mut KnowledgeStore,
        title: &str,
        content: &str,
        tags: &[&str],
    ) -> Result<Note> {
        store.create_note(NoteCreate {
            title: title.to_string(),
            content: content.to_string(),
            relative_path: None,
            aliases: Vec::new(),
            status: NoteStatus::Draft,
            tags: tags.iter().map(|tag| tag.to_string()).collect(),
            schema_version: crate::models::note::CURRENT_NOTE_SCHEMA_VERSION,
            migration_source: None,
            properties: HashMap::new(),
        })
    }

    #[test]
    fn a_saved_canvas_is_described_by_its_text_not_its_marker() {
        let note = Note {
            content: canvas_block::wrap("# Trip\n\nWhich harbor?"),
            ..Note::default()
        };
        assert_eq!(note_context_line(&note), "Which harbor?");
    }

    #[test]
    fn user_note_tagged_hub_survives_sync_byte_for_byte() -> Result<()> {
        let dir = tempdir()?;
        let mut store = KnowledgeStore::new(dir.path().to_path_buf(), dir.path().to_path_buf());
        let user_hub = write_note(
            &mut store,
            "My Reading List",
            "Hand-written notes I care about.\n\n- item one\n- item two",
            &["hub", "rust"],
        )?;
        write_note(&mut store, "Ownership", "Rust ownership rules.", &["rust"])?;
        let path = dir.path().join(&user_hub.relative_path);
        let before = std::fs::read(&path)?;

        sync_topic_hubs(&mut store);

        assert_eq!(std::fs::read(&path)?, before);
        Ok(())
    }

    #[test]
    fn a_hub_page_the_user_moved_elsewhere_is_left_alone() -> Result<()> {
        let dir = tempdir()?;
        let mut store = KnowledgeStore::new(dir.path().to_path_buf(), dir.path().to_path_buf());
        write_note(&mut store, "Beds", "Raised beds.", &["gardening"])?;
        sync_topic_hubs(&mut store);
        let moved = dir.path().join("Gardening.md");
        std::fs::rename(dir.path().join("_grafyn/hubs/gardening/index.md"), &moved)?;
        std::fs::write(&moved, std::fs::read_to_string(&moved)? + "\nMy own words.")?;
        let before = std::fs::read_to_string(&moved)?;
        store.refresh_cache();
        write_note(&mut store, "Soil", "Compost.", &["gardening"])?;

        sync_topic_hubs(&mut store);

        assert_eq!(std::fs::read_to_string(&moved)?, before);
        Ok(())
    }

    #[test]
    fn malformed_frontmatter_note_keeps_raw_frontmatter_after_sync() -> Result<()> {
        let dir = tempdir()?;
        let raw = "---\ntitle: Original Title\ntags:\n\t- alpha\nstatus: canonical\n---\n\nOriginal body about #rust ownership.";
        let path = dir.path().join("broken.md");
        std::fs::write(&path, raw)?;
        let mut store = KnowledgeStore::new(dir.path().to_path_buf(), dir.path().to_path_buf());
        assert!(store.get_note("broken")?.has_broken_frontmatter);

        sync_topic_hubs(&mut store);

        let after = std::fs::read_to_string(&path)?;
        assert!(
            after.starts_with(
                "---\ntitle: Original Title\ntags:\n\t- alpha\nstatus: canonical\n---"
            ),
            "raw frontmatter must be preserved, got:\n{after}"
        );
        Ok(())
    }

    #[test]
    fn normalizes_topic_keys() {
        assert_eq!(normalize_topic_key("Rust / WASM"), "rust-wasm");
        assert_eq!(normalize_topic_key("  AI Research "), "ai-research");
    }

    #[test]
    fn canonicalizes_noisy_minor_topics_into_major_hubs() {
        assert_eq!(
            suggest_topic_hub_title("dai-asd").as_deref(),
            Some("Hub: DAI")
        );
        assert_eq!(
            suggest_topic_hub_title("dai-courses").as_deref(),
            Some("Hub: DAI")
        );
        assert_eq!(
            suggest_topic_hub_title("design-immersive").as_deref(),
            Some("Hub: Design")
        );
        assert_eq!(
            suggest_topic_hub_title("design-vr").as_deref(),
            Some("Hub: Design")
        );
        assert_eq!(suggest_topic_hub_title("claude"), None);
        assert_eq!(suggest_topic_hub_title("message-12-user"), None);
        assert_eq!(suggest_topic_hub_title("create-detailed"), None);
        assert_eq!(suggest_topic_hub_title("ddd"), None);
    }

    #[test]
    fn reuses_existing_hub_on_exact_match() -> Result<()> {
        let dir = tempdir()?;
        let mut store = KnowledgeStore::new(dir.path().to_path_buf(), dir.path().to_path_buf());
        let mut hub_props = HashMap::new();
        hub_props.insert(PROP_IS_TOPIC_HUB.to_string(), Value::Bool(true));
        hub_props.insert(
            PROP_TOPIC_KEY.to_string(),
            Value::String("rust".to_string()),
        );
        store.create_note(NoteCreate {
            title: "Hub: Rust".to_string(),
            content: String::new(),
            relative_path: None,
            aliases: Vec::new(),
            status: NoteStatus::Draft,
            tags: vec!["hub".to_string(), "grafyn".to_string()],
            schema_version: crate::models::note::CURRENT_NOTE_SCHEMA_VERSION,
            migration_source: None,
            properties: hub_props,
        })?;
        let note = write_note(&mut store, "Ownership", "Rust ownership rules.", &["rust"])?;

        let result = sync_topic_hubs(&mut store);
        let updated = store.get_note(&note.id)?;
        let hubs = updated.topic_hub_ids();

        assert_eq!(hubs.len(), 1);
        assert_eq!(
            result
                .all_notes
                .iter()
                .filter(|note| note.is_topic_hub())
                .count(),
            1
        );
        Ok(())
    }

    #[test]
    fn creates_new_hub_for_missing_topic() -> Result<()> {
        let dir = tempdir()?;
        let mut store = KnowledgeStore::new(dir.path().to_path_buf(), dir.path().to_path_buf());
        let note = write_note(
            &mut store,
            "Memory Safety",
            "Rust focuses on memory safety.",
            &["rust"],
        )?;

        let result = sync_topic_hubs(&mut store);
        let updated = store.get_note(&note.id)?;

        assert_eq!(updated.topic_hub_ids().len(), 1);
        assert!(result
            .all_notes
            .iter()
            .any(|candidate| candidate.is_topic_hub()
                && candidate.topic_key().as_deref() == Some("rust")));
        Ok(())
    }

    #[test]
    fn merges_duplicate_auto_hubs_by_canonical_topic() -> Result<()> {
        let dir = tempdir()?;
        let mut store = KnowledgeStore::new(dir.path().to_path_buf(), dir.path().to_path_buf());
        write_note(
            &mut store,
            "DAI course option",
            "DAI course notes.",
            &["dai-courses"],
        )?;
        write_note(
            &mut store,
            "DAI assessment",
            "DAI assessment notes.",
            &["dai-asd"],
        )?;

        let result = sync_topic_hubs(&mut store);
        let hubs = result
            .all_notes
            .iter()
            .filter(|note| note.is_topic_hub())
            .collect::<Vec<_>>();

        assert_eq!(hubs.len(), 1);
        assert_eq!(hubs[0].topic_key().as_deref(), Some("dai"));
        assert_eq!(hubs[0].title, "Hub: DAI");
        Ok(())
    }

    #[test]
    fn does_not_create_model_name_hubs() -> Result<()> {
        let dir = tempdir()?;
        let mut store = KnowledgeStore::new(dir.path().to_path_buf(), dir.path().to_path_buf());
        let note = write_note(
            &mut store,
            "Claude output",
            "Claude response review.",
            &["claude"],
        )?;

        let result = sync_topic_hubs(&mut store);
        let updated = store.get_note(&note.id)?;

        assert!(updated.topic_hub_ids().is_empty());
        assert!(result.all_notes.iter().all(|note| !note.is_topic_hub()));
        Ok(())
    }

    #[test]
    fn graph_clustering_prefers_major_community_hub_over_narrow_tags() -> Result<()> {
        let dir = tempdir()?;
        let mut store = KnowledgeStore::new(dir.path().to_path_buf(), dir.path().to_path_buf());
        let market = write_note(
            &mut store,
            "Alpha Market",
            "Market signal.\n- [[Alpha Budget]] (supports)",
            &["pricing"],
        )?;
        let budget = write_note(
            &mut store,
            "Alpha Budget",
            "Budget signal.\n- [[Alpha Timeline]] (supports)",
            &["finance"],
        )?;
        let timeline = write_note(
            &mut store,
            "Alpha Timeline",
            "Timeline signal.",
            &["planning"],
        )?;

        let result = sync_topic_hubs(&mut store);
        let hubs = result
            .all_notes
            .iter()
            .filter(|note| note.is_topic_hub())
            .collect::<Vec<_>>();

        assert_eq!(hubs.len(), 1);
        assert_eq!(hubs[0].topic_key().as_deref(), Some("alpha"));
        assert_eq!(hubs[0].title, "Hub: Alpha");

        for note in [market, budget, timeline] {
            let updated = store.get_note(&note.id)?;
            assert_eq!(updated.topic_hub_ids().len(), 1);
            let hub = store.get_note(&updated.topic_hub_ids()[0])?;
            assert_eq!(hub.topic_key().as_deref(), Some("alpha"));
        }
        Ok(())
    }

    #[test]
    fn reassigns_note_when_topics_change() -> Result<()> {
        let dir = tempdir()?;
        let mut store = KnowledgeStore::new(dir.path().to_path_buf(), dir.path().to_path_buf());
        let note = write_note(
            &mut store,
            "Systems Note",
            "Systems programming ideas.",
            &["rust"],
        )?;
        sync_topic_hubs(&mut store);

        store.update_note(
            &note.id,
            NoteUpdate {
                tags: Some(vec!["python".to_string()]),
                ..Default::default()
            },
        )?;

        sync_topic_hubs(&mut store);
        let updated = store.get_note(&note.id)?;
        let hubs = updated.topic_hub_ids();

        assert_eq!(hubs.len(), 1);
        let hub = store.get_note(&hubs[0])?;
        assert_eq!(hub.topic_key().as_deref(), Some("python"));
        Ok(())
    }

    #[test]
    fn hub_content_summarizes_members_and_debates() -> Result<()> {
        let dir = tempdir()?;
        let mut store = KnowledgeStore::new(dir.path().to_path_buf(), dir.path().to_path_buf());
        write_note(
            &mut store,
            "Claim A",
            "Claim A body.\n- [[Claim B]] (contradicts)",
            &["research"],
        )?;
        write_note(&mut store, "Claim B", "Claim B body.", &["research"])?;

        sync_topic_hubs(&mut store);
        let hub = store
            .cached_full_notes()
            .into_iter()
            .find(|note| note.is_topic_hub())
            .expect("hub should exist");

        assert!(hub.content.contains("## Summary"));
        assert!(hub.content.contains("## Subtopics"));
        assert!(hub.content.contains("## Notes In This Topic"));
        assert!(hub.content.contains("## Debates And Questions"));
        assert!(hub.content.contains("contradicts"));
        Ok(())
    }

    #[test]
    fn sync_keeps_a_users_unknown_status_and_dates() -> Result<()> {
        let dir = tempdir()?;
        let path = dir.path().join("task.md");
        std::fs::write(
            &path,
            "---\ntitle: Task\nstatus: in-progress\ntags: [rust]\n---\n\nBody",
        )?;
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_500_000_000);
        std::fs::File::options()
            .write(true)
            .open(&path)?
            .set_modified(old)?;
        let mut store = KnowledgeStore::new(dir.path().to_path_buf(), dir.path().to_path_buf());

        sync_topic_hubs(&mut store);

        let synced = std::fs::read_to_string(&path)?;
        assert!(synced.contains("topic_hub_ids"), "{synced}");
        assert!(synced.contains("status: in-progress"), "{synced}");
        assert!(synced.contains("created_at: 2017-07-14"), "{synced}");
        assert!(synced.contains("updated_at: 2017-07-14"), "{synced}");
        Ok(())
    }

    fn vault_files(vault: &std::path::Path) -> Vec<(PathBuf, std::time::SystemTime, Vec<u8>)> {
        let mut files = walkdir::WalkDir::new(vault)
            .into_iter()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "md"))
            .map(|entry| {
                let path = entry.path().to_path_buf();
                let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
                let bytes = std::fs::read(&path).unwrap();
                (path, modified, bytes)
            })
            .collect::<Vec<_>>();
        files.sort();
        files
    }

    #[test]
    fn second_sync_over_an_unchanged_vault_writes_nothing() -> Result<()> {
        // Repeated because an answer that follows HashMap order only differs on some runs.
        for _ in 0..4 {
            let vault = tempdir()?;
            let data = tempdir()?;
            std::fs::create_dir_all(vault.path().join("_grafyn/hubs/zig"))?;
            std::fs::write(
                vault.path().join("_grafyn/hubs/zig/index.md"),
                "---\ntitle: 'Hub: Zig'\ntags: [hub, grafyn, zig]\nmigration_source: topic_hub\noptimizer_managed: true\ntopic_key: zig\n---\n\nOld hub",
            )?;
            // The Ocean hub made by the first sync has this note's alias as its own.
            std::fs::write(
                vault.path().join("seas.md"),
                "---\ntitle: Seas\naliases: [Ocean]\ntags: [coral]\n---\n\nReefs.",
            )?;
            let open =
                || KnowledgeStore::new(vault.path().to_path_buf(), data.path().to_path_buf());
            let mut store = open();
            for (title, content, tags) in [
                ("Zig Build", "Comptime.", vec!["zig"]),
                ("Borrowing", "Loans.", vec!["rust-lang"]),
                ("Lifetimes", "Scopes.", vec!["rust"]),
                ("Polling", "Executors.", vec!["rust-async"]),
                ("About #Python", "Part of: [[Doc]] #snakes", vec!["python"]),
                ("Tides", "See [[Ocean]] and [[Hub: Zig]].", vec!["ocean"]),
                ("Waves", "See [[Ocean]].", vec!["ocean"]),
            ] {
                write_note(&mut store, title, content, &tags)?;
            }
            assert!(!sync_topic_hubs(&mut store).changed_note_ids.is_empty());
            let before = vault_files(vault.path());

            for store in [&mut store, &mut open()] {
                let second = sync_topic_hubs(store);

                assert_eq!(second.changed_note_ids, Vec::<String>::new());
                assert_eq!(second.removed_note_ids, Vec::<String>::new());
                assert!(before == vault_files(vault.path()), "a file was rewritten");
            }
        }
        Ok(())
    }

    #[test]
    fn hub_page_does_not_copy_links_or_tags_from_members() -> Result<()> {
        let dir = tempdir()?;
        let mut store = KnowledgeStore::new(dir.path().to_path_buf(), dir.path().to_path_buf());
        write_note(&mut store, "Doc", "The whole document.", &[])?;
        write_note(&mut store, "Section", "Part of: [[Doc]] #later", &["rust"])?;

        let result = sync_topic_hubs(&mut store);

        let hub = result
            .all_notes
            .iter()
            .find(|note| note.topic_key().as_deref() == Some("rust") && note.is_topic_hub())
            .expect("rust hub");
        assert!(
            hub.content.contains("Part of: Doc later"),
            "{}",
            hub.content
        );
        assert!(!hub
            .parsed_links
            .iter()
            .any(|link| link.target_title == "Doc"));
        assert!(!hub.tags.contains(&"later".to_string()));
        Ok(())
    }

    #[test]
    fn automatic_hub_is_deleted_when_its_last_member_leaves() -> Result<()> {
        for new_tags in [vec!["python".to_string()], Vec::new()] {
            let dir = tempdir()?;
            let mut store = KnowledgeStore::new(dir.path().to_path_buf(), dir.path().to_path_buf());
            let note = write_note(&mut store, "Ownership", "Moves.", &["rust"])?;
            sync_topic_hubs(&mut store);
            let hub_id = store.get_note(&note.id)?.topic_hub_ids().remove(0);
            let hub_path = dir.path().join(store.get_note(&hub_id)?.relative_path);
            assert!(hub_path.exists());

            store.update_note(
                &note.id,
                NoteUpdate {
                    tags: Some(new_tags.clone()),
                    ..Default::default()
                },
            )?;
            let result = sync_topic_hubs(&mut store);

            assert_eq!(result.removed_note_ids, vec![hub_id.clone()]);
            assert!(!hub_path.exists());
            let note = store.get_note(&note.id)?;
            assert!(!note.topic_hub_ids().contains(&hub_id));
            assert_eq!(note.topic_key(), new_tags.first().cloned());
        }
        Ok(())
    }

    #[test]
    fn note_with_unparsable_frontmatter_creates_no_hub() -> Result<()> {
        let dir = tempdir()?;
        std::fs::write(
            dir.path().join("broken.md"),
            "---\ntitle: [unclosed\n---\n\nAbout #gardening",
        )?;
        let mut store = KnowledgeStore::new(dir.path().to_path_buf(), dir.path().to_path_buf());

        for _ in 0..2 {
            let result = sync_topic_hubs(&mut store);

            assert_eq!(result.changed_note_ids, Vec::<String>::new());
            assert_eq!(result.removed_note_ids, Vec::<String>::new());
            assert_eq!(vault_files(dir.path()).len(), 1);
        }
        Ok(())
    }

    #[test]
    fn topics_join_a_hub_by_whole_words_only() -> Result<()> {
        for (first, second, joined) in [
            ("ai", "training", false),
            ("training", "ai", false),
            ("robots", "robot", true),
            ("robot", "robots", true),
            ("rust", "rust-async", true),
        ] {
            let dir = tempdir()?;
            let mut store = KnowledgeStore::new(dir.path().to_path_buf(), dir.path().to_path_buf());
            let old = write_note(&mut store, "First", "One.", &[first])?;
            sync_topic_hubs(&mut store);
            let new = write_note(&mut store, "Second", "Two.", &[second])?;
            sync_topic_hubs(&mut store);

            let old_hubs = store.get_note(&old.id)?.topic_hub_ids();
            let new_hubs = store.get_note(&new.id)?.topic_hub_ids();
            assert_eq!(old_hubs.len(), 1, "{first}");
            assert_eq!(new_hubs.len(), 1, "{second}");
            assert_eq!(old_hubs == new_hubs, joined, "{first} and {second}");
        }
        Ok(())
    }

    #[test]
    fn debate_lines_follow_links_to_the_same_notes_as_the_graph() -> Result<()> {
        let dir = tempdir()?;
        for (path, title, tag, body) in [
            ("alpha.md", "zeta.md", "rust", "Titled like a path."),
            ("zeta.md", "Zeta", "rust", "At that path."),
            ("plan-1.md", "Plan", "rust", "Lowest id."),
            ("plan-2.md", "Plan", "gardening", "Same title."),
            (
                "claim.md",
                "Claim",
                "rust",
                "- [[zeta.md]] (contradicts)\n- [[Plan]] (contradicts)",
            ),
        ] {
            std::fs::write(
                dir.path().join(path),
                format!("---\ntitle: {title}\ntags: [{tag}]\n---\n\n{body}"),
            )?;
        }
        let mut store = KnowledgeStore::new(dir.path().to_path_buf(), dir.path().to_path_buf());

        let notes = sync_topic_hubs(&mut store).all_notes;

        let mut graph = crate::services::graph_index::GraphIndex::new();
        graph.build_from_notes(&notes);
        let claim = notes.iter().find(|note| note.title == "Claim").unwrap();
        let linked = graph.get_outgoing(&claim.id).into_iter();
        assert_eq!(
            linked.map(|note| note.relative_path).collect::<Vec<_>>(),
            ["zeta.md", "plan-1.md"]
        );
        let hub = notes
            .iter()
            .find(|note| note.is_topic_hub() && note.topic_key().as_deref() == Some("rust"))
            .expect("rust hub");
        let debates = hub
            .content
            .lines()
            .filter(|line| line.contains("]] contradicts [["));
        assert_eq!(
            debates.collect::<Vec<_>>(),
            [
                "- [[Claim]] contradicts [[Plan]]",
                "- [[Claim]] contradicts [[Zeta]]"
            ]
        );
        Ok(())
    }

    #[test]
    fn a_failed_hub_write_keeps_the_notes_and_the_ids_already_changed() -> Result<()> {
        let vault = tempdir()?;
        let data = tempdir()?;
        let mut store = KnowledgeStore::new(vault.path().to_path_buf(), data.path().to_path_buf());
        // A file where the hub folder belongs makes its creation fail.
        std::fs::create_dir_all(vault.path().join("_grafyn/hubs"))?;
        std::fs::write(vault.path().join("_grafyn/hubs/rust"), "")?;
        let noisy_hub = store.create_note(NoteCreate {
            title: "Hub: Ddd".to_string(),
            content: String::new(),
            relative_path: Some("_grafyn/hubs/ddd/index.md".to_string()),
            aliases: Vec::new(),
            status: NoteStatus::Draft,
            tags: vec!["hub".to_string(), "grafyn".to_string()],
            schema_version: crate::models::note::CURRENT_NOTE_SCHEMA_VERSION,
            migration_source: Some("topic_hub".to_string()),
            properties: HashMap::from([(PROP_IS_TOPIC_HUB.to_string(), Value::Bool(true))]),
        })?;
        let note = write_note(&mut store, "Ownership", "Rust ownership rules.", &["rust"])?;

        let result = sync_topic_hubs(&mut store);

        assert_eq!(
            result.all_notes.iter().map(|n| &n.id).collect::<Vec<_>>(),
            [&note.id]
        );
        assert_eq!(result.removed_note_ids, [noisy_hub.id]);
        Ok(())
    }

    #[test]
    fn hub_notes_of_the_user_flagged_by_older_releases_are_never_touched() -> Result<()> {
        let dir = tempdir()?;
        for (file, title) in [
            ("moc.md", "My map of content"),
            ("ddd.md", "Hub: Ddd"),
            ("rust-a.md", "Hub: Rust"),
            ("rust-b.md", "Hub: Rust"),
        ] {
            std::fs::write(
                dir.path().join(file),
                format!("---\ntitle: '{title}'\ntags: [hub]\nmigration_source: markdown_migration\noptimizer_managed: true\n---\n\nMY OWN WORDS [[Props]]"),
            )?;
        }
        let before = vault_files(dir.path());
        let mut store = KnowledgeStore::new(dir.path().to_path_buf(), dir.path().to_path_buf());
        write_note(&mut store, "Ownership", "Moves.", &["rust"])?;

        let result = sync_topic_hubs(&mut store);

        assert_eq!(result.removed_note_ids, Vec::<String>::new());
        for (path, _, bytes) in before {
            assert!(std::fs::read(&path)? == bytes, "{}", path.display());
        }
        Ok(())
    }

    #[test]
    fn a_note_or_hub_that_cannot_be_written_does_not_stop_the_others() -> Result<()> {
        let dir = tempdir()?;
        // A file where the hub folder belongs: this one hub cannot be created.
        std::fs::create_dir_all(dir.path().join("_grafyn/hubs"))?;
        std::fs::write(dir.path().join("_grafyn/hubs/gardening"), "")?;
        // Read-only file for Windows, read-only folder for Unix.
        let locked_dir = dir.path().join("a");
        let locked_file = locked_dir.join("locked.md");
        std::fs::create_dir(&locked_dir)?;
        std::fs::write(&locked_file, "Locked #astronomy")?;
        std::fs::write(dir.path().join("b.md"), "Soil #gardening")?;
        for file in ["n0.md", "n1.md"] {
            std::fs::write(dir.path().join(file), "Stars #astronomy")?;
        }
        let writable = [&locked_file, &locked_dir].map(|path| {
            let original = std::fs::metadata(path).unwrap().permissions();
            let mut read_only = original.clone();
            read_only.set_readonly(true);
            std::fs::set_permissions(path, read_only).unwrap();
            (path, original)
        });
        let mut store = KnowledgeStore::new(dir.path().to_path_buf(), dir.path().to_path_buf());

        let first = sync_topic_hubs(&mut store);
        let second = sync_topic_hubs(&mut store);
        for (path, original) in writable.into_iter().rev() {
            std::fs::set_permissions(path, original)?;
        }

        for file in ["n0.md", "n1.md"] {
            let note = store.find_note_by_relative_path(file)?.unwrap();
            assert_eq!(note.topic_key().as_deref(), Some("astronomy"), "{file}");
        }
        let hub = first
            .all_notes
            .iter()
            .find(|note| note.is_topic_hub())
            .expect("astronomy hub");
        for member in ["n0", "n1", "locked"] {
            assert!(hub.content.contains(member), "{}", hub.content);
        }
        assert_eq!(second.changed_note_ids, Vec::<String>::new());
        assert_eq!(second.removed_note_ids, Vec::<String>::new());
        Ok(())
    }
}
