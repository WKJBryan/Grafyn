use super::shared::{load_or_quarantine, shared_terms};
use super::validity::other_copies;
use super::TwinStore;
#[cfg(test)]
use crate::models::twin::TwinExportRequest;
#[cfg(test)]
use crate::models::twin::{EvidenceRef, RecordOrigin, UserRecordKind};
use crate::models::twin::{
    PromotionState, ResolvedEvidenceRef, TwinContextRecord, TwinReviewRecord, UserRecord,
    UserRecordCreate, UserRecordUpdate, Validity, ValidityChange,
};
use anyhow::{Context, Result};
use chrono::Utc;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

const MAX_TWIN_CANDIDATE_CONTEXT_RECORDS: usize = 8;
const MAX_TWIN_APPROVED_CONTEXT_RECORDS: usize = 12;
const MAX_TWIN_APPROVED_FALLBACK_RECORDS: usize = 3;

/// Older versions wrote fixed sentences about the user from keyword rules over app events.
/// They quote nothing of the user's.
pub(super) fn is_fixed_sentence(record: &UserRecord) -> bool {
    record
        .metadata
        .get("inference_version")
        .and_then(Value::as_str)
        == Some("local-signal-v1")
}

/// The user made the last state change. This is the only trace of a Soften, which leaves the
/// record a plain Candidate.
pub(super) fn last_promotion_was_manual(record: &UserRecord) -> bool {
    record
        .metadata
        .get("promotion_history")
        .and_then(Value::as_array)
        .and_then(|history| history.last())
        .and_then(|entry| entry.get("automatic"))
        == Some(&Value::Bool(false))
}

fn append_promotion_history(
    metadata: &mut HashMap<String, Value>,
    from: &PromotionState,
    to: &PromotionState,
    rationale: Option<&str>,
) {
    let mut history = metadata
        .get("promotion_history")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    history.push(json!({
        "from": from,
        "to": to,
        "at": Utc::now(),
        "rationale": rationale,
        "automatic": false,
    }));
    metadata.insert("promotion_history".to_string(), Value::Array(history));
}

fn promotion_state_sort_key(state: &PromotionState) -> u8 {
    match state {
        PromotionState::Candidate => 0,
        PromotionState::Endorsed => 1,
        PromotionState::Rejected => 2,
        PromotionState::Private => 3,
        PromotionState::NoTrain => 4,
    }
}

fn twin_context_record(record: &UserRecord, source_label: &str) -> TwinContextRecord {
    TwinContextRecord {
        id: record.id.clone(),
        kind: record.kind.clone(),
        content: record.content.clone(),
        confidence: record.confidence,
        promotion_state: record.promotion_state.clone(),
        evidence_count: record.evidence_refs.len(),
        source_label: Some(source_label.to_string()),
    }
}

fn twin_record_relevance(record: &UserRecord, query: &str) -> usize {
    let mut haystack = record.content.clone();
    for evidence in &record.evidence_refs {
        if let Some(note) = &evidence.note {
            haystack.push(' ');
            haystack.push_str(note);
        }
    }

    shared_terms(query, &haystack)
}

impl TwinStore {
    pub fn list_user_records(&mut self) -> Result<Vec<UserRecord>> {
        self.ensure_record_cache()?;
        let mut records: Vec<UserRecord> = self.record_cache.values().cloned().collect();
        records.sort_by_key(|record| std::cmp::Reverse(record.updated_at));
        Ok(records)
    }

    pub fn get_user_record(&mut self, id: &str) -> Result<UserRecord> {
        Self::validate_file_id(id)?;
        self.ensure_record_cache()?;
        self.record_cache
            .get(id)
            .cloned()
            .with_context(|| format!("Twin record not found: {id}"))
    }

    pub fn create_user_record(&mut self, create: UserRecordCreate) -> Result<UserRecord> {
        self.ensure_record_cache()?;

        let now = Utc::now();
        let promotion_state = create
            .promotion_state
            .unwrap_or_else(|| PromotionState::default_for_origin(&create.origin));

        let mut validity = Validity::default();
        if create.valid_from.is_some() || create.valid_until.is_some() {
            validity.apply(ValidityChange {
                recorded_at: now,
                valid_from: create.valid_from,
                valid_until: create.valid_until,
                ended: create.valid_until.is_some(),
                replaced_by: None,
                why: None,
                removed_from_setup: false,
            });
        }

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
            validity,
            links: create.links,
            metadata: create.metadata,
        };

        self.cache_record(record.clone());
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
        if let Some(links) = update.links {
            record.links = links;
        }
        if let Some(metadata) = update.metadata {
            record.metadata = metadata;
        }

        record.updated_at = Utc::now();
        self.cache_record(record.clone());
        self.write_record_file(&record)?;

        Ok(record)
    }

    pub fn get_twin_review(&mut self) -> Result<Vec<TwinReviewRecord>> {
        let records = self.list_user_records()?;
        let mut review = Vec::with_capacity(records.len());
        let now = Utc::now();
        let counts = self.copies_by_text(&self.list_constitution_items()?);

        for record in records {
            let evidence = self.resolve_evidence_refs(&record.evidence_refs)?;
            review.push(TwinReviewRecord {
                evidence_count: record.evidence_refs.len(),
                latest_evidence: evidence.into_iter().max_by_key(|item| item.created_at),
                has_ended: record.validity.has_ended(now),
                copies: other_copies(&counts, &record.id, &record.content, &record.validity),
                record,
            });
        }

        review.sort_by(|a, b| {
            promotion_state_sort_key(&a.record.promotion_state)
                .cmp(&promotion_state_sort_key(&b.record.promotion_state))
                .then_with(|| b.record.updated_at.cmp(&a.record.updated_at))
        });

        Ok(review)
    }

    pub(super) fn select_context_records(
        &self,
        query: &str,
        hidden_ids: &HashSet<String>,
    ) -> (Vec<TwinContextRecord>, Vec<TwinContextRecord>) {
        let mut approved = Vec::new();
        let mut approved_fallback = Vec::new();
        let mut candidates = Vec::new();

        for record in self.record_cache.values() {
            if hidden_ids.contains(&record.id) {
                continue;
            }
            match record.promotion_state {
                PromotionState::Endorsed => {
                    let relevance = twin_record_relevance(record, query);
                    if relevance > 0 {
                        approved.push((relevance, twin_context_record(record, "approved")));
                    } else {
                        approved_fallback.push(twin_context_record(record, "approved"));
                    }
                }
                PromotionState::Candidate => {
                    let relevance = twin_record_relevance(record, query);
                    if relevance > 0 {
                        candidates.push((
                            relevance,
                            record.updated_at,
                            twin_context_record(record, "candidate"),
                        ));
                    }
                }
                PromotionState::Rejected | PromotionState::Private | PromotionState::NoTrain => {}
            }
        }

        approved.sort_by(|a, b| {
            b.0.cmp(&a.0).then_with(|| {
                b.1.confidence
                    .partial_cmp(&a.1.confidence)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| b.1.evidence_count.cmp(&a.1.evidence_count))
            })
        });

        let approved: Vec<TwinContextRecord> = if approved.is_empty() {
            // Never assemble an empty behavioral context just because the
            // query shares no keywords with any approved record.
            approved_fallback.sort_by(|a, b| {
                b.confidence
                    .partial_cmp(&a.confidence)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| b.evidence_count.cmp(&a.evidence_count))
            });
            approved_fallback
                .into_iter()
                .take(MAX_TWIN_APPROVED_FALLBACK_RECORDS)
                .collect()
        } else {
            approved
                .into_iter()
                .take(MAX_TWIN_APPROVED_CONTEXT_RECORDS)
                .map(|(_, record)| record)
                .collect()
        };

        candidates.sort_by(|a, b| {
            b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)).then_with(|| {
                b.2.confidence
                    .partial_cmp(&a.2.confidence)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
        });

        (
            approved,
            candidates
                .into_iter()
                .take(MAX_TWIN_CANDIDATE_CONTEXT_RECORDS)
                .map(|(_, _, record)| record)
                .collect(),
        )
    }

    pub fn resolve_user_record_evidence(&mut self, id: &str) -> Result<Vec<ResolvedEvidenceRef>> {
        let record = self.get_user_record(id)?;
        self.resolve_evidence_refs(&record.evidence_refs)
    }

    pub fn set_user_record_promotion(
        &mut self,
        id: &str,
        promotion_state: PromotionState,
        rationale: Option<String>,
    ) -> Result<UserRecord> {
        self.ensure_record_cache()?;
        let mut record = self.get_user_record(id)?;
        let previous_state = record.promotion_state.clone();
        let now = Utc::now();

        record.promotion_state = promotion_state.clone();
        record.updated_at = now;

        append_promotion_history(
            &mut record.metadata,
            &previous_state,
            &promotion_state,
            rationale.as_deref(),
        );

        if promotion_state == PromotionState::Rejected {
            record
                .metadata
                .insert("reverted_at".to_string(), json!(now));
            record
                .metadata
                .insert("revert_reason".to_string(), json!(rationale));
        }

        self.cache_record(record.clone());
        self.write_record_file(&record)?;

        Ok(record)
    }

    /// The one place that keeps the app's fixed sentences out: without the user's endorsement
    /// one is only an id here, and its file stays. A Private, No Train or Rejected one is a
    /// decision of the user's and still hides what it hid.
    fn cache_record(&mut self, record: UserRecord) {
        if is_fixed_sentence(&record) && record.promotion_state == PromotionState::Candidate {
            self.record_cache.remove(&record.id);
            self.retired_record_ids.insert(record.id);
        } else {
            self.record_cache.insert(record.id.clone(), record);
        }
    }

    pub(super) fn ensure_record_cache(&mut self) -> Result<()> {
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
                if let Some(record) = load_or_quarantine::<UserRecord>(path, "record") {
                    self.cache_record(record);
                }
            }
        }

        self.records_cache_ready = true;
        Ok(())
    }

    /// Ids of record files that are there but did not load: unreadable, or set aside by
    /// `load_or_quarantine`. A record deleted on purpose leaves no file.
    pub(super) fn damaged_record_ids(&self) -> Result<HashSet<String>> {
        Self::damaged_ids(&self.records_path, |id| {
            self.record_cache.contains_key(id) || self.retired_record_ids.contains(id)
        })
    }

    /// The same for any folder with one file per id.
    pub(super) fn damaged_ids(
        folder: &Path,
        is_loaded: impl Fn(&str) -> bool,
    ) -> Result<HashSet<String>> {
        let mut ids = HashSet::new();
        for entry in std::fs::read_dir(folder)
            .with_context(|| format!("Failed to list {}", folder.display()))?
        {
            let name = entry?.file_name();
            let name = name.to_string_lossy();
            let Some((id, rest)) = name.split_once(".json") else {
                continue;
            };
            if (rest.is_empty() || rest.starts_with(".corrupt-")) && !is_loaded(id) {
                ids.insert(id.to_string());
            }
        }
        Ok(ids)
    }

    pub(super) fn save_record(&mut self, record: UserRecord) -> Result<()> {
        self.write_record_file(&record)?;
        self.cache_record(record);
        Ok(())
    }

    fn record_file_path(&self, record_id: &str) -> PathBuf {
        self.records_path.join(format!("{}.json", record_id))
    }

    pub(super) fn write_record_file(&self, record: &UserRecord) -> Result<()> {
        let path = self.record_file_path(&record.id);
        self.write_pretty_json(&path, record)
    }
}

/// A record as older versions wrote it.
#[cfg(test)]
pub(super) fn fixed_sentence(
    store: &mut TwinStore,
    content: &str,
    state: PromotionState,
    evidence_refs: Vec<EvidenceRef>,
) -> UserRecord {
    let metadata = json!({
        "inference_key": "reasoning.captures_self_knowledge",
        "inference_version": "local-signal-v1",
    });
    store
        .create_user_record(UserRecordCreate {
            kind: UserRecordKind::ReasoningPattern,
            content: content.to_string(),
            origin: RecordOrigin::Inferred,
            evidence_refs,
            confidence: 0.9,
            promotion_state: Some(state),
            valid_from: None,
            valid_until: None,
            links: Vec::new(),
            metadata: serde_json::from_value(metadata).expect("metadata should parse"),
        })
        .expect("record should be created")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::twin::{
        default_record_confidence, PromotionState, PromptTarget, RecordLink, RecordLinkType,
        TraceEventType, UserRecordKind,
    };
    use tempfile::tempdir;

    #[test]
    fn user_record_writes_are_atomic_with_no_tmp_litter() {
        let temp_dir = tempdir().expect("temp dir should be created");
        let mut store = TwinStore::new(temp_dir.path().to_path_buf());

        let record = store
            .create_user_record(UserRecordCreate {
                kind: UserRecordKind::Preference,
                content: "Prefers atomic writes".to_string(),
                origin: RecordOrigin::User,
                evidence_refs: Vec::new(),
                confidence: default_record_confidence(),
                promotion_state: None,
                valid_from: None,
                valid_until: None,
                links: Vec::new(),
                metadata: HashMap::new(),
            })
            .expect("record should be created");

        let record_file = store.records_path.join(format!("{}.json", record.id));
        let persisted = std::fs::read_to_string(&record_file).expect("record file should exist");
        assert!(persisted.contains("Prefers atomic writes"));
        crate::services::atomic_io::assert_no_tmp_siblings(&store.records_path);
    }

    #[test]
    fn synthetic_records_require_endorsement_for_export() {
        let temp_dir = tempdir().expect("temp dir should be created");
        let mut store = TwinStore::new(temp_dir.path().to_path_buf());

        let synthetic = store
            .create_user_record(UserRecordCreate {
                kind: UserRecordKind::Preference,
                content: "Synthesized summary".to_string(),
                origin: RecordOrigin::Synthetic,
                evidence_refs: Vec::new(),
                confidence: default_record_confidence(),
                promotion_state: None,
                valid_from: None,
                valid_until: None,
                links: Vec::new(),
                metadata: HashMap::new(),
            })
            .expect("synthetic record should be created");

        let bundle = store
            .export_bundle(TwinExportRequest::default())
            .expect("export should succeed");
        assert_eq!(bundle.included_records, 0);

        store
            .update_user_record(
                &synthetic.id,
                UserRecordUpdate {
                    promotion_state: Some(PromotionState::Endorsed),
                    ..UserRecordUpdate::default()
                },
            )
            .expect("synthetic record should update");

        let bundle = store
            .export_bundle(TwinExportRequest::default())
            .expect("endorsed export should succeed");
        assert_eq!(bundle.included_records, 1);
    }

    #[test]
    fn one_corrupt_trace_leaves_the_review_list_working() {
        let temp_dir = tempdir().expect("temp dir should be created");
        let mut store = TwinStore::new(temp_dir.path().to_path_buf());
        for session_id in ["healthy", "broken"] {
            let event = store
                .append_trace_event(
                    session_id,
                    TraceEventType::PromptSubmitted,
                    serde_json::json!({ "prompt": "hello" }),
                )
                .expect("trace event should append");
            let evidence = serde_json::from_value(serde_json::json!({
                "trace_id": session_id,
                "event_id": event.id,
                "session_id": session_id,
            }))
            .expect("evidence ref should parse");
            store
                .create_user_record(UserRecordCreate {
                    kind: UserRecordKind::Preference,
                    content: session_id.to_string(),
                    origin: RecordOrigin::User,
                    evidence_refs: vec![evidence],
                    confidence: 0.9,
                    promotion_state: None,
                    valid_from: None,
                    valid_until: None,
                    links: Vec::new(),
                    metadata: HashMap::new(),
                })
                .expect("record should create");
        }
        let broken_path = store.trace_file_path("broken");
        std::fs::write(&broken_path, "{ \"session_id\": ").expect("trace should be damaged");

        // A new store has no cached traces, like the app after a restart.
        let mut store = TwinStore::new(temp_dir.path().to_path_buf());
        let review = store.get_twin_review().expect("review should load");

        assert_eq!(review.len(), 2);
        for row in review {
            assert_eq!(
                row.latest_evidence.is_some(),
                row.record.content == "healthy"
            );
        }
        assert!(!broken_path.exists(), "corrupt trace should be set aside");
        assert!(store
            .get_session_trace("broken")
            .expect("trace should open")
            .events
            .is_empty());
    }

    #[test]
    fn user_records_default_to_endorsed_and_export() {
        let temp_dir = tempdir().expect("temp dir should be created");
        let mut store = TwinStore::new(temp_dir.path().to_path_buf());

        let record = store
            .create_user_record(UserRecordCreate {
                kind: UserRecordKind::Fact,
                content: "I prefer blunt feedback over flattery.".to_string(),
                origin: RecordOrigin::User,
                evidence_refs: Vec::new(),
                confidence: 0.9,
                promotion_state: None,
                valid_from: None,
                valid_until: None,
                links: Vec::new(),
                metadata: HashMap::new(),
            })
            .expect("user record should be created");

        assert_eq!(record.promotion_state, PromotionState::Endorsed);

        let bundle = store
            .export_bundle(TwinExportRequest::default())
            .expect("export should succeed");
        assert_eq!(bundle.included_records, 1);
        assert_eq!(bundle.approved_user_records.count, 1);
    }

    #[test]
    fn old_fixed_sentences_count_only_when_the_user_endorsed_them() {
        let temp_dir = tempdir().expect("temp dir should be created");
        let mut store = TwinStore::new(temp_dir.path().to_path_buf());
        let old_record = |id: &str, state: &str, version: &str| {
            json!({
                "id": id,
                "kind": "preference",
                "content": format!("Prefers structured answers {id}"),
                "origin": "inferred",
                "promotion_state": state,
                "confidence": 0.95,
                "evidence_refs": vec![json!({"trace_id": "s", "event_id": "e", "session_id": "s"}); 3],
                "created_at": "2026-05-01T00:00:00Z",
                "updated_at": "2026-05-01T00:00:00Z",
                "metadata": {"inference_key": "k", "inference_version": version},
            })
        };
        let mut files = Vec::new();
        for (id, state, version) in [
            ("auto", "auto_promoted", "local-signal-v1"),
            ("candidate", "candidate", "local-signal-v1"),
            ("endorsed", "endorsed", "local-signal-v1"),
            ("private", "private", "local-signal-v1"),
            ("other-auto", "auto_promoted", "other"),
        ] {
            let path = store.record_file_path(id);
            store
                .write_pretty_json(&path, &old_record(id, state, version))
                .expect("record should write");
            files.push((path.clone(), std::fs::read(path).expect("file should read")));
        }
        // Older versions copied the sentences to the Constitution, some of them as Active; the
        // user kept one of them.
        for (id, status, updated_at) in [
            ("unreviewed", "candidate", "2026-05-01T00:00:00Z"),
            ("unreviewed-active", "active", "2026-05-01T00:00:00Z"),
            ("kept", "active", "2026-05-02T00:00:00Z"),
        ] {
            let item = json!({
                "id": id,
                "claim": "Prefers structured answers",
                "dimension": "preferences",
                "priority": 0.9,
                "confidence": 0.9,
                "status": status,
                "linked_record_ids": ["auto"],
                "source": "behavior_inference",
                "created_at": "2026-05-01T00:00:00Z",
                "updated_at": updated_at,
            });
            store
                .write_pretty_json(&store.constitution_file_path(id), &item)
                .expect("item should write");
        }

        let mut listed = store
            .list_user_records()
            .expect("records should list")
            .into_iter()
            .map(|record| (record.id, record.promotion_state))
            .collect::<Vec<_>>();
        listed.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            listed,
            [
                ("endorsed".to_string(), PromotionState::Endorsed),
                ("other-auto".to_string(), PromotionState::Candidate),
                ("private".to_string(), PromotionState::Private),
            ]
        );
        assert!(store.get_user_record("auto").is_err());
        let digest = store.list_memory_digest().expect("digest should list");
        let digest_ids = digest.iter().flat_map(|item| &item.record_ids);
        assert!(!digest_ids
            .clone()
            .any(|id| id == "auto" || id == "candidate"));
        let shown = store
            .list_shown_constitution_items()
            .expect("items should list");
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].id, "kept");

        let (approved, candidates, items, ..) = store
            .select_twin_context(
                "structured answers",
                "structured answers",
                PromptTarget::default(),
                0,
            )
            .expect("context should select");
        assert_eq!(approved.len(), 1);
        assert_eq!(approved[0].id, "endorsed");
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].id, "other-auto");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, "kept");

        let bundle = store
            .export_bundle(TwinExportRequest::default())
            .expect("export should succeed");
        assert_eq!(bundle.approved_user_records.count, 1);
        assert_eq!(bundle.included_records, 1);
        assert_eq!(bundle.candidate_user_records.count, 1);
        assert_eq!(bundle.rejected_user_records.count, 0);
        assert_eq!(bundle.constitution_items.count, 1);
        let manifest = std::fs::read_to_string(&bundle.manifest_path).expect("manifest");
        assert!(manifest.contains("\"damaged_records\": 0"));

        for (path, content) in files {
            assert_eq!(std::fs::read(&path).expect("file should stay"), content);
        }

        // Taking the endorsement back retires it at once, not at the next start.
        store
            .set_user_record_promotion("endorsed", PromotionState::Candidate, None)
            .expect("promotion should change");
        assert!(store.get_user_record("endorsed").is_err());
    }

    #[test]
    fn rejecting_a_record_writes_no_auto_promoted_flag() {
        let temp_dir = tempdir().expect("temp dir should be created");
        let mut store = TwinStore::new(temp_dir.path().to_path_buf());
        let record = fixed_sentence(
            &mut store,
            "Compares models",
            PromotionState::Endorsed,
            vec![],
        );

        let rejected = store
            .set_user_record_promotion(&record.id, PromotionState::Rejected, None)
            .expect("record should reject");

        assert!(rejected.metadata.contains_key("reverted_at"));
        assert!(!rejected.metadata.contains_key("auto_promoted"));
    }

    #[test]
    fn context_records_include_approved_and_only_relevant_candidates() {
        let temp_dir = tempdir().expect("temp dir should be created");
        let mut store = TwinStore::new(temp_dir.path().to_path_buf());

        store
            .create_user_record(UserRecordCreate {
                kind: UserRecordKind::Preference,
                content: "Prefers evidence-backed implementation detail.".to_string(),
                origin: RecordOrigin::User,
                evidence_refs: Vec::new(),
                confidence: 0.9,
                promotion_state: Some(PromotionState::Endorsed),
                valid_from: None,
                valid_until: None,
                links: Vec::new(),
                metadata: HashMap::new(),
            })
            .expect("approved record should create");
        let relevant_candidate = store
            .create_user_record(UserRecordCreate {
                kind: UserRecordKind::ReasoningPattern,
                content: "May prefer red-team critique for shipping decisions.".to_string(),
                origin: RecordOrigin::Inferred,
                evidence_refs: Vec::new(),
                confidence: 0.6,
                promotion_state: Some(PromotionState::Candidate),
                valid_from: None,
                valid_until: None,
                links: Vec::new(),
                metadata: HashMap::new(),
            })
            .expect("candidate should create");
        store
            .create_user_record(UserRecordCreate {
                kind: UserRecordKind::ReasoningPattern,
                content: "May prefer visual design exploration.".to_string(),
                origin: RecordOrigin::Inferred,
                evidence_refs: Vec::new(),
                confidence: 0.6,
                promotion_state: Some(PromotionState::Candidate),
                valid_from: None,
                valid_until: None,
                links: Vec::new(),
                metadata: HashMap::new(),
            })
            .expect("irrelevant candidate should create");

        let (approved, candidates, ..) = store
            .select_twin_context(
                "Need red-team critique for this shipping decision",
                "Need red-team critique for this shipping decision",
                PromptTarget::default(),
                0,
            )
            .expect("context records should select");

        assert_eq!(approved.len(), 1);
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].id, relevant_candidate.id);
    }

    #[test]
    fn context_records_exclude_rejected_private_and_no_train() {
        let temp_dir = tempdir().expect("temp dir should be created");
        let mut store = TwinStore::new(temp_dir.path().to_path_buf());

        for state in [
            PromotionState::Rejected,
            PromotionState::Private,
            PromotionState::NoTrain,
        ] {
            store
                .create_user_record(UserRecordCreate {
                    kind: UserRecordKind::Preference,
                    content: format!("Excluded record for red-team decision: {:?}", state),
                    origin: RecordOrigin::User,
                    evidence_refs: Vec::new(),
                    confidence: 0.9,
                    promotion_state: Some(state),
                    valid_from: None,
                    valid_until: None,
                    links: Vec::new(),
                    metadata: HashMap::new(),
                })
                .expect("record should create");
        }

        let (approved, candidates, ..) = store
            .select_twin_context(
                "red-team decision",
                "red-team decision",
                PromptTarget::default(),
                0,
            )
            .expect("context records should select");

        assert!(approved.is_empty());
        assert!(candidates.is_empty());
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

    fn endorsed_record(store: &mut TwinStore, content: &str, confidence: f32) -> UserRecord {
        store
            .create_user_record(UserRecordCreate {
                kind: UserRecordKind::Preference,
                content: content.to_string(),
                origin: RecordOrigin::User,
                evidence_refs: Vec::new(),
                confidence,
                promotion_state: Some(PromotionState::Endorsed),
                valid_from: None,
                valid_until: None,
                links: Vec::new(),
                metadata: HashMap::new(),
            })
            .expect("record should be created")
    }

    #[test]
    fn record_relevance_ignores_metadata() {
        let temp_dir = tempdir().expect("temp dir should be created");
        let mut store = TwinStore::new(temp_dir.path().to_path_buf());
        let mut record = endorsed_record(&mut store, "Enjoys woodworking", 0.9);
        append_promotion_history(
            &mut record.metadata,
            &PromotionState::Candidate,
            &PromotionState::Endorsed,
            Some("confidence and support"),
        );

        assert_eq!(twin_record_relevance(&record, "confidence support"), 0);
        assert_eq!(twin_record_relevance(&record, "woodworking support"), 1);
    }

    #[test]
    fn cjk_questions_pick_the_records_about_them() {
        let temp_dir = tempdir().expect("temp dir should be created");
        let mut store = TwinStore::new(temp_dir.path().to_path_buf());
        let mut wrong = Vec::new();
        for case in crate::services::words::tests::CJK_CASES {
            let mut records = Vec::new();
            for (title, text) in case.notes() {
                records.push(endorsed_record(
                    &mut store,
                    &format!("{title}。{text}"),
                    0.9,
                ));
            }
            for (index, (question, ..)) in case.related.iter().enumerate() {
                let scores: Vec<usize> = records
                    .iter()
                    .map(|record| twin_record_relevance(record, question))
                    .collect();
                let as_good = scores
                    .iter()
                    .filter(|score| **score >= scores[index])
                    .count();
                if scores[index] == 0 || as_good > MAX_TWIN_APPROVED_CONTEXT_RECORDS {
                    wrong.push(*question);
                }
            }
        }
        // "Toothache" and "dentist" share one character, not a word.
        assert_eq!(wrong, ["牙疼怎么处理？"]);
    }

    #[test]
    fn approved_records_are_relevance_gated_with_confidence_fallback() {
        let temp_dir = tempdir().expect("temp dir should be created");
        let mut store = TwinStore::new(temp_dir.path().to_path_buf());

        endorsed_record(
            &mut store,
            "Prefers remote work over relocation for salary",
            0.6,
        );
        endorsed_record(&mut store, "Enjoys woodworking podcasts on weekends", 0.9);

        let (approved, ..) = store
            .select_twin_context(
                "Should I accept the relocation offer for more salary?",
                "Should I accept the relocation offer for more salary?",
                PromptTarget::default(),
                0,
            )
            .expect("selection should succeed");
        assert_eq!(approved.len(), 1);
        assert!(approved[0].content.contains("relocation"));

        // No keyword overlap at all: fall back to top-confidence records
        // instead of an empty behavioral context.
        let (fallback, ..) = store
            .select_twin_context("zzz qqq xyzzy", "zzz qqq xyzzy", PromptTarget::default(), 0)
            .expect("fallback selection should succeed");
        assert!(!fallback.is_empty());
        assert!(fallback.len() <= MAX_TWIN_APPROVED_FALLBACK_RECORDS);
        assert!(fallback[0].content.contains("woodworking"));
    }
}
