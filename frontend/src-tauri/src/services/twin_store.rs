use crate::models::twin::{
    CorpusExportSummary, ExportBundle, ExportFileSummary, PromotionState, RecordOrigin,
    SessionTrace, TraceEvent, TraceEventType, TwinExportRequest, TwinRoutingMode, UserRecord,
    UserRecordCreate, UserRecordUpdate,
};
use crate::models::note::{Note, NoteStatus};
use anyhow::{Context, Result};
use chrono::Utc;
use serde::Serialize;
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

const DEFAULT_EVAL_PERCENTAGE: u8 = 10;
const DEFAULT_HOLDOUT_PERCENTAGE: u8 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExportSplit {
    Train,
    Eval,
    Holdout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoteCorpusDomain {
    SelfModel,
    Knowledge,
}

impl NoteCorpusDomain {
    fn as_str(self) -> &'static str {
        match self {
            NoteCorpusDomain::SelfModel => "self",
            NoteCorpusDomain::Knowledge => "knowledge",
        }
    }
}

#[derive(Debug)]
struct ExportableNote<'a> {
    note: &'a Note,
    domain: NoteCorpusDomain,
    routing_source: &'static str,
}

#[derive(Debug)]
pub struct TwinStore {
    root_path: PathBuf,
    traces_path: PathBuf,
    records_path: PathBuf,
    exports_path: PathBuf,
    trace_cache: HashMap<String, SessionTrace>,
    record_cache: HashMap<String, UserRecord>,
    records_cache_ready: bool,
}

impl TwinStore {
    pub fn new(root_path: PathBuf) -> Self {
        let traces_path = root_path.join("traces");
        let records_path = root_path.join("records");
        let exports_path = root_path.join("exports");

        std::fs::create_dir_all(&traces_path).ok();
        std::fs::create_dir_all(&records_path).ok();
        std::fs::create_dir_all(&exports_path).ok();

        Self {
            root_path,
            traces_path,
            records_path,
            exports_path,
            trace_cache: HashMap::new(),
            record_cache: HashMap::new(),
            records_cache_ready: false,
        }
    }

    pub fn append_trace_event(
        &mut self,
        session_id: &str,
        event_type: TraceEventType,
        payload: serde_json::Value,
    ) -> Result<TraceEvent> {
        Self::validate_file_id(session_id)?;
        let now = Utc::now();
        let event = TraceEvent {
            id: uuid::Uuid::new_v4().to_string(),
            event_type,
            created_at: now,
            payload,
        };

        let trace = self.get_or_create_trace_mut(session_id)?;
        trace.updated_at = now;
        trace.events.push(event.clone());
        let trace = trace.clone();
        self.write_trace_file(&trace)?;

        Ok(event)
    }

    pub fn get_session_trace(&mut self, session_id: &str) -> Result<SessionTrace> {
        Self::validate_file_id(session_id)?;
        if let Some(trace) = self.trace_cache.get(session_id) {
            return Ok(trace.clone());
        }

        let path = self.trace_file_path(session_id);
        if !path.exists() {
            let trace = SessionTrace::new(session_id);
            self.trace_cache
                .insert(session_id.to_string(), trace.clone());
            return Ok(trace);
        }

        let trace = self.read_trace_file(&path)?;
        self.trace_cache
            .insert(session_id.to_string(), trace.clone());
        Ok(trace)
    }

    pub fn list_user_records(&mut self) -> Result<Vec<UserRecord>> {
        self.ensure_record_cache()?;
        let mut records: Vec<UserRecord> = self.record_cache.values().cloned().collect();
        records.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        Ok(records)
    }

    pub fn get_user_record(&mut self, id: &str) -> Result<UserRecord> {
        Self::validate_file_id(id)?;
        if let Some(record) = self.record_cache.get(id) {
            return Ok(record.clone());
        }

        let path = self.record_file_path(id);
        let record = self.read_record_file(&path)?;
        self.record_cache.insert(id.to_string(), record.clone());
        Ok(record)
    }

    pub fn create_user_record(&mut self, create: UserRecordCreate) -> Result<UserRecord> {
        self.ensure_record_cache()?;

        let now = Utc::now();
        let promotion_state = create
            .promotion_state
            .unwrap_or_else(|| PromotionState::default_for_origin(&create.origin));

        let record = UserRecord {
            id: uuid::Uuid::new_v4().to_string(),
            kind: create.kind,
            content: create.content,
            evidence_refs: create.evidence_refs,
            confidence: create.confidence.clamp(0.0, 1.0),
            origin: create.origin,
            promotion_state,
            created_at: now,
            updated_at: now,
            valid_from: create.valid_from,
            valid_until: create.valid_until,
            links: create.links,
            metadata: create.metadata,
        };

        self.record_cache
            .insert(record.id.clone(), record.clone());
        self.write_record_file(&record)?;

        Ok(record)
    }

    pub fn update_user_record(&mut self, id: &str, update: UserRecordUpdate) -> Result<UserRecord> {
        self.ensure_record_cache()?;
        let mut record = self.get_user_record(id)?;

        if let Some(content) = update.content {
            record.content = content;
        }
        if let Some(confidence) = update.confidence {
            record.confidence = confidence.clamp(0.0, 1.0);
        }
        if let Some(promotion_state) = update.promotion_state {
            record.promotion_state = promotion_state;
        }
        if let Some(valid_from) = update.valid_from {
            record.valid_from = Some(valid_from);
        }
        if let Some(valid_until) = update.valid_until {
            record.valid_until = Some(valid_until);
        }
        if let Some(links) = update.links {
            record.links = links;
        }
        if let Some(metadata) = update.metadata {
            record.metadata = metadata;
        }

        record.updated_at = Utc::now();
        self.record_cache
            .insert(record.id.clone(), record.clone());
        self.write_record_file(&record)?;

        Ok(record)
    }

    pub fn export_note_bundle(
        &mut self,
        notes: &[Note],
        request: TwinExportRequest,
    ) -> Result<ExportBundle> {
        let eval_percentage = request
            .eval_percentage
            .unwrap_or(DEFAULT_EVAL_PERCENTAGE);
        let holdout_percentage = request
            .holdout_percentage
            .unwrap_or(DEFAULT_HOLDOUT_PERCENTAGE);
        let routing_mode = request.routing_mode.unwrap_or_default();

        if eval_percentage + holdout_percentage >= 100 {
            anyhow::bail!("Eval and holdout percentages must total less than 100");
        }

        let bundle_name = request
            .bundle_name
            .as_deref()
            .unwrap_or("latest")
            .trim();
        if bundle_name.is_empty() {
            anyhow::bail!("Bundle name cannot be empty");
        }
        Self::validate_file_id(bundle_name)?;

        let output_dir = self.exports_path.join(bundle_name);
        std::fs::create_dir_all(&output_dir)
            .with_context(|| format!("Failed to create export directory: {}", output_dir.display()))?;

        let self_train_path = output_dir.join("self_train.jsonl");
        let self_eval_path = output_dir.join("self_eval.jsonl");
        let self_holdout_path = output_dir.join("self_holdout.jsonl");
        let knowledge_train_path = output_dir.join("knowledge_train.jsonl");
        let knowledge_eval_path = output_dir.join("knowledge_eval.jsonl");
        let knowledge_holdout_path = output_dir.join("knowledge_holdout.jsonl");
        let evidence_path = output_dir.join("evidence_traces.jsonl");
        let manifest_path = output_dir.join("manifest.json");

        let mut sorted_notes: Vec<&Note> = notes.iter().collect();
        sorted_notes.sort_by(|a, b| a.id.cmp(&b.id));

        let mut self_train_lines = Vec::new();
        let mut self_eval_lines = Vec::new();
        let mut self_holdout_lines = Vec::new();
        let mut knowledge_train_lines = Vec::new();
        let mut knowledge_eval_lines = Vec::new();
        let mut knowledge_holdout_lines = Vec::new();
        let mut self_included = Vec::new();
        let mut knowledge_included = Vec::new();
        let mut skipped_notes = Vec::new();
        let mut skipped_counts = HashMap::new();

        for note in sorted_notes {
            match Self::classify_exportable_note(note, routing_mode) {
                Ok(exportable) => {
                    let line =
                        serde_json::to_string(&Self::note_to_export_value(exportable.note, exportable.domain, exportable.routing_source))?;
                    let split = Self::split_for_key(&exportable.note.id, eval_percentage, holdout_percentage);
                    let manifest_entry = serde_json::json!({
                        "id": exportable.note.id,
                        "title": exportable.note.title,
                        "routing_source": exportable.routing_source,
                    });

                    match exportable.domain {
                        NoteCorpusDomain::SelfModel => {
                            self_included.push(manifest_entry);
                            match split {
                                ExportSplit::Train => self_train_lines.push(line),
                                ExportSplit::Eval => self_eval_lines.push(line),
                                ExportSplit::Holdout => self_holdout_lines.push(line),
                            }
                        }
                        NoteCorpusDomain::Knowledge => {
                            knowledge_included.push(manifest_entry);
                            match split {
                                ExportSplit::Train => knowledge_train_lines.push(line),
                                ExportSplit::Eval => knowledge_eval_lines.push(line),
                                ExportSplit::Holdout => knowledge_holdout_lines.push(line),
                            }
                        }
                    }
                }
                Err(reason) => {
                    Self::increment_skipped_count(&mut skipped_counts, &reason);
                    skipped_notes.push(serde_json::json!({
                        "id": note.id,
                        "title": note.title,
                        "reason": reason,
                    }));
                }
            }
        }

        let traces = self.list_session_traces()?;
        let evidence_lines = traces
            .iter()
            .map(serde_json::to_string)
            .collect::<std::result::Result<Vec<_>, _>>()?;

        self.write_jsonl_file(&self_train_path, &self_train_lines)?;
        self.write_jsonl_file(&self_eval_path, &self_eval_lines)?;
        self.write_jsonl_file(&self_holdout_path, &self_holdout_lines)?;
        self.write_jsonl_file(&knowledge_train_path, &knowledge_train_lines)?;
        self.write_jsonl_file(&knowledge_eval_path, &knowledge_eval_lines)?;
        self.write_jsonl_file(&knowledge_holdout_path, &knowledge_holdout_lines)?;
        self.write_jsonl_file(&evidence_path, &evidence_lines)?;

        let manifest = serde_json::json!({
            "generated_at": Utc::now(),
            "root_path": self.root_path.display().to_string(),
            "eval_percentage": eval_percentage,
            "holdout_percentage": holdout_percentage,
            "routing_mode": routing_mode,
            "included_notes": {
                "self": self_included,
                "knowledge": knowledge_included,
            },
            "skipped_notes": skipped_notes,
            "skipped_counts": skipped_counts,
            "evidence_summary": {
                "count": traces.len(),
                "session_ids": traces.iter().map(|trace| trace.session_id.clone()).collect::<Vec<_>>(),
            },
        });
        self.write_pretty_json(&manifest_path, &manifest)?;

        Ok(ExportBundle {
            output_dir: output_dir.display().to_string(),
            self_corpus: CorpusExportSummary {
                train: ExportFileSummary {
                    path: self_train_path.display().to_string(),
                    count: self_train_lines.len(),
                },
                eval: ExportFileSummary {
                    path: self_eval_path.display().to_string(),
                    count: self_eval_lines.len(),
                },
                holdout: ExportFileSummary {
                    path: self_holdout_path.display().to_string(),
                    count: self_holdout_lines.len(),
                },
                included_notes: self_train_lines.len() + self_eval_lines.len() + self_holdout_lines.len(),
            },
            knowledge_corpus: CorpusExportSummary {
                train: ExportFileSummary {
                    path: knowledge_train_path.display().to_string(),
                    count: knowledge_train_lines.len(),
                },
                eval: ExportFileSummary {
                    path: knowledge_eval_path.display().to_string(),
                    count: knowledge_eval_lines.len(),
                },
                holdout: ExportFileSummary {
                    path: knowledge_holdout_path.display().to_string(),
                    count: knowledge_holdout_lines.len(),
                },
                included_notes: knowledge_train_lines.len()
                    + knowledge_eval_lines.len()
                    + knowledge_holdout_lines.len(),
            },
            evidence: ExportFileSummary {
                path: evidence_path.display().to_string(),
                count: evidence_lines.len(),
            },
            manifest_path: manifest_path.display().to_string(),
            skipped_counts,
        })
    }

    fn get_or_create_trace_mut(&mut self, session_id: &str) -> Result<&mut SessionTrace> {
        if !self.trace_cache.contains_key(session_id) {
            let path = self.trace_file_path(session_id);
            let trace = if path.exists() {
                self.read_trace_file(&path)?
            } else {
                SessionTrace::new(session_id)
            };
            self.trace_cache.insert(session_id.to_string(), trace);
        }

        Ok(self.trace_cache.get_mut(session_id).expect("trace inserted"))
    }

    fn ensure_record_cache(&mut self) -> Result<()> {
        if self.records_cache_ready {
            return Ok(());
        }

        for entry in WalkDir::new(&self.records_path)
            .min_depth(1)
            .max_depth(1)
            .into_iter()
            .filter_map(|entry| entry.ok())
        {
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "json") {
                let record = self.read_record_file(path)?;
                self.record_cache.insert(record.id.clone(), record);
            }
        }

        self.records_cache_ready = true;
        Ok(())
    }

    pub fn list_session_traces(&mut self) -> Result<Vec<SessionTrace>> {
        let mut traces = Vec::new();

        for entry in WalkDir::new(&self.traces_path)
            .min_depth(1)
            .max_depth(1)
            .into_iter()
            .filter_map(|entry| entry.ok())
        {
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "json") {
                let trace = self.read_trace_file(path)?;
                self.trace_cache
                    .insert(trace.session_id.clone(), trace.clone());
                traces.push(trace);
            }
        }

        traces.sort_by(|a, b| a.session_id.cmp(&b.session_id));
        Ok(traces)
    }

    fn classify_exportable_note<'a>(
        note: &'a Note,
        routing_mode: TwinRoutingMode,
    ) -> std::result::Result<ExportableNote<'a>, String> {
        if note.status != NoteStatus::Canonical {
            return Err("not_canonical".to_string());
        }

        if !note.title.starts_with("Atomic:") {
            return Err("not_atomic".to_string());
        }

        if let Some(explicit_domain) =
            Self::parse_twin_domain(note).map_err(|error| error.to_string())?
        {
            return Ok(ExportableNote {
                note,
                domain: explicit_domain,
                routing_source: "frontmatter",
            });
        }

        match routing_mode {
            TwinRoutingMode::Frontmatter => Err("missing_twin_domain".to_string()),
            TwinRoutingMode::Heuristic => {
                let Some(domain) = Self::classify_heuristically(note) else {
                    return Err("heuristic_unclassified".to_string());
                };
                Ok(ExportableNote {
                    note,
                    domain,
                    routing_source: "heuristic",
                })
            }
        }
    }

    fn parse_twin_domain(note: &Note) -> Result<Option<NoteCorpusDomain>> {
        let Some(raw_domain) = note
            .properties
            .get("twin_domain")
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            return Ok(None);
        };

        let domain = match raw_domain.to_ascii_lowercase().as_str() {
            "self" | "self_model" => NoteCorpusDomain::SelfModel,
            "knowledge" => NoteCorpusDomain::Knowledge,
            _ => anyhow::bail!("invalid_twin_domain"),
        };

        Ok(Some(domain))
    }

    fn classify_heuristically(note: &Note) -> Option<NoteCorpusDomain> {
        let title = note.title.to_ascii_lowercase();
        let tags = note
            .tags
            .iter()
            .map(|tag| tag.to_ascii_lowercase())
            .collect::<Vec<_>>();
        let body = note.content.to_ascii_lowercase();
        let combined = format!("{} {} {}", title, tags.join(" "), body);
        let self_markers = [
            "i prefer",
            "i value",
            "i believe",
            "i tend to",
            "my preference",
            "my preferences",
            "my reasoning",
            "my workflow",
            "my style",
            "for me",
            "self-model",
            "personal preference",
        ];
        let self_tags = [
            "self",
            "preference",
            "preferences",
            "belief",
            "beliefs",
            "values",
            "reasoning",
            "workflow",
            "communication",
            "traits",
            "identity",
        ];

        if self_markers.iter().any(|marker| combined.contains(marker))
            || tags.iter().any(|tag| self_tags.iter().any(|prefix| tag.starts_with(prefix)))
        {
            return Some(NoteCorpusDomain::SelfModel);
        }

        if note.content.trim().is_empty() && note.tags.is_empty() {
            return None;
        }

        Some(NoteCorpusDomain::Knowledge)
    }

    fn split_for_key(key: &str, eval_percentage: u8, holdout_percentage: u8) -> ExportSplit {
        let bucket = Self::stable_bucket(key);

        if bucket < holdout_percentage {
            ExportSplit::Holdout
        } else if bucket < holdout_percentage + eval_percentage {
            ExportSplit::Eval
        } else {
            ExportSplit::Train
        }
    }

    fn stable_bucket(key: &str) -> u8 {
        let mut hasher = DefaultHasher::new();
        key.hash(&mut hasher);
        (hasher.finish() % 100) as u8
    }

    fn note_to_export_value(
        note: &Note,
        domain: NoteCorpusDomain,
        routing_source: &str,
    ) -> serde_json::Value {
        serde_json::json!({
            "id": note.id,
            "title": note.title,
            "content": note.content,
            "status": note.status,
            "tags": note.tags,
            "properties": note.properties,
            "created_at": note.created_at,
            "updated_at": note.updated_at,
            "twin_domain": domain.as_str(),
            "routing_source": routing_source,
        })
    }

    fn increment_skipped_count(counts: &mut HashMap<String, usize>, reason: &str) {
        *counts.entry(reason.to_string()).or_insert(0) += 1;
    }

    fn trace_file_path(&self, session_id: &str) -> PathBuf {
        self.traces_path.join(format!("{}.json", session_id))
    }

    fn record_file_path(&self, record_id: &str) -> PathBuf {
        self.records_path.join(format!("{}.json", record_id))
    }

    fn read_trace_file(&self, path: &Path) -> Result<SessionTrace> {
        let content = std::fs::read_to_string(path)
            .with_context(|| format!("Failed to read trace file: {}", path.display()))?;
        serde_json::from_str(&content)
            .with_context(|| format!("Failed to parse trace file: {}", path.display()))
    }

    fn read_record_file(&self, path: &Path) -> Result<UserRecord> {
        let content = std::fs::read_to_string(path)
            .with_context(|| format!("Failed to read record file: {}", path.display()))?;
        serde_json::from_str(&content)
            .with_context(|| format!("Failed to parse record file: {}", path.display()))
    }

    fn write_trace_file(&self, trace: &SessionTrace) -> Result<()> {
        let path = self.trace_file_path(&trace.session_id);
        self.write_pretty_json(&path, trace)
    }

    fn write_record_file(&self, record: &UserRecord) -> Result<()> {
        let path = self.record_file_path(&record.id);
        self.write_pretty_json(&path, record)
    }

    fn write_jsonl_file(&self, path: &Path, lines: &[String]) -> Result<()> {
        let mut content = lines.join("\n");
        if !content.is_empty() {
            content.push('\n');
        }
        std::fs::write(path, content)
            .with_context(|| format!("Failed to write JSONL file: {}", path.display()))
    }

    fn write_pretty_json<T: Serialize>(&self, path: &Path, value: &T) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("Failed to create directory: {}", parent.display()))?;
        }

        let content = serde_json::to_string_pretty(value)?;
        std::fs::write(path, content)
            .with_context(|| format!("Failed to write JSON file: {}", path.display()))
    }

    fn validate_file_id(id: &str) -> Result<()> {
        if id.is_empty() || id.contains('/') || id.contains('\\') || id.contains("..") {
            anyhow::bail!("Invalid file id: {}", id);
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::twin::{RecordLink, RecordLinkType, TwinRoutingMode, UserRecordKind};
    use tempfile::tempdir;

    fn build_note(
        id: &str,
        title: &str,
        status: NoteStatus,
        content: &str,
        tags: &[&str],
        properties: HashMap<String, serde_json::Value>,
    ) -> Note {
        let now = Utc::now();
        Note {
            id: id.to_string(),
            title: title.to_string(),
            content: content.to_string(),
            status,
            tags: tags.iter().map(|tag| tag.to_string()).collect(),
            created_at: now,
            updated_at: now,
            wikilinks: Vec::new(),
            parsed_links: Vec::new(),
            properties,
        }
    }

    #[test]
    fn frontmatter_routing_exports_canonical_atomic_notes_and_skips_the_rest() {
        let temp_dir = tempdir().expect("temp dir should be created");
        let mut store = TwinStore::new(temp_dir.path().to_path_buf());
        store
            .append_trace_event(
                "session-1",
                TraceEventType::PromptSubmitted,
                serde_json::json!({ "prompt": "hello" }),
            )
            .expect("trace event should append");

        let notes = vec![
            build_note(
                "atomic-self",
                "Atomic: Feedback Style",
                NoteStatus::Canonical,
                "I prefer direct, critical feedback.",
                &["preferences"],
                HashMap::from([(
                    "twin_domain".to_string(),
                    serde_json::Value::String("self".to_string()),
                )]),
            ),
            build_note(
                "atomic-knowledge",
                "Atomic: Retrieval Scoring",
                NoteStatus::Canonical,
                "BM25 is a ranking function used in information retrieval.",
                &["search"],
                HashMap::from([(
                    "twin_domain".to_string(),
                    serde_json::Value::String("knowledge".to_string()),
                )]),
            ),
            build_note(
                "canonical-container",
                "Project Overview",
                NoteStatus::Canonical,
                "Container note that still needs distillation.",
                &["overview"],
                HashMap::new(),
            ),
            build_note(
                "draft-atomic",
                "Atomic: Draft Preference",
                NoteStatus::Draft,
                "I prefer shorter names for internal utilities.",
                &["preferences"],
                HashMap::new(),
            ),
        ];

        let bundle = store
            .export_note_bundle(&notes, TwinExportRequest::default())
            .expect("note export should succeed");

        assert_eq!(bundle.self_corpus.included_notes, 1);
        assert_eq!(bundle.knowledge_corpus.included_notes, 1);
        assert_eq!(bundle.evidence.count, 1);
        assert_eq!(bundle.skipped_counts.get("not_atomic"), Some(&1));
        assert_eq!(bundle.skipped_counts.get("not_canonical"), Some(&1));
    }

    #[test]
    fn heuristic_routing_splits_self_and_knowledge_notes() {
        let temp_dir = tempdir().expect("temp dir should be created");
        let mut store = TwinStore::new(temp_dir.path().to_path_buf());

        let notes = vec![
            build_note(
                "heuristic-self",
                "Atomic: Writing Preferences",
                NoteStatus::Canonical,
                "I prefer blunt and precise writing when discussing strategy.",
                &["preferences"],
                HashMap::new(),
            ),
            build_note(
                "heuristic-knowledge",
                "Atomic: Vector Index",
                NoteStatus::Canonical,
                "A vector index accelerates nearest-neighbor search across embeddings.",
                &["retrieval"],
                HashMap::new(),
            ),
        ];

        let bundle = store
            .export_note_bundle(
                &notes,
                TwinExportRequest {
                    routing_mode: Some(TwinRoutingMode::Heuristic),
                    ..TwinExportRequest::default()
                },
            )
            .expect("heuristic export should succeed");

        assert_eq!(bundle.self_corpus.included_notes, 1);
        assert_eq!(bundle.knowledge_corpus.included_notes, 1);
        assert!(bundle.skipped_counts.is_empty());
    }

    #[test]
    fn invalid_twin_domain_is_skipped() {
        let temp_dir = tempdir().expect("temp dir should be created");
        let mut store = TwinStore::new(temp_dir.path().to_path_buf());

        let notes = vec![build_note(
            "bad-domain",
            "Atomic: Bad Domain",
            NoteStatus::Canonical,
            "This note has a bad routing property.",
            &["preferences"],
            HashMap::from([(
                "twin_domain".to_string(),
                serde_json::Value::String("mystery".to_string()),
            )]),
        )];

        let bundle = store
            .export_note_bundle(&notes, TwinExportRequest::default())
            .expect("export should succeed");

        assert_eq!(bundle.self_corpus.included_notes, 0);
        assert_eq!(bundle.knowledge_corpus.included_notes, 0);
        assert_eq!(bundle.skipped_counts.get("invalid_twin_domain"), Some(&1));
    }

    #[test]
    fn export_preserves_history_through_links_instead_of_overwriting() {
        let temp_dir = tempdir().expect("temp dir should be created");
        let mut store = TwinStore::new(temp_dir.path().to_path_buf());

        let old_record = store
            .create_user_record(UserRecordCreate {
                kind: UserRecordKind::Preference,
                content: "Preferred shorter answers earlier.".to_string(),
                origin: RecordOrigin::User,
                evidence_refs: Vec::new(),
                confidence: 0.7,
                promotion_state: Some(PromotionState::Endorsed),
                valid_from: None,
                valid_until: None,
                links: Vec::new(),
                metadata: HashMap::new(),
            })
            .expect("old record should be created");

        let new_record = store
            .create_user_record(UserRecordCreate {
                kind: UserRecordKind::Preference,
                content: "Now prefers blunt, longer answers when accuracy matters.".to_string(),
                origin: RecordOrigin::User,
                evidence_refs: Vec::new(),
                confidence: 0.9,
                promotion_state: Some(PromotionState::Endorsed),
                valid_from: None,
                valid_until: None,
                links: vec![RecordLink {
                    relation: RecordLinkType::Supersedes,
                    target_record_id: old_record.id.clone(),
                }],
                metadata: HashMap::new(),
            })
            .expect("new record should be created");

        let listed = store.list_user_records().expect("records should list");
        let old = listed
            .iter()
            .find(|record| record.id == old_record.id)
            .expect("old record should remain present");
        let new = listed
            .iter()
            .find(|record| record.id == new_record.id)
            .expect("new record should remain present");

        assert!(old.links.is_empty());
        assert_eq!(new.links.len(), 1);
        assert_eq!(new.links[0].target_record_id, old_record.id);
    }

    #[test]
    fn append_trace_event_creates_trace_file() {
        let temp_dir = tempdir().expect("temp dir should be created");
        let mut store = TwinStore::new(temp_dir.path().to_path_buf());

        let event = store
            .append_trace_event(
                "session-1",
                TraceEventType::PromptSubmitted,
                serde_json::json!({ "prompt": "hello" }),
            )
            .expect("trace event should append");

        let trace = store
            .get_session_trace("session-1")
            .expect("trace should load");

        assert_eq!(trace.events.len(), 1);
        assert_eq!(trace.events[0].id, event.id);
        assert_eq!(trace.events[0].event_type, TraceEventType::PromptSubmitted);
    }
}
