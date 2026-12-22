use crate::models::link_discovery::{
    DismissLinkSuggestionResponse, LinkDiscoveryStatus, LinkSuggestionQueueEntry,
};
use crate::models::note::{ChunkResult, Note, ZettelLinkCandidate};
use crate::models::settings::UserSettings;
use crate::services::atomic_io::write_atomic;
use crate::services::canvas_block;
use crate::services::retrieval::RetrievalResult;
use crate::services::similarity::{sparse_cosine, SimilarityProvider, TfIdfProvider};
use crate::services::words::{distinct_words, is_cjk, is_filler, pieces};
use crate::services::yake::{self, YakeConfig, STOPWORDS};
use chrono::{DateTime, Utc};
use lazy_static::lazy_static;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
#[cfg(feature = "tauri-app")]
use std::time::Instant;

#[cfg(feature = "tauri-app")]
use crate::AppState;

const MAX_LOCAL_CANDIDATES: usize = 40;
const DEFAULT_CHUNK_LIMIT: usize = 60;
const PROFILE_VECTOR_TEXT_LIMIT: usize = 1600;
/// Raise when ranking changes so suggestions cached by the old rules are rebuilt.
const RANKING_VERSION: u32 = 1;

lazy_static! {
    static ref PROPER_NOUN_RE: Regex = Regex::new(r"\b[A-Z][a-z]+(?:\s+[A-Z][a-z]+)+\b").unwrap();
    static ref ACRONYM_RE: Regex = Regex::new(r"\b[A-Z]{2,}\b").unwrap();
    static ref WIKILINK_RE: Regex = Regex::new(r"\[\[.+?\]\]").unwrap();
    static ref FENCED_CODE_RE: Regex = Regex::new(r"(?s)```.*?```").unwrap();
    static ref INLINE_CODE_RE: Regex = Regex::new(r"`[^`]+`").unwrap();
}

#[cfg(test)]
thread_local! {
    pub(crate) static BUILD_PROFILE_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static RECORD_WRITES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct LinkDiscoveryProfile {
    pub note_id: String,
    pub title: String,
    pub tags: Vec<String>,
    #[serde(default)]
    pub is_topic_hub: bool,
    pub summary: String,
    pub key_terms: Vec<String>,
    pub term_vector: HashMap<String, f64>,
    pub existing_link_ids: Vec<String>,
    pub content_hash: String,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct StoredDiscoveryNote {
    profile: LinkDiscoveryProfile,
    #[serde(default)]
    links: Vec<ZettelLinkCandidate>,
    #[serde(default)]
    exploratory_links: Vec<ZettelLinkCandidate>,
    #[serde(default)]
    cached_at: Option<DateTime<Utc>>,
    #[serde(default)]
    is_stale: bool,
    #[serde(default)]
    dismissed_target_ids: HashSet<String>,
    #[serde(default)]
    ranking_version: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct PersistedQueueState {
    #[serde(default)]
    queue: Vec<QueuedNote>,
    #[serde(default)]
    last_run_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct QueuedNote {
    note_id: String,
    priority: QueuePriority,
    enqueued_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
enum QueuePriority {
    Dirty,
    Unlinked,
    Stale,
}

impl QueuePriority {
    fn as_str(self) -> &'static str {
        match self {
            Self::Dirty => "dirty",
            Self::Unlinked => "unlinked",
            Self::Stale => "stale",
        }
    }
}

#[derive(Debug, Clone)]
pub struct DiscoverySnapshot {
    pub source_profile: LinkDiscoveryProfile,
    pub dismissed_target_ids: HashSet<String>,
}

#[derive(Debug, Clone)]
pub struct BackgroundDiscoveryJob {
    pub note_id: String,
    pub priority: String,
}

#[derive(Debug, Clone, Default)]
pub struct LocalCandidateSignals {
    pub target_id: String,
    pub target_title: String,
    pub note_score: f64,
    pub chunk_score: f64,
    pub tag_overlap: usize,
    pub tag_overlap_ratio: f64,
    pub key_term_cosine: f64,
    pub graph_proximity: f64,
}

#[derive(Debug, Clone)]
pub struct RankedLinkCandidate {
    pub candidate: ZettelLinkCandidate,
    pub local_score: f64,
}

#[derive(Debug, Clone, Default)]
pub struct LinkDiscoveryService {
    notes_dir: PathBuf,
    queue_path: PathBuf,
    stored_notes: HashMap<String, StoredDiscoveryNote>,
    queue: Vec<QueuedNote>,
    last_run_at: Option<DateTime<Utc>>,
    current_note_id: Option<String>,
}

impl LinkDiscoveryService {
    pub fn new(data_path: PathBuf) -> Self {
        let base_dir = data_path.join("link_discovery");
        let notes_dir = base_dir.join("notes");
        let queue_path = base_dir.join("queue.json");
        let _ = std::fs::create_dir_all(&notes_dir);

        let mut service = Self {
            notes_dir,
            queue_path,
            stored_notes: HashMap::new(),
            queue: Vec::new(),
            last_run_at: None,
            current_note_id: None,
        };
        service.load_from_disk();
        service
    }

    pub fn bootstrap(&mut self, notes: &[Note]) {
        let actual_ids: HashSet<String> = notes.iter().map(|note| note.id.clone()).collect();
        let title_to_id = build_reference_index(notes);

        for note in notes {
            let previous = self.record(&note.id);
            // Unchanged text: reuse the YAKE/TF-IDF fields and only refresh the cheap ones.
            let profile = match previous
                .as_ref()
                .filter(|record| record.profile.content_hash == profile_content_hash(note))
            {
                Some(record) => reuse_profile(note, &title_to_id, &record.profile),
                None => build_profile(note, &title_to_id),
            };
            let content_changed = previous
                .as_ref()
                .map(|record| record.profile.content_hash != profile.content_hash)
                .unwrap_or(true);
            let previous_state = previous
                .as_ref()
                .map(|record| (record.profile.clone(), record.is_stale));

            let mut record = previous.unwrap_or_default();
            if content_changed {
                record.links.clear();
                record.exploratory_links.clear();
                record.cached_at = None;
                record.is_stale = true;
            }
            if record.cached_at.is_none() {
                record.is_stale = true;
            }
            // The target of a suggestion can be deleted while Grafyn is closed.
            let suggestions = record.links.len() + record.exploratory_links.len();
            let in_vault = |link: &ZettelLinkCandidate| actual_ids.contains(&link.target_id);
            record.links.retain(in_vault);
            record.exploratory_links.retain(in_vault);
            let pruned = record.links.len() + record.exploratory_links.len() != suggestions;
            record.profile = profile.clone();

            let record_changed = pruned
                || previous_state.is_none_or(|(old_profile, old_stale)| {
                    old_profile != profile || old_stale != record.is_stale
                });
            self.stored_notes.insert(note.id.clone(), record.clone());
            if record_changed {
                self.persist_note_record(&note.id);
            }

            if content_changed {
                self.enqueue(note.id.clone(), QueuePriority::Dirty);
            } else if record.is_stale {
                self.enqueue(note.id.clone(), QueuePriority::Stale);
            }
            if record.is_stale && profile.existing_link_ids.is_empty() {
                self.enqueue(note.id.clone(), QueuePriority::Unlinked);
            }
        }

        // Other vaults share the data folder, so the files of their notes stay.
        self.stored_notes.retain(|id, _| actual_ids.contains(id));
        self.queue
            .retain(|queued| actual_ids.contains(&queued.note_id));
        self.current_note_id = self
            .current_note_id
            .take()
            .filter(|current| actual_ids.contains(current));

        self.persist_queue_state();
    }

    pub fn sync_note(&mut self, note: &Note) {
        let mut title_to_id = self
            .stored_notes
            .iter()
            .map(|(id, record)| (record.profile.title.to_lowercase(), id.clone()))
            .collect::<HashMap<_, _>>();
        title_to_id.insert(note.title.to_lowercase(), note.id.clone());
        title_to_id.insert(note.relative_path.to_lowercase(), note.id.clone());
        for alias in &note.aliases {
            title_to_id
                .entry(alias.to_lowercase())
                .or_insert_with(|| note.id.clone());
        }

        let previous = self.record(&note.id);
        let profile = build_profile(note, &title_to_id);
        let content_changed = previous
            .as_ref()
            .map(|record| record.profile.content_hash != profile.content_hash)
            .unwrap_or(true);

        let mut record = previous.unwrap_or_default();
        if content_changed {
            record.links.clear();
            record.exploratory_links.clear();
            record.cached_at = None;
            record.is_stale = true;
        } else if record.cached_at.is_none() {
            record.is_stale = true;
        }

        record.profile = profile.clone();

        self.stored_notes.insert(note.id.clone(), record);
        self.persist_note_record(&note.id);

        self.enqueue(note.id.clone(), QueuePriority::Dirty);
        if profile.existing_link_ids.is_empty() {
            self.enqueue(note.id.clone(), QueuePriority::Unlinked);
        }
        self.persist_queue_state();
    }

    pub fn remove_note(&mut self, note_id: &str) {
        self.stored_notes.remove(note_id);
        self.queue.retain(|queued| queued.note_id != note_id);
        self.current_note_id = self
            .current_note_id
            .clone()
            .filter(|current| current != note_id);

        let file_path = self.note_file_path(note_id);
        if file_path.exists() {
            let _ = std::fs::remove_file(&file_path);
        }

        let mut pruned_ids = Vec::new();
        for (owner_id, record) in &mut self.stored_notes {
            let before = record.links.len() + record.exploratory_links.len();
            record.links.retain(|link| link.target_id != note_id);
            record
                .exploratory_links
                .retain(|link| link.target_id != note_id);
            if record.links.len() + record.exploratory_links.len() != before {
                pruned_ids.push(owner_id.clone());
            }
        }
        for owner_id in pruned_ids {
            self.persist_note_record(&owner_id);
        }
    }

    pub fn snapshot_for_note(&self, note_id: &str) -> Option<DiscoverySnapshot> {
        let record = self.stored_notes.get(note_id)?;
        Some(DiscoverySnapshot {
            source_profile: record.profile.clone(),
            dismissed_target_ids: record.dismissed_target_ids.clone(),
        })
    }

    pub fn store_discovery_result(
        &mut self,
        snapshot: &DiscoverySnapshot,
        links: Vec<ZettelLinkCandidate>,
        exploratory_links: Vec<ZettelLinkCandidate>,
    ) {
        let note_id = snapshot.source_profile.note_id.as_str();
        let exists = |link: &ZettelLinkCandidate| self.stored_notes.contains_key(&link.target_id);
        let links = links.into_iter().filter(exists).collect::<Vec<_>>();
        let exploratory_links = exploratory_links
            .into_iter()
            .filter(exists)
            .collect::<Vec<_>>();
        let Some(record) = self.stored_notes.get_mut(note_id) else {
            return;
        };
        // The note was edited while its job ran: leave it stale for a new job.
        if record.profile.content_hash != snapshot.source_profile.content_hash {
            return;
        }
        let still_wanted =
            |link: &ZettelLinkCandidate| !record.dismissed_target_ids.contains(&link.target_id);

        record.links = links.into_iter().filter(still_wanted).collect();
        record.exploratory_links = exploratory_links.into_iter().filter(still_wanted).collect();
        record.ranking_version = RANKING_VERSION;
        record.cached_at = Some(Utc::now());
        record.is_stale = false;

        self.persist_note_record(note_id);
    }

    pub fn list_queue_entries(
        &self,
        status: Option<&str>,
        limit: usize,
    ) -> Vec<LinkSuggestionQueueEntry> {
        let include_all = status
            .map(|value| value.eq_ignore_ascii_case("all"))
            .unwrap_or(false);

        let mut entries = self
            .stored_notes
            .iter()
            .filter_map(|(note_id, record)| {
                let pending_count = record.links.len() + record.exploratory_links.len();
                if pending_count == 0 && !include_all {
                    return None;
                }

                Some(LinkSuggestionQueueEntry {
                    note_id: note_id.clone(),
                    note_title: record.profile.title.clone(),
                    links: record.links.clone(),
                    exploratory_links: record.exploratory_links.clone(),
                    cached_at: record.cached_at,
                    is_stale: record.is_stale,
                    source: "cache".to_string(),
                    status: if pending_count > 0 {
                        "pending".to_string()
                    } else {
                        "empty".to_string()
                    },
                    priority: self
                        .queue
                        .iter()
                        .find(|queued| queued.note_id == *note_id)
                        .map(|queued| queued.priority.as_str().to_string())
                        .unwrap_or_default(),
                    pending_count,
                    updated_at: Some(record.profile.updated_at),
                })
            })
            .collect::<Vec<_>>();

        entries.sort_by(|a, b| {
            b.cached_at
                .cmp(&a.cached_at)
                .then_with(|| b.pending_count.cmp(&a.pending_count))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        entries.truncate(limit);
        entries
    }

    pub fn dismiss_suggestion(
        &mut self,
        note_id: &str,
        target_id: &str,
    ) -> DismissLinkSuggestionResponse {
        let mut removed = false;
        let mut remaining = 0;

        if let Some(record) = self.stored_notes.get_mut(note_id) {
            let before = record.links.len() + record.exploratory_links.len();
            record.dismissed_target_ids.insert(target_id.to_string());
            record
                .links
                .retain(|candidate| candidate.target_id != target_id);
            record
                .exploratory_links
                .retain(|candidate| candidate.target_id != target_id);
            remaining = record.links.len() + record.exploratory_links.len();
            removed = before != remaining;
            self.persist_note_record(note_id);
        }

        DismissLinkSuggestionResponse {
            note_id: note_id.to_string(),
            removed,
            remaining,
        }
    }

    pub fn status(&self, settings: &UserSettings) -> LinkDiscoveryStatus {
        let pending_notes = self
            .stored_notes
            .values()
            .filter(|record| !record.links.is_empty() || !record.exploratory_links.is_empty())
            .count();
        let pending_suggestions = self
            .stored_notes
            .values()
            .map(|record| record.links.len() + record.exploratory_links.len())
            .sum();
        let stale_notes = self
            .stored_notes
            .values()
            .filter(|record| record.is_stale)
            .count();

        LinkDiscoveryStatus {
            enabled: settings.background_link_discovery_enabled,
            is_running: self.current_note_id.is_some(),
            queue_size: self.queue.len(),
            pending_notes,
            pending_suggestions,
            stale_notes,
            last_run_at: self.last_run_at,
            current_note_id: self.current_note_id.clone(),
            current_note_title: self
                .current_note_id
                .as_ref()
                .and_then(|note_id| self.stored_notes.get(note_id))
                .map(|record| record.profile.title.clone()),
        }
    }

    pub fn next_background_job(
        &mut self,
        settings: &UserSettings,
    ) -> Option<BackgroundDiscoveryJob> {
        if !settings.background_link_discovery_enabled || self.current_note_id.is_some() {
            return None;
        }

        self.queue.sort_by(|a, b| {
            a.priority
                .cmp(&b.priority)
                .then_with(|| a.enqueued_at.cmp(&b.enqueued_at))
        });

        let next = self.queue.first()?.clone();
        self.queue.remove(0);
        self.current_note_id = Some(next.note_id.clone());
        self.persist_queue_state();

        Some(BackgroundDiscoveryJob {
            note_id: next.note_id,
            priority: next.priority.as_str().to_string(),
        })
    }

    pub fn complete_background_job(&mut self, note_id: &str) {
        if self.current_note_id.as_deref() == Some(note_id) {
            self.current_note_id = None;
        }
        self.last_run_at = Some(Utc::now());

        // Edited while the job ran, when `enqueue` skips the current note.
        if self
            .stored_notes
            .get(note_id)
            .is_some_and(|record| record.is_stale)
        {
            self.enqueue(note_id.to_string(), QueuePriority::Dirty);
        }

        self.persist_queue_state();
    }

    fn enqueue(&mut self, note_id: String, priority: QueuePriority) {
        if self.current_note_id.as_deref() == Some(note_id.as_str()) {
            return;
        }

        if let Some(existing) = self
            .queue
            .iter_mut()
            .find(|queued| queued.note_id == note_id)
        {
            if priority < existing.priority {
                existing.priority = priority;
            }
            return;
        }

        self.queue.push(QueuedNote {
            note_id,
            priority,
            enqueued_at: Utc::now(),
        });
    }

    /// The note's record, from disk when its vault was not open until now.
    fn record(&self, note_id: &str) -> Option<StoredDiscoveryNote> {
        if let Some(record) = self.stored_notes.get(note_id) {
            return Some(record.clone());
        }
        let contents = std::fs::read_to_string(self.note_file_path(note_id)).ok()?;
        let mut record: StoredDiscoveryNote = serde_json::from_str(&contents).ok()?;
        if record.ranking_version != RANKING_VERSION {
            record.links.clear();
            record.exploratory_links.clear();
            record.cached_at = None;
            record.is_stale = true;
        }
        Some(record)
    }

    fn load_from_disk(&mut self) {
        if self.queue_path.exists() {
            if let Ok(contents) = std::fs::read_to_string(&self.queue_path) {
                if let Ok(state) = serde_json::from_str::<PersistedQueueState>(&contents) {
                    self.queue = state.queue;
                    self.last_run_at = state.last_run_at;
                }
            }
        }
    }

    fn persist_note_record(&self, note_id: &str) {
        #[cfg(test)]
        RECORD_WRITES.with(|writes| writes.set(writes.get() + 1));
        if let Some(record) = self.stored_notes.get(note_id) {
            let path = self.note_file_path(note_id);
            if let Ok(contents) = serde_json::to_string_pretty(record) {
                let _ = write_atomic(&path, contents.as_bytes());
            }
        }
    }

    fn persist_queue_state(&self) {
        let state = PersistedQueueState {
            queue: self.queue.clone(),
            last_run_at: self.last_run_at,
        };

        if let Some(parent) = self.queue_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }

        if let Ok(contents) = serde_json::to_string_pretty(&state) {
            let _ = write_atomic(&self.queue_path, contents.as_bytes());
        }
    }

    fn note_file_path(&self, note_id: &str) -> PathBuf {
        self.notes_dir.join(format!("{}.json", note_id))
    }
}

pub fn rank_local_candidates(
    mut signals: Vec<LocalCandidateSignals>,
    limit: usize,
) -> Vec<RankedLinkCandidate> {
    for signal in &mut signals {
        signal.note_score = signal.note_score.clamp(0.0, 1.0);
        signal.chunk_score = signal.chunk_score.clamp(0.0, 1.0);
        signal.tag_overlap_ratio = signal.tag_overlap_ratio.clamp(0.0, 1.0);
        signal.key_term_cosine = signal.key_term_cosine.clamp(0.0, 1.0);
        signal.graph_proximity = signal.graph_proximity.clamp(0.0, 1.0);
    }

    let mut ranked = signals
        .into_iter()
        .map(|signal| {
            let local_score = (signal.note_score * 0.35)
                + (signal.chunk_score * 0.20)
                + (signal.tag_overlap_ratio * 0.15)
                + (signal.key_term_cosine * 0.20)
                + (signal.graph_proximity * 0.10);

            let link_type = if signal.graph_proximity >= 0.45 && signal.note_score >= 0.65 {
                "expands"
            } else {
                "related"
            };
            let confidence = (0.35 + (local_score * 0.60)).min(0.96);

            let reason = format!(
                "Local match: note {:.2}, chunk {:.2}, tags {}, terms {:.2}, graph {:.2}",
                signal.note_score,
                signal.chunk_score,
                signal.tag_overlap,
                signal.key_term_cosine,
                signal.graph_proximity
            );

            RankedLinkCandidate {
                candidate: ZettelLinkCandidate {
                    target_id: signal.target_id,
                    target_title: signal.target_title,
                    link_type: link_type.to_string(),
                    confidence: round_confidence(confidence),
                    reason,
                },
                local_score,
            }
        })
        .collect::<Vec<_>>();

    ranked.sort_by(|a, b| {
        b.local_score
            .partial_cmp(&a.local_score)
            .unwrap_or(Ordering::Equal)
            .then_with(|| {
                b.candidate
                    .confidence
                    .partial_cmp(&a.candidate.confidence)
                    .unwrap_or(Ordering::Equal)
            })
    });
    ranked.truncate(limit);
    ranked
}

fn sample_exploratory_candidates(
    source_profile: &LinkDiscoveryProfile,
    stored_notes: &HashMap<String, StoredDiscoveryNote>,
    excluded_ids: &HashSet<String>,
    limit: usize,
) -> Vec<RankedLinkCandidate> {
    let source_tags = source_profile
        .tags
        .iter()
        .map(|tag| tag.to_lowercase())
        .collect::<HashSet<_>>();
    let source_terms = source_profile
        .key_terms
        .iter()
        .cloned()
        .collect::<HashSet<_>>();

    let mut plausible_pool = stored_notes
        .values()
        .map(|record| &record.profile)
        .filter(|profile| {
            !profile.is_topic_hub
                && profile.note_id != source_profile.note_id
                && !excluded_ids.contains(&profile.note_id)
        })
        .filter_map(|profile| {
            let term_cosine = sparse_cosine(&source_profile.term_vector, &profile.term_vector);
            let candidate_tags = profile
                .tags
                .iter()
                .map(|tag| tag.to_lowercase())
                .collect::<HashSet<_>>();
            let tag_overlap = source_tags.intersection(&candidate_tags).count();
            let title_overlap = title_token_overlap(&source_profile.title, &profile.title) as f64;
            let shared_key_terms = source_terms
                .intersection(&profile.key_terms.iter().cloned().collect::<HashSet<_>>())
                .count();
            let weak_signal = term_cosine.max((tag_overlap as f64 * 0.18) + (title_overlap * 0.12));

            if weak_signal < 0.04 && shared_key_terms == 0 {
                return None;
            }

            Some((weak_signal, profile))
        })
        .collect::<Vec<_>>();

    plausible_pool.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(Ordering::Equal)
            .then_with(|| a.1.note_id.cmp(&b.1.note_id))
    });

    plausible_pool
        .into_iter()
        .take(limit)
        .map(|(weak_signal, profile)| RankedLinkCandidate {
            candidate: ZettelLinkCandidate {
                target_id: profile.note_id.clone(),
                target_title: profile.title.clone(),
                link_type: "related".to_string(),
                confidence: round_confidence((0.20 + weak_signal * 0.28).min(0.72)),
                reason: format!("Exploratory match: weak signal {:.2}", weak_signal),
            },
            local_score: weak_signal,
        })
        .collect()
}

pub fn build_profile(note: &Note, title_to_id: &HashMap<String, String>) -> LinkDiscoveryProfile {
    #[cfg(test)]
    BUILD_PROFILE_CALLS.with(|calls| calls.set(calls.get() + 1));
    let content = canvas_block::without_markers(&note.content);
    let summary = extract_summary(&content);
    let clean_content = clean_markdown(&content);
    let compact_content = truncate_text(clean_content.trim(), PROFILE_VECTOR_TEXT_LIMIT);
    let vector_source = format!("{} {} {}", note.title, summary, compact_content);
    let provider = TfIdfProvider::new();
    let term_vector = provider.encode(&vector_source).terms;
    let key_terms = extract_key_terms(&vector_source)
        .into_iter()
        .collect::<Vec<_>>();
    LinkDiscoveryProfile {
        summary,
        key_terms,
        term_vector,
        ..profile_shell(note, title_to_id)
    }
}

/// Rebuilds a profile for unchanged text, keeping the expensive text-derived fields.
fn reuse_profile(
    note: &Note,
    title_to_id: &HashMap<String, String>,
    previous: &LinkDiscoveryProfile,
) -> LinkDiscoveryProfile {
    LinkDiscoveryProfile {
        summary: previous.summary.clone(),
        key_terms: previous.key_terms.clone(),
        term_vector: previous.term_vector.clone(),
        ..profile_shell(note, title_to_id)
    }
}

fn profile_content_hash(note: &Note) -> String {
    // Older versions stored whole CJK sentences as terms, so those profiles need a new hash.
    let splitter = if [&note.title, &note.content]
        .iter()
        .any(|text| text.contains(is_cjk))
    {
        "\ncjk-pairs"
    } else {
        ""
    };
    stable_hash_string(&format!(
        "{}\n{}\n{}{splitter}",
        note.title,
        note.content,
        note.tags.join(",")
    ))
}

/// The cheap, vault-relative profile fields (links resolve against other notes' titles).
fn profile_shell(note: &Note, title_to_id: &HashMap<String, String>) -> LinkDiscoveryProfile {
    let mut existing_link_ids = note
        .parsed_links
        .iter()
        .filter_map(|parsed_link| {
            parsed_link
                .lookup_keys()
                .iter()
                .find_map(|key| title_to_id.get(key))
        })
        .cloned()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    // Sorted so an unchanged note compares equal and its record is not rewritten.
    existing_link_ids.sort();

    LinkDiscoveryProfile {
        note_id: note.id.clone(),
        title: note.title.clone(),
        tags: note.tags.clone(),
        is_topic_hub: note.is_topic_hub(),
        existing_link_ids,
        content_hash: profile_content_hash(note),
        updated_at: note.updated_at,
        ..LinkDiscoveryProfile::default()
    }
}

fn build_reference_index(notes: &[Note]) -> HashMap<String, String> {
    let mut refs = HashMap::new();
    for note in notes {
        refs.entry(note.title.to_lowercase())
            .or_insert_with(|| note.id.clone());
        refs.entry(note.relative_path.to_lowercase())
            .or_insert_with(|| note.id.clone());
        for alias in &note.aliases {
            refs.entry(alias.to_lowercase())
                .or_insert_with(|| note.id.clone());
        }
    }
    refs
}

pub fn title_token_overlap(left: &str, right: &str) -> usize {
    let token = |word: &str| (word.len() >= 3 && !is_filler(word)).then(|| word.to_lowercase());
    let right_tokens = pieces(right).filter_map(token).collect::<HashSet<_>>();
    distinct_words(left, |word| {
        token(word).filter(|token| right_tokens.contains(token))
    })
    .len()
}

pub fn clean_markdown(content: &str) -> String {
    let clean = FENCED_CODE_RE.replace_all(content, "");
    let clean = INLINE_CODE_RE.replace_all(&clean, "");
    WIKILINK_RE.replace_all(&clean, "").to_string()
}

pub fn extract_summary(content: &str) -> String {
    let tldr = content
        .lines()
        .skip_while(|line| !line.contains("## TL;DR"))
        .skip(1)
        .take_while(|line| !line.starts_with("## "))
        .collect::<Vec<_>>()
        .join(" ");
    if !tldr.trim().is_empty() {
        return truncate_text(tldr.trim(), 280);
    }

    let clean = clean_markdown(content);
    let first_paragraph = clean
        .split("\n\n")
        .map(str::trim)
        .find(|paragraph| !paragraph.is_empty() && !paragraph.starts_with('#'))
        .unwrap_or("");

    truncate_text(first_paragraph, 280)
}

pub fn extract_key_terms(content: &str) -> HashSet<String> {
    let stopwords: HashSet<&str> = STOPWORDS.iter().copied().collect();
    let clean = clean_markdown(content);
    let mut terms = HashSet::new();

    let config = YakeConfig {
        max_ngram_size: 2,
        top_k: 15,
        ..YakeConfig::default()
    };
    for keyphrase in yake::extract_keyphrases(&clean, &config) {
        terms.insert(keyphrase.text.to_lowercase());
    }

    for matched in PROPER_NOUN_RE.find_iter(&clean) {
        let term = matched.as_str().to_lowercase();
        if term.len() >= 3 && !stopwords.contains(term.as_str()) {
            terms.insert(term);
        }
    }

    for matched in ACRONYM_RE.find_iter(&clean) {
        let term = matched.as_str().to_lowercase();
        if term.len() >= 2 {
            terms.insert(term);
        }
    }

    terms
}

fn truncate_text(content: &str, max_chars: usize) -> String {
    content.chars().take(max_chars).collect::<String>()
}

fn round_confidence(confidence: f64) -> f64 {
    (confidence * 100.0).round() / 100.0
}

fn stable_hash_string(value: &str) -> String {
    stable_hash_u64(value).to_string()
}

fn stable_hash_u64<T: Hash + ?Sized>(value: &T) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

fn exploratory_limit(max_links: usize) -> usize {
    max_links.clamp(5, 8)
}

#[cfg(feature = "tauri-app")]
pub async fn discover_for_note(
    state: &AppState,
    note_id: &str,
    max_links: usize,
) -> Result<(), String> {
    let total_started_at = Instant::now();

    let snapshot = {
        let discovery = state.link_discovery.read().await;
        discovery
            .snapshot_for_note(note_id)
            .ok_or_else(|| format!("Note not found in link discovery cache: {}", note_id))?
    };

    let query = build_discovery_query(&snapshot.source_profile);

    let note_results = {
        let search = state.search_service.read().await;
        let graph = state.graph_index.read().await;
        let retrieval = state.retrieval_service.read().await;
        retrieval
            .retrieve(
                &search,
                &graph,
                &query,
                MAX_LOCAL_CANDIDATES,
                &[note_id.to_string()],
            )
            .unwrap_or_default()
    };

    let chunk_results = {
        let chunks = state.chunk_index.read().await;
        let graph = state.graph_index.read().await;
        let retrieval = state.retrieval_service.read().await;
        retrieval
            .retrieve_chunks(
                &chunks,
                &graph,
                &query,
                DEFAULT_CHUNK_LIMIT * 32,
                &[note_id.to_string()],
            )
            .unwrap_or_default()
    };

    let second_hop_counts = {
        let graph = state.graph_index.read().await;
        build_second_hop_counts(&graph, &snapshot.source_profile)
    };

    let topic_relation_scores = {
        let graph = state.graph_index.read().await;
        note_results
            .iter()
            .map(|result| result.note.id.clone())
            .chain(
                chunk_results
                    .iter()
                    .map(|chunk| chunk.parent_note_id.clone()),
            )
            .chain(second_hop_counts.keys().cloned())
            .collect::<HashSet<_>>()
            .into_iter()
            .map(|candidate_id| {
                let score = graph.topic_relation_score(note_id, &candidate_id);
                (candidate_id, score)
            })
            .collect::<HashMap<_, _>>()
    };

    let ranking_started_at = Instant::now();
    let (ranked_links, exploratory_ranked) = {
        let discovery = state.link_discovery.read().await;
        let ranked_links = build_local_ranked_candidates(
            &snapshot.source_profile,
            &snapshot.dismissed_target_ids,
            &discovery.stored_notes,
            &note_results,
            &chunk_results,
            &second_hop_counts,
            &topic_relation_scores,
        );

        let mut excluded_ids = snapshot.dismissed_target_ids.clone();
        excluded_ids.insert(snapshot.source_profile.note_id.clone());
        excluded_ids.extend(snapshot.source_profile.existing_link_ids.iter().cloned());
        excluded_ids.extend(
            ranked_links
                .iter()
                .take(MAX_LOCAL_CANDIDATES)
                .map(|candidate| candidate.candidate.target_id.clone()),
        );

        let exploratory_ranked = sample_exploratory_candidates(
            &snapshot.source_profile,
            &discovery.stored_notes,
            &excluded_ids,
            exploratory_limit(max_links),
        );

        (ranked_links, exploratory_ranked)
    };

    log::debug!(
        "Discover links for '{}' completed in {} ms (ranking {} ms, notes {}, chunks {})",
        note_id,
        total_started_at.elapsed().as_millis(),
        ranking_started_at.elapsed().as_millis(),
        note_results.len(),
        chunk_results.len()
    );

    let links = ranked_links
        .iter()
        .take(max_links)
        .map(|candidate| candidate.candidate.clone())
        .collect::<Vec<_>>();
    let exploratory_links = exploratory_ranked
        .iter()
        .take(exploratory_limit(max_links))
        .map(|candidate| candidate.candidate.clone())
        .collect::<Vec<_>>();

    state
        .link_discovery
        .write()
        .await
        .store_discovery_result(&snapshot, links, exploratory_links);
    Ok(())
}

fn build_local_ranked_candidates(
    source_profile: &LinkDiscoveryProfile,
    dismissed_target_ids: &HashSet<String>,
    stored_notes: &HashMap<String, StoredDiscoveryNote>,
    note_results: &[RetrievalResult],
    chunk_results: &[ChunkResult],
    second_hop_counts: &HashMap<String, usize>,
    topic_relation_scores: &HashMap<String, f64>,
) -> Vec<RankedLinkCandidate> {
    let source_tags = source_profile
        .tags
        .iter()
        .map(|tag| tag.to_lowercase())
        .collect::<HashSet<_>>();
    let excluded_ids = source_profile
        .existing_link_ids
        .iter()
        .cloned()
        .chain(std::iter::once(source_profile.note_id.clone()))
        .chain(dismissed_target_ids.iter().cloned())
        .collect::<HashSet<_>>();

    let max_note_score = note_results
        .iter()
        .map(|result| result.score)
        .fold(0.0_f32, f32::max)
        .max(0.001);
    let max_chunk_score = chunk_results
        .iter()
        .map(|result| result.search_score)
        .fold(0.0_f32, f32::max)
        .max(0.001);

    let mut signals_map: HashMap<String, LocalCandidateSignals> = HashMap::new();

    for result in note_results {
        if excluded_ids.contains(&result.note.id) {
            continue;
        }
        if let Some(StoredDiscoveryNote { profile, .. }) = stored_notes.get(&result.note.id) {
            if profile.is_topic_hub {
                continue;
            }
            let entry = signals_map
                .entry(result.note.id.clone())
                .or_insert_with(|| base_signals(profile));
            entry.note_score = (result.score / max_note_score) as f64;
        }
    }

    for chunk in chunk_results {
        if excluded_ids.contains(&chunk.parent_note_id) {
            continue;
        }
        if let Some(StoredDiscoveryNote { profile, .. }) = stored_notes.get(&chunk.parent_note_id) {
            if profile.is_topic_hub {
                continue;
            }
            let entry = signals_map
                .entry(chunk.parent_note_id.clone())
                .or_insert_with(|| base_signals(profile));
            let normalized = (chunk.search_score / max_chunk_score) as f64;
            if normalized > entry.chunk_score {
                entry.chunk_score = normalized;
            }
        }
    }

    let max_second_hop = second_hop_counts
        .values()
        .copied()
        .max()
        .unwrap_or(1)
        .max(1) as f64;
    for (candidate_id, count) in second_hop_counts {
        if excluded_ids.contains(candidate_id) {
            continue;
        }
        if let Some(StoredDiscoveryNote { profile, .. }) = stored_notes.get(candidate_id) {
            if profile.is_topic_hub {
                continue;
            }
            let entry = signals_map
                .entry(candidate_id.clone())
                .or_insert_with(|| base_signals(profile));
            let second_hop_score = (*count as f64 / max_second_hop).clamp(0.0, 1.0);
            entry.graph_proximity = entry.graph_proximity.max(second_hop_score);
        }
    }

    let source_link_set = source_profile
        .existing_link_ids
        .iter()
        .cloned()
        .collect::<HashSet<_>>();
    for (candidate_id, entry) in &mut signals_map {
        if let Some(StoredDiscoveryNote { profile, .. }) = stored_notes.get(candidate_id) {
            if profile.is_topic_hub {
                continue;
            }
            let candidate_tags = profile
                .tags
                .iter()
                .map(|tag| tag.to_lowercase())
                .collect::<HashSet<_>>();
            let tag_overlap = source_tags.intersection(&candidate_tags).count();
            let tag_union = source_tags.union(&candidate_tags).count().max(1);
            let shared_neighbors = profile
                .existing_link_ids
                .iter()
                .filter(|linked_id| source_link_set.contains(*linked_id))
                .count();

            entry.tag_overlap = tag_overlap;
            entry.tag_overlap_ratio = tag_overlap as f64 / tag_union as f64;
            entry.key_term_cosine =
                sparse_cosine(&source_profile.term_vector, &profile.term_vector);
            if !source_link_set.is_empty() {
                let overlap_score =
                    (shared_neighbors as f64 / source_link_set.len() as f64).clamp(0.0, 1.0);
                entry.graph_proximity = entry.graph_proximity.max(overlap_score);
            }
            if let Some(topic_score) = topic_relation_scores.get(candidate_id) {
                entry.graph_proximity = entry.graph_proximity.max(*topic_score);
            }
        }
    }

    let signals = signals_map
        .into_values()
        .filter(|signal| {
            // Search scores are relative to the best hit, so they cannot qualify a note alone.
            signal.graph_proximity > 0.0 || signal.key_term_cosine > 0.08 || signal.tag_overlap > 0
        })
        .collect::<Vec<_>>();

    rank_local_candidates(signals, MAX_LOCAL_CANDIDATES)
}

fn base_signals(profile: &LinkDiscoveryProfile) -> LocalCandidateSignals {
    LocalCandidateSignals {
        target_id: profile.note_id.clone(),
        target_title: profile.title.clone(),
        ..Default::default()
    }
}

fn build_discovery_query(profile: &LinkDiscoveryProfile) -> String {
    let mut terms = vec![profile.title.clone()];
    if !profile.summary.is_empty() {
        terms.push(profile.summary.clone());
    }
    terms.extend(profile.key_terms.iter().take(8).cloned());
    terms.join(" ")
}

fn build_second_hop_counts(
    graph: &crate::services::graph_index::GraphIndex,
    source_profile: &LinkDiscoveryProfile,
) -> HashMap<String, usize> {
    let direct_links = source_profile
        .existing_link_ids
        .iter()
        .cloned()
        .collect::<HashSet<_>>();
    let mut counts = HashMap::new();

    for linked_id in &source_profile.existing_link_ids {
        for neighbor in graph.get_neighbors(linked_id) {
            let candidate_id = neighbor.note.id;
            if candidate_id == source_profile.note_id || direct_links.contains(&candidate_id) {
                continue;
            }
            *counts.entry(candidate_id).or_insert(0) += 1;
        }
    }

    counts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::note::{NoteStatus, ParsedLink, RelationType};
    use std::collections::HashMap;

    fn make_note(id: &str, title: &str, content: &str, tags: &[&str], links: &[&str]) -> Note {
        Note {
            id: id.to_string(),
            title: title.to_string(),
            content: content.to_string(),
            relative_path: format!("{}.md", id),
            aliases: Vec::new(),
            status: NoteStatus::Draft,
            tags: tags.iter().map(|tag| tag.to_string()).collect(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            schema_version: crate::models::note::CURRENT_NOTE_SCHEMA_VERSION,
            migration_source: None,
            parsed_links: links
                .iter()
                .map(|link| ParsedLink {
                    target_title: (*link).to_string(),
                    target_path: None,
                    relation: RelationType::Related,
                })
                .collect(),
            properties: HashMap::new(),
            ..Default::default()
        }
    }

    #[test]
    fn a_profile_has_no_words_from_the_canvas_markers() {
        let content = crate::services::canvas_block::wrap("How long should bread proof?");
        let profile = build_profile(
            &make_note("c", "Canvas", &content, &[], &[]),
            &HashMap::new(),
        );
        assert_eq!(profile.summary, "How long should bread proof?");
        assert!(!profile.term_vector.contains_key("grafyn"));
    }

    #[test]
    fn note_record_and_queue_writes_are_atomic_with_no_tmp_litter() {
        let dir = tempfile::tempdir().expect("temp dir should be created");
        let mut service = LinkDiscoveryService::new(dir.path().to_path_buf());

        let note = make_note(
            "atomic-note",
            "Atomic Adoption",
            "Content about atomic writes.",
            &["adoption"],
            &[],
        );
        service.sync_note(&note);

        let record_file = service.notes_dir.join("atomic-note.json");
        let persisted =
            std::fs::read_to_string(&record_file).expect("note record file should exist");
        assert!(persisted.contains("atomic-note"));
        crate::services::atomic_io::assert_no_tmp_siblings(&service.notes_dir);

        let queue = std::fs::read_to_string(&service.queue_path).expect("queue.json should exist");
        assert!(queue.contains("atomic-note"));
        crate::services::atomic_io::assert_no_tmp_siblings(
            service.queue_path.parent().expect("queue parent dir"),
        );
    }

    #[test]
    fn build_profile_extracts_summary_terms_and_links() {
        let note = make_note(
            "n1",
            "Machine Learning",
            "## TL;DR\nMachine learning finds structure in data.\n\nMore details.",
            &["ai", "ml"],
            &["Deep Learning"],
        );
        let title_to_id = HashMap::from([
            ("machine learning".to_string(), "n1".to_string()),
            ("deep learning".to_string(), "n2".to_string()),
        ]);

        let profile = build_profile(&note, &title_to_id);

        assert_eq!(profile.note_id, "n1");
        assert!(profile.summary.contains("Machine learning"));
        assert!(profile.term_vector.contains_key("machine"));
        assert_eq!(profile.existing_link_ids, vec!["n2".to_string()]);
    }

    #[test]
    fn rank_local_candidates_prefers_stronger_signals() {
        let ranked = rank_local_candidates(
            vec![
                LocalCandidateSignals {
                    target_id: "a".to_string(),
                    target_title: "A".to_string(),
                    note_score: 0.8,
                    chunk_score: 0.7,
                    tag_overlap: 2,
                    tag_overlap_ratio: 0.8,
                    key_term_cosine: 0.7,
                    graph_proximity: 0.2,
                },
                LocalCandidateSignals {
                    target_id: "b".to_string(),
                    target_title: "B".to_string(),
                    note_score: 0.4,
                    chunk_score: 0.1,
                    key_term_cosine: 0.1,
                    ..Default::default()
                },
            ],
            10,
        );

        assert_eq!(ranked[0].candidate.target_id, "a");
        assert!(ranked[0].candidate.confidence > ranked[1].candidate.confidence);
    }

    #[test]
    fn exploratory_sampling_is_deterministic() {
        let source = LinkDiscoveryProfile {
            note_id: "source".to_string(),
            title: "Source".to_string(),
            tags: vec!["ai".to_string()],
            is_topic_hub: false,
            summary: "About machine learning".to_string(),
            key_terms: vec!["machine learning".to_string()],
            term_vector: HashMap::from([
                ("machine".to_string(), 1.0),
                ("learning".to_string(), 1.0),
            ]),
            existing_link_ids: Vec::new(),
            content_hash: "123".to_string(),
            updated_at: Utc::now(),
        };
        let candidates = stored([
            LinkDiscoveryProfile {
                note_id: "a".to_string(),
                title: "A".to_string(),
                tags: vec!["ai".to_string()],
                is_topic_hub: false,
                summary: "Machine learning systems".to_string(),
                key_terms: vec!["machine learning".to_string()],
                term_vector: HashMap::from([("machine".to_string(), 1.0)]),
                existing_link_ids: Vec::new(),
                content_hash: "a".to_string(),
                updated_at: Utc::now(),
            },
            LinkDiscoveryProfile {
                note_id: "b".to_string(),
                title: "B".to_string(),
                tags: vec!["research".to_string()],
                is_topic_hub: false,
                summary: "Model evaluation".to_string(),
                key_terms: vec!["model evaluation".to_string()],
                term_vector: HashMap::from([("model".to_string(), 1.0)]),
                existing_link_ids: vec!["n9".to_string()],
                content_hash: "b".to_string(),
                updated_at: Utc::now(),
            },
        ]);

        let first = sample_exploratory_candidates(&source, &candidates, &HashSet::new(), 2);
        let second = sample_exploratory_candidates(&source, &candidates, &HashSet::new(), 2);

        assert_eq!(
            first
                .iter()
                .map(|candidate| candidate.candidate.target_id.clone())
                .collect::<Vec<_>>(),
            second
                .iter()
                .map(|candidate| candidate.candidate.target_id.clone())
                .collect::<Vec<_>>()
        );
    }

    fn profile(id: &str, tags: &[&str], vector: &[(&str, f64)]) -> LinkDiscoveryProfile {
        LinkDiscoveryProfile {
            note_id: id.to_string(),
            title: id.to_string(),
            tags: tags.iter().map(|tag| tag.to_string()).collect(),
            term_vector: vector
                .iter()
                .map(|(term, weight)| (term.to_string(), *weight))
                .collect(),
            content_hash: id.to_string(),
            ..Default::default()
        }
    }

    fn stored(
        profiles: impl IntoIterator<Item = LinkDiscoveryProfile>,
    ) -> HashMap<String, StoredDiscoveryNote> {
        profiles
            .into_iter()
            .map(|profile| {
                let id = profile.note_id.clone();
                let record = StoredDiscoveryNote {
                    profile,
                    ..Default::default()
                };
                (id, record)
            })
            .collect()
    }

    fn candidate(target_id: &str) -> ZettelLinkCandidate {
        ZettelLinkCandidate {
            target_id: target_id.to_string(),
            target_title: target_id.to_string(),
            link_type: "related".to_string(),
            confidence: 0.5,
            reason: String::new(),
        }
    }

    /// Three unlinked notes, bootstrapped into a fresh service.
    fn three_notes(dir: &std::path::Path) -> (LinkDiscoveryService, Vec<Note>) {
        let notes = ["a", "b", "c"].map(|id| make_note(id, id, "Body text", &[], &[]));
        let mut service = LinkDiscoveryService::new(dir.to_path_buf());
        service.bootstrap(&notes);
        (service, notes.to_vec())
    }

    fn run_job(service: &mut LinkDiscoveryService, links: &[&str]) -> Option<String> {
        let job = service.next_background_job(&UserSettings::default())?;
        let snapshot = service.snapshot_for_note(&job.note_id)?;
        let links = links.iter().map(|id| candidate(id)).collect::<Vec<_>>();
        service.store_discovery_result(&snapshot, links.clone(), links);
        service.complete_background_job(&job.note_id);
        Some(job.note_id)
    }

    fn suggested(service: &LinkDiscoveryService, note_id: &str) -> Vec<String> {
        let record = &service.stored_notes[note_id];
        record
            .links
            .iter()
            .chain(&record.exploratory_links)
            .map(|link| link.target_id.clone())
            .collect()
    }

    #[test]
    fn exploratory_requires_a_signal_and_ranks_by_it() {
        let source = profile("source", &["ai"], &[("rust", 1.0)]);
        let candidates = stored([
            profile("unrelated", &["cooking"], &[("soup", 1.0)]),
            profile("tagged", &["ai"], &[("soup", 1.0)]),
            profile("similar", &[], &[("rust", 1.0)]),
        ]);

        let ranked = sample_exploratory_candidates(&source, &candidates, &HashSet::new(), 8);

        let ids = ranked
            .iter()
            .map(|ranked| ranked.candidate.target_id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(ids, ["similar", "tagged"]);
    }

    #[test]
    fn a_search_hit_alone_is_not_a_local_candidate() {
        let source = profile("source", &[], &[("rust", 1.0)]);
        let profiles = stored([
            profile("unrelated", &[], &[("soup", 1.0)]),
            profile("similar", &[], &[("rust", 1.0)]),
        ]);
        let hits = ["unrelated", "similar"].map(|id| RetrievalResult {
            note: (&make_note(id, id, "", &[], &[])).into(),
            score: 1.0,
            snippet: String::new(),
            relevance_reasons: Vec::new(),
        });

        let ranked = build_local_ranked_candidates(
            &source,
            &HashSet::new(),
            &profiles,
            &hits,
            &[],
            &HashMap::new(),
            &HashMap::new(),
        );

        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].candidate.target_id, "similar");
    }

    #[test]
    fn worker_goes_idle_once_every_unchanged_note_is_cached() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (mut service, notes) = three_notes(dir.path());
        for _ in 0..3 {
            assert!(run_job(&mut service, &[]).is_some());
        }

        service.bootstrap(&notes);

        assert_eq!(run_job(&mut service, &[]), None);
    }

    #[test]
    fn removing_a_note_removes_it_from_other_suggestions() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (mut service, notes) = three_notes(dir.path());
        let owner = run_job(&mut service, &["a", "b", "c"]).expect("job");
        let removed = ["a", "b", "c"].into_iter().find(|id| *id != owner).unwrap();

        service.remove_note(removed);

        assert!(!suggested(&service, &owner).contains(&removed.to_string()));
        let mut reloaded = LinkDiscoveryService::new(dir.path().to_path_buf());
        reloaded.bootstrap(&notes);
        assert_eq!(suggested(&reloaded, &owner).len(), 4);
    }

    #[test]
    fn dismissals_survive_a_switch_to_another_vault_but_not_a_deletion() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (mut service, notes) = three_notes(dir.path());
        while run_job(&mut service, &["a", "b", "c"]).is_some() {}
        service.dismiss_suggestion("a", "b");

        let other_vault = [make_note("z", "z", "Body text", &[], &[])];
        service.bootstrap(&other_vault);
        let listed = service.list_queue_entries(Some("all"), 10);
        assert_eq!(listed.len(), 1, "{listed:?}");
        assert!(service.queue.iter().all(|queued| queued.note_id == "z"));

        service.bootstrap(&notes[..2]);
        assert!(service.stored_notes["a"].dismissed_target_ids.contains("b"));
        assert_eq!(
            suggested(&service, "a"),
            ["a", "a"],
            "c is not in the vault"
        );

        service.remove_note("a");
        service.bootstrap(&notes);
        assert!(service.stored_notes["a"].dismissed_target_ids.is_empty());
    }

    #[test]
    fn a_note_deleted_during_its_job_is_not_requeued() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (mut service, _notes) = three_notes(dir.path());
        let job = service
            .next_background_job(&UserSettings::default())
            .expect("job");

        service.remove_note(&job.note_id);
        service.complete_background_job(&job.note_id);

        assert!(service.queue.iter().all(|q| q.note_id != job.note_id));
    }

    #[test]
    fn a_note_edited_during_its_job_stays_stale_and_queued() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (mut service, _notes) = three_notes(dir.path());
        let job = service
            .next_background_job(&UserSettings::default())
            .expect("job");
        let snapshot = service.snapshot_for_note(&job.note_id).expect("snapshot");

        service.sync_note(&make_note(&job.note_id, &job.note_id, "Edited", &[], &[]));
        service.store_discovery_result(&snapshot, vec![candidate("b")], Vec::new());
        service.complete_background_job(&job.note_id);

        assert!(service.stored_notes[&job.note_id].is_stale);
        assert!(suggested(&service, &job.note_id).is_empty());
        assert!(service.queue.iter().any(|q| q.note_id == job.note_id));
    }

    #[test]
    fn a_target_dismissed_during_the_job_is_not_stored() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (mut service, _notes) = three_notes(dir.path());
        let snapshot = service.snapshot_for_note("a").expect("snapshot");
        service.dismiss_suggestion("a", "b");

        let links = vec![candidate("b"), candidate("c")];
        service.store_discovery_result(&snapshot, links.clone(), links);

        assert_eq!(suggested(&service, "a"), ["c", "c"]);
    }

    #[test]
    fn suggestions_cached_by_the_old_ranking_are_dropped_once() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (mut service, notes) = three_notes(dir.path());
        for _ in 0..3 {
            run_job(&mut service, &["a", "b", "c"]);
        }
        service.dismiss_suggestion("a", "b");
        // A record as the previous version wrote it.
        let path = service.note_file_path("a");
        let mut old: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        old.as_object_mut().unwrap().remove("ranking_version");
        std::fs::write(&path, old.to_string()).unwrap();

        let mut service = LinkDiscoveryService::new(dir.path().to_path_buf());
        service.bootstrap(&notes);
        assert!(suggested(&service, "a").is_empty());
        assert!(!suggested(&service, "b").is_empty());
        assert!(service.stored_notes["a"].dismissed_target_ids.contains("b"));

        assert_eq!(run_job(&mut service, &["c"]).as_deref(), Some("a"));
        let mut service = LinkDiscoveryService::new(dir.path().to_path_buf());
        service.bootstrap(&notes);
        assert_eq!(suggested(&service, "a"), ["c", "c"]);
        assert_eq!(run_job(&mut service, &[]), None);
    }

    #[test]
    fn cjk_profiles_of_the_old_splitter_are_rebuilt_once_and_english_ones_kept() {
        let dir = tempfile::tempdir().expect("temp dir");
        let notes = [
            make_note(
                "zh",
                "京都旅行预算",
                "京都旅行预算是三千元，酒店预订五天。",
                &["trip"],
                &[],
            ),
            make_note(
                "en",
                "Travel budget",
                "The hotel is booked for five days.",
                &["trip"],
                &[],
            ),
        ];
        LinkDiscoveryService::new(dir.path().to_path_buf()).bootstrap(&notes);
        // Records as the previous version wrote them.
        for note in &notes {
            let service = LinkDiscoveryService::new(dir.path().to_path_buf());
            let mut record = service.record(&note.id).unwrap();
            let hashed = format!("{}\n{}\n{}", note.title, note.content, note.tags.join(","));
            record.profile.content_hash = stable_hash_string(&hashed);
            record.profile.term_vector = HashMap::from([("old".to_string(), 1.0)]);
            write_atomic(
                &service.note_file_path(&note.id),
                &serde_json::to_vec(&record).unwrap(),
            )
            .unwrap();
        }

        let mut service = LinkDiscoveryService::new(dir.path().to_path_buf());
        BUILD_PROFILE_CALLS.with(|calls| calls.set(0));
        service.bootstrap(&notes);
        assert!(service.stored_notes["zh"]
            .profile
            .term_vector
            .contains_key("预算"));
        assert!(service.stored_notes["en"]
            .profile
            .term_vector
            .contains_key("old"));
        LinkDiscoveryService::new(dir.path().to_path_buf()).bootstrap(&notes);
        assert_eq!(BUILD_PROFILE_CALLS.with(|calls| calls.get()), 1);
    }

    #[test]
    fn queue_prioritizes_dirty_before_stale() {
        let temp_dir = tempfile::tempdir().expect("temp dir");
        let mut service = LinkDiscoveryService::new(temp_dir.path().to_path_buf());
        service.enqueue("note-b".to_string(), QueuePriority::Stale);
        service.enqueue("note-a".to_string(), QueuePriority::Dirty);

        let job = service
            .next_background_job(&UserSettings::default())
            .expect("job should exist");

        assert_eq!(job.note_id, "note-a");
        assert_eq!(job.priority, "dirty");
    }

    #[test]
    fn content_change_keeps_dismissals_and_marks_stale() {
        let temp_dir = tempfile::tempdir().expect("temp dir");
        let mut service = LinkDiscoveryService::new(temp_dir.path().to_path_buf());
        let note = make_note("n1", "Source", "Initial content", &["ai"], &[]);
        service.bootstrap(std::slice::from_ref(&note));
        service.dismiss_suggestion("n1", "target-1");

        let updated = make_note("n1", "Source", "Updated content", &["ai"], &[]);
        service.sync_note(&updated);

        let snapshot = service.snapshot_for_note("n1").expect("snapshot");
        assert!(snapshot.dismissed_target_ids.contains("target-1"));
        service.bootstrap(&[make_note("n1", "Source", "Third content", &["ai"], &[])]);
        let snapshot = service.snapshot_for_note("n1").expect("snapshot");
        assert!(snapshot.dismissed_target_ids.contains("target-1"));
        assert!(service.stored_notes.get("n1").expect("record").is_stale);
    }

    #[test]
    fn synthetic_bootstrap_handles_large_note_sets() {
        let temp_dir = tempfile::tempdir().expect("temp dir");
        let mut service = LinkDiscoveryService::new(temp_dir.path().to_path_buf());
        let notes = (0..1000)
            .map(|index| {
                make_note(
                    &format!("note-{index}"),
                    &format!("Synthetic Note {index}"),
                    &format!(
                        "Synthetic body {index}. Machine learning topic {}.",
                        index % 25
                    ),
                    &[if index % 2 == 0 { "ai" } else { "research" }],
                    &[],
                )
            })
            .collect::<Vec<_>>();

        service.bootstrap(&notes);

        assert_eq!(service.stored_notes.len(), 1000);
        assert!(!service.queue.is_empty());
    }

    #[test]
    fn bootstrap_skips_profile_and_write_for_unchanged_notes() {
        let temp_dir = tempfile::tempdir().expect("temp dir");
        let mut service = LinkDiscoveryService::new(temp_dir.path().to_path_buf());
        let mut notes = (0..200)
            .map(|index| {
                let target = format!("Note {}", (index + 1) % 200);
                make_note(
                    &format!("note-{index}"),
                    &format!("Note {index}"),
                    &format!("Body {index} about Machine Learning and Rust."),
                    &["ai"],
                    &[target.as_str()],
                )
            })
            .collect::<Vec<_>>();
        service.bootstrap(&notes);

        notes[7].content = "Edited body".to_string();
        BUILD_PROFILE_CALLS.with(|calls| calls.set(0));
        RECORD_WRITES.with(|writes| writes.set(0));
        service.bootstrap(&notes);

        assert_eq!(BUILD_PROFILE_CALLS.with(|calls| calls.get()), 1);
        assert_eq!(RECORD_WRITES.with(|writes| writes.get()), 1);
        assert_eq!(
            service.stored_notes["note-7"].profile.summary,
            "Edited body"
        );
        // Reused profiles keep their text-derived fields.
        assert!(!service.stored_notes["note-8"].profile.key_terms.is_empty());
    }
}
