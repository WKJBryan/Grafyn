use super::*;
use crate::models::twin::{
    default_record_confidence, PromotionState, PromptTarget, UserRecordKind,
};
use tempfile::tempdir;

#[test]
fn export_separates_approved_candidate_and_rejected_records() {
    let temp_dir = tempdir().expect("temp dir should be created");
    let mut store = TwinStore::new(temp_dir.path().to_path_buf());

    store
        .create_user_record(UserRecordCreate {
            kind: UserRecordKind::Fact,
            content: "Approved".to_string(),
            origin: RecordOrigin::User,
            evidence_refs: Vec::new(),
            confidence: 0.9,
            promotion_state: Some(PromotionState::Endorsed),
            valid_from: None,
            valid_until: None,
            links: Vec::new(),
            metadata: HashMap::new(),
        })
        .expect("approved record should be created");
    store
        .create_user_record(UserRecordCreate {
            kind: UserRecordKind::Preference,
            content: "Candidate".to_string(),
            origin: RecordOrigin::Inferred,
            evidence_refs: Vec::new(),
            confidence: 0.6,
            promotion_state: Some(PromotionState::Candidate),
            valid_from: None,
            valid_until: None,
            links: Vec::new(),
            metadata: HashMap::new(),
        })
        .expect("candidate record should be created");
    store
        .create_user_record(UserRecordCreate {
            kind: UserRecordKind::ReasoningPattern,
            content: "Rejected".to_string(),
            origin: RecordOrigin::Inferred,
            evidence_refs: Vec::new(),
            confidence: 0.8,
            promotion_state: Some(PromotionState::Rejected),
            valid_from: None,
            valid_until: None,
            links: Vec::new(),
            metadata: HashMap::new(),
        })
        .expect("rejected record should be created");

    let bundle = store
        .export_bundle(TwinExportRequest::default())
        .expect("export should succeed");

    assert_eq!(bundle.approved_user_records.count, 1);
    assert_eq!(bundle.candidate_user_records.count, 1);
    assert_eq!(bundle.rejected_user_records.count, 1);
    assert!(std::path::Path::new(&bundle.approved_user_records.path).exists());
    assert!(std::path::Path::new(&bundle.candidate_user_records.path).exists());
    assert!(std::path::Path::new(&bundle.rejected_user_records.path).exists());
}

fn prediction_options() -> Vec<String> {
    vec![
        "Take the Denver job".to_string(),
        "Stay in Austin".to_string(),
    ]
}

#[test]
fn export_redacts_sealed_predictions_and_filters_private_feedback_events() {
    let temp_dir = tempdir().expect("temp dir should be created");
    let mut store = TwinStore::new(temp_dir.path().to_path_buf());

    for (id, record_outcome) in [("episode-sealed", false), ("episode-revealed", true)] {
        store
            .record_decision_episode(DecisionEpisodeCreate {
                id: id.to_string(),
                session_id: "session-1".to_string(),
                tile_id: format!("tile-{id}"),
                decision: "Take the Denver job?".to_string(),
                options: prediction_options(),
                stakes: None,
                initial_leaning: None,
                review_date: None,
                primitive_assessment: PrimitiveDecisionAssessment::default(),
                context_version: Some("ctx-test".to_string()),
                repeat_of: None,
            })
            .expect("episode should persist");
        let draft = parse_twin_prediction(
            r#"{"predicted_option": "Stay in Austin", "option_probabilities": [0.25, 0.75]}"#,
            &prediction_options(),
        );
        store
            .attach_prediction(
                id,
                None,
                draft,
                "test/model",
                "ctx-test",
                Some("elicitation text"),
                Some(0.2),
                Some("none"),
                &["case-1".to_string()],
            )
            .expect("prediction should seal");
        store
                .attach_prediction(
                    id,
                    Some("no_context"),
                    parse_twin_prediction(
                        r#"{"predicted_option": "Take the Denver job", "option_probabilities": [0.875, 0.125], "rationale": "shadow reasoning"}"#,
                        &prediction_options(),
                    ),
                    "test/model",
                    "ctx-test",
                    Some("elicitation text"),
                    Some(0.2),
                    Some("none"),
                    &[],
                )
                .expect("shadow should seal");
        if record_outcome {
            store
                .update_decision_outcome(
                    id,
                    DecisionOutcomeUpdate {
                        chosen_option: Some("Stay in Austin".to_string()),
                        ..DecisionOutcomeUpdate::default()
                    },
                )
                .expect("outcome should record");
        }
    }

    store
        .record_decision_episode(DecisionEpisodeCreate {
            id: "episode-repeat".to_string(),
            session_id: "session-1".to_string(),
            tile_id: "tile-repeat".to_string(),
            decision: "Take the Denver job?".to_string(),
            options: prediction_options(),
            stakes: None,
            initial_leaning: None,
            review_date: None,
            primitive_assessment: PrimitiveDecisionAssessment::default(),
            context_version: None,
            repeat_of: Some("episode-revealed".to_string()),
        })
        .expect("repeat episode should persist");
    let listed = store
        .list_decision_episodes()
        .expect("episodes should list");
    assert_eq!(
        listed
            .iter()
            .find(|episode| episode.id == "episode-repeat")
            .and_then(|episode| episode.repeat_of.as_deref()),
        Some("episode-revealed")
    );

    // One feedback event tied to a record later marked Private, one free.
    let private_event = store
        .append_trace_event(
            "session-1",
            TraceEventType::FeedbackRecorded,
            json!({"rationale": "extremely sensitive rationale"}),
        )
        .expect("event should append");
    let exportable_event = store
        .append_trace_event(
            "session-1",
            TraceEventType::RankingRecorded,
            json!({"ranking": ["a", "b"]}),
        )
        .expect("event should append");
    store
        .create_user_record(UserRecordCreate {
            kind: UserRecordKind::Preference,
            content: "Private claim".to_string(),
            origin: RecordOrigin::User,
            evidence_refs: vec![EvidenceRef {
                trace_id: "session-1".to_string(),
                event_id: private_event.id.clone(),
                session_id: "session-1".to_string(),
                tile_id: None,
                model_id: None,
                note: None,
                source_type: None,
                source_id: None,
                source_label: None,
                excerpt: None,
                speaker_role: None,
            }],
            confidence: default_record_confidence(),
            promotion_state: Some(PromotionState::Private),
            valid_from: None,
            valid_until: None,
            links: Vec::new(),
            metadata: HashMap::new(),
        })
        .expect("private record should be created");

    let bundle = store
        .export_bundle(TwinExportRequest::default())
        .expect("export should succeed");
    assert_eq!(bundle.decision_episodes.count, 3);
    let manifest: Value = serde_json::from_str(
        &std::fs::read_to_string(&bundle.manifest_path).expect("manifest should read"),
    )
    .expect("manifest should parse");
    assert_eq!(manifest["bundle_schema_version"], 8);
    assert_eq!(manifest["split_method"], "fnv1a64-id");

    let episodes_content = std::fs::read_to_string(&bundle.decision_episodes.path)
        .expect("decision episodes file should read");
    let sealed_line = episodes_content
        .lines()
        .find(|line| line.contains("episode-sealed"))
        .expect("sealed episode should export");
    assert!(sealed_line.contains("\"sealed\":true"));
    assert!(!sealed_line.contains("predicted_option"));
    assert!(!sealed_line.contains("rationale"));
    assert!(!sealed_line.contains("reasoning_effort"));
    let sealed_value: Value = serde_json::from_str(sealed_line).expect("sealed line parses");
    let shadows = &sealed_value["shadow_predictions"];
    assert_eq!(
        shadows,
        &json!([{
            "variant": "no_context",
            "sealed": true,
            "sealed_at": shadows[0]["sealed_at"],
            "model_id": "test/model",
            "context_version": "ctx-test",
            "parse_mode": "json",
        }])
    );
    for hidden in [
        "option_probabilities",
        "elicitation",
        "sealed_payload_hash",
        "temperature",
        "context_refs",
    ] {
        assert!(!sealed_line.contains(hidden), "pre-outcome leak: {hidden}");
    }
    let revealed: Value = serde_json::from_str(
        episodes_content
            .lines()
            .find(|line| line.contains("\"id\":\"episode-revealed\""))
            .expect("revealed episode should export"),
    )
    .expect("revealed line should parse");
    let prediction = &revealed["twin_prediction"];
    assert_eq!(prediction["predicted_option"], "Stay in Austin");
    assert_eq!(revealed["agreement"], true);
    assert_eq!(prediction["context_version"], "ctx-test");
    assert_eq!(prediction["option_probabilities"], json!([0.25, 0.75]));
    assert_eq!(prediction["elicitation_prompt"], "elicitation text");
    assert!(prediction["temperature"].is_number());
    assert!(prediction["sealed_payload_hash"].is_string());
    assert_eq!(prediction["reasoning_effort"], "none");
    assert_eq!(prediction["context_refs"], json!(["case-1"]));
    let shadow = &revealed["shadow_predictions"][0];
    assert_eq!(shadow["variant"], "no_context");
    assert_eq!(shadow["predicted_option"], "Take the Denver job");
    assert_eq!(shadow["option_probabilities"], json!([0.875, 0.125]));
    assert_eq!(shadow["rationale"], "shadow reasoning");
    assert!(revealed.get("twin_answer_rendered_at").is_some());
    assert!(revealed.get("twin_answer_visible_before_choice").is_some());
    let repeat: Value = serde_json::from_str(
        episodes_content
            .lines()
            .find(|line| line.contains("\"id\":\"episode-repeat\""))
            .expect("repeat episode should export"),
    )
    .expect("repeat line should parse");
    assert_eq!(repeat["repeat_of"], "episode-revealed");

    let feedback_content = std::fs::read_to_string(&bundle.feedback_events.path)
        .expect("feedback events file should read");
    assert!(!feedback_content.contains("extremely sensitive rationale"));
    assert!(!feedback_content.contains(&private_event.id));
    assert!(feedback_content.contains(&exportable_event.id));
}

fn event_evidence(event: &TraceEvent) -> EvidenceRef {
    serde_json::from_value(json!({
        "trace_id": "session-1",
        "event_id": event.id,
        "session_id": "session-1",
        "excerpt": event.payload["content"],
    }))
    .expect("evidence ref should parse")
}

#[test]
fn hiding_a_fixed_sentence_keeps_its_events_in_the_export() {
    use crate::models::twin::{ConstitutionReviewRequest, MemoryDigestAction};
    for (state, action) in [
        (PromotionState::Rejected, MemoryDigestAction::Reject),
        (PromotionState::Private, MemoryDigestAction::Private),
        (PromotionState::NoTrain, MemoryDigestAction::NoTrain),
    ] {
        for on_item in [false, true] {
            let temp_dir = tempdir().expect("temp dir should be created");
            let mut store = TwinStore::new(temp_dir.path().to_path_buf());
            let event = store
                .append_trace_event(
                    "session-1",
                    TraceEventType::RankingRecorded,
                    json!({"tile_id": "tile-1", "ranked_responses": []}),
                )
                .expect("event should append");
            let evidence = event_evidence(&event);
            fixed_sentence(
                &mut store,
                "Compares multiple model outputs",
                PromotionState::Endorsed,
                vec![evidence],
            );
            store
                .run_constitution_inference()
                .expect("constitution inference should run");
            if on_item {
                let items = store.list_constitution_items().expect("items");
                assert!(!items.is_empty());
                for item in items {
                    let request = ConstitutionReviewRequest {
                        action: action.clone(),
                        rationale: None,
                    };
                    store
                        .review_constitution_item(&item.id, request)
                        .expect("review should apply");
                }
            } else {
                for record in store.list_user_records().expect("records should list") {
                    assert_eq!(record.origin, RecordOrigin::Inferred);
                    store
                        .set_user_record_promotion(&record.id, state.clone(), None)
                        .expect("promotion should change");
                }
            }

            let bundle = store
                .export_bundle(TwinExportRequest::default())
                .expect("export should succeed");
            assert_eq!(bundle.feedback_events.count, 1, "{state:?} {on_item}");
        }
    }
}

#[test]
fn export_omits_everything_copied_from_private_and_no_train_records() {
    use crate::models::twin::{ActionGapCreate, ReflectionCardCreate, UserRecordKind};
    for state in [PromotionState::Private, PromotionState::NoTrain] {
        let temp_dir = tempdir().expect("temp dir should be created");
        let mut store = TwinStore::new(temp_dir.path().to_path_buf());
        store
            .record_decision_episode(DecisionEpisodeCreate {
                id: "episode-1".to_string(),
                session_id: "session-1".to_string(),
                tile_id: "tile-1".to_string(),
                decision: "Take the Denver job?".to_string(),
                options: prediction_options(),
                stakes: None,
                initial_leaning: None,
                review_date: None,
                primitive_assessment: PrimitiveDecisionAssessment::default(),
                context_version: None,
                repeat_of: None,
            })
            .expect("episode should persist");
        let insight = store
            .append_trace_event(
                "session-1",
                TraceEventType::InsightCaptured,
                json!({"content": "I value secret mornings but I sleep past noon"}),
            )
            .expect("event should append");
        // The fixed sentence and its Constitution copy quote the insight event.
        let evidence = event_evidence(&insight);
        fixed_sentence(
            &mut store,
            "Captures durable facts",
            PromotionState::Endorsed,
            vec![evidence],
        );
        let record = store
            .create_user_record(UserRecordCreate {
                kind: UserRecordKind::Preference,
                content: "I value secret mornings but I sleep past noon".to_string(),
                origin: RecordOrigin::User,
                evidence_refs: vec![EvidenceRef {
                    trace_id: "session-1".to_string(),
                    event_id: insight.id.clone(),
                    session_id: "session-1".to_string(),
                    tile_id: None,
                    model_id: None,
                    note: None,
                    source_type: None,
                    source_id: None,
                    source_label: None,
                    excerpt: None,
                    speaker_role: None,
                }],
                confidence: 0.9,
                promotion_state: Some(PromotionState::Endorsed),
                valid_from: None,
                valid_until: None,
                links: Vec::new(),
                metadata: HashMap::new(),
            })
            .expect("record should be created");
        store
            .run_constitution_inference_with_notes(&[])
            .expect("constitution inference should run");
        let item_id = store
            .list_constitution_items()
            .expect("items should list")
            .into_iter()
            .find(|item| item.linked_record_ids.contains(&record.id))
            .expect("record should be copied to an item")
            .id;
        let gap_id = store.list_action_gaps().expect("gaps should list")[0]
            .id
            .clone();
        // Not a copy of the record, but it quotes the same event.
        let mut quote = record.evidence_refs[0].clone();
        quote.excerpt = Some("I value secret mornings".to_string());
        store
            .create_action_gap(ActionGapCreate {
                stated_value: "Rests enough".to_string(),
                revealed_behavior: "Works late".to_string(),
                driver_hypothesis: None,
                somatic_taste_signal: None,
                decision_risk: "risk".to_string(),
                evidence_refs: vec![quote],
                linked_record_ids: Vec::new(),
                confidence: 0.7,
                status: ConstitutionStatus::Candidate,
            })
            .expect("gap should create");
        for (content, records, items, gaps) in [
            ("secret via record", vec![record.id.clone()], vec![], vec![]),
            ("secret via item", vec![], vec![item_id], vec![]),
            ("secret via gap", vec![], vec![], vec![gap_id]),
            ("shareable card", vec![], vec![], vec![]),
        ] {
            store
                .record_reflection_card(ReflectionCardCreate {
                    decision_episode_id: "episode-1".to_string(),
                    session_id: "session-1".to_string(),
                    tile_id: "tile-1".to_string(),
                    model_id: "test/model".to_string(),
                    content: content.to_string(),
                    cited_note_ids: Vec::new(),
                    cited_user_record_ids: records,
                    cited_constitution_item_ids: items,
                    cited_action_gap_ids: gaps,
                    evidence_packet: None,
                })
                .expect("card should persist");
        }
        store
            .set_user_record_promotion(&record.id, state, None)
            .expect("promotion should change");

        let bundle = store
            .export_bundle(TwinExportRequest::default())
            .expect("export should succeed");

        let mut leaks = Vec::new();
        let mut exported = String::new();
        for entry in std::fs::read_dir(&bundle.output_dir).expect("bundle dir should list") {
            let path = entry.expect("entry").path();
            let content = std::fs::read_to_string(&path).expect("file should read");
            if content.contains("secret") {
                leaks.push(path.file_name().unwrap().to_owned());
            }
            exported.push_str(&content);
        }
        assert!(leaks.is_empty(), "private text leaked in {leaks:?}");
        assert!(exported.contains("shareable card"));
        assert!(exported.contains("Rests enough"));
        assert!(exported.contains("Captures durable facts"));
        assert!(exported.contains("\"reflection_cards\": 3"));
    }
}

fn bundle_files_containing(bundle: &ExportBundle, text: &str) -> Vec<String> {
    let mut files = std::fs::read_dir(&bundle.output_dir)
        .expect("bundle dir should list")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| {
            std::fs::read_to_string(path)
                .expect("file should read")
                .contains(text)
        })
        .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    files.sort();
    files
}

/// An endorsed record that quotes a feedback event, with its item and its gap.
fn secret_record_with_copies(store: &mut TwinStore) -> UserRecord {
    let content = "I value secret mornings but I sleep past noon";
    let event = store
        .append_trace_event(
            "session-1",
            TraceEventType::InsightCaptured,
            json!({"content": content}),
        )
        .expect("event should append");
    let record = store
        .create_user_record(UserRecordCreate {
            kind: UserRecordKind::Preference,
            content: content.to_string(),
            origin: RecordOrigin::User,
            evidence_refs: vec![EvidenceRef {
                trace_id: "session-1".to_string(),
                event_id: event.id,
                session_id: "session-1".to_string(),
                tile_id: None,
                model_id: None,
                note: None,
                source_type: None,
                source_id: None,
                source_label: None,
                excerpt: None,
                speaker_role: None,
            }],
            confidence: 0.9,
            promotion_state: Some(PromotionState::Endorsed),
            valid_from: None,
            valid_until: None,
            links: Vec::new(),
            metadata: HashMap::new(),
        })
        .expect("record should be created");
    store
        .run_constitution_inference()
        .expect("constitution inference should run");
    assert_eq!(store.list_constitution_items().expect("items").len(), 1);
    assert_eq!(store.list_action_gaps().expect("gaps").len(), 1);
    record
}

#[test]
fn export_omits_the_record_behind_a_private_item_or_gap_until_it_is_taken_back() {
    use crate::models::twin::{ConstitutionReviewRequest, MemoryDigestAction};
    for (on_item, action) in [
        (true, MemoryDigestAction::Private),
        (true, MemoryDigestAction::NoTrain),
        (false, MemoryDigestAction::Private),
        (false, MemoryDigestAction::NoTrain),
    ] {
        let temp_dir = tempdir().expect("temp dir should be created");
        let mut store = TwinStore::new(temp_dir.path().to_path_buf());
        secret_record_with_copies(&mut store);
        let export_after = |store: &mut TwinStore, action| {
            let request = ConstitutionReviewRequest {
                action,
                rationale: None,
            };
            if on_item {
                let id = store.list_constitution_items().expect("items")[0]
                    .id
                    .clone();
                store
                    .review_constitution_item(&id, request)
                    .expect("review should apply");
            } else {
                let id = store.list_action_gaps().expect("gaps")[0].id.clone();
                store
                    .review_action_gap(&id, request)
                    .expect("review should apply");
            }
            store
                .export_bundle(TwinExportRequest::default())
                .expect("export should succeed")
        };

        let bundle = export_after(&mut store, action);
        assert_eq!(
            bundle_files_containing(&bundle, "secret"),
            Vec::<String>::new()
        );
        assert_eq!(bundle.excluded_records, 1);

        let bundle = export_after(&mut store, MemoryDigestAction::Keep);
        assert_eq!(bundle.approved_user_records.count, 1);
        assert_eq!(bundle.constitution_items.count, 1);
        assert_eq!(bundle.action_gaps.count, 1);
        assert_eq!(bundle.feedback_events.count, 1);
    }
}

#[test]
fn copies_of_a_damaged_record_stay_private_and_those_of_a_deleted_one_do_not() {
    for damage in ["bad json", "unreadable", "deleted"] {
        let temp_dir = tempdir().expect("temp dir should be created");
        let mut store = TwinStore::new(temp_dir.path().to_path_buf());
        let record = secret_record_with_copies(&mut store);
        store
            .set_user_record_promotion(&record.id, PromotionState::Private, None)
            .expect("promotion should change");
        let path = temp_dir
            .path()
            .join("records")
            .join(format!("{}.json", record.id));
        std::fs::remove_file(&path).expect("record file should go");
        match damage {
            "bad json" => std::fs::write(&path, "{ not json").expect("file should write"),
            // A directory in place of the file gives a real read error.
            "unreadable" => std::fs::create_dir(&path).expect("directory should create"),
            _ => {}
        }

        // The first start sets a corrupt file aside, the second no longer sees it.
        for start in 1..=2 {
            let mut store = TwinStore::new(temp_dir.path().to_path_buf());
            let (_, _, items, gaps, ..) = store
                .select_twin_context(
                    "secret mornings",
                    "secret mornings",
                    PromptTarget::default(),
                    0,
                )
                .expect("context should select");
            let bundle = store
                .export_bundle(TwinExportRequest::default())
                .expect("export should succeed");
            let leaks = bundle_files_containing(&bundle, "secret");
            if damage == "deleted" {
                assert_eq!((items.len(), gaps.len()), (1, 1));
                assert_eq!(
                    leaks,
                    [
                        "action_gaps.jsonl",
                        "constitution_items.jsonl",
                        "feedback_events.jsonl"
                    ]
                );
            } else {
                assert_eq!((items.len(), gaps.len()), (0, 0), "{damage}, start {start}");
                assert_eq!(leaks, Vec::<String>::new(), "{damage}, start {start}");
            }
        }
    }
}

#[test]
fn a_damaged_private_record_still_hides_its_equal_and_its_insight() {
    let temp_dir = tempdir().expect("temp dir should be created");
    let mut store = TwinStore::new(temp_dir.path().to_path_buf());
    let secret = secret_record_with_copies(&mut store);
    // The same sentence again, and an insight that inference makes no item from.
    let diagnosis = "The secret diagnosis came in May";
    let payload = json!({"content": diagnosis, "evidence": null});
    let insight = store
        .append_trace_event("session-1", TraceEventType::InsightCaptured, payload)
        .expect("event should append");
    // A fixed sentence cites every insight, so it does not show whose this one is.
    let evidence = event_evidence(&insight);
    fixed_sentence(
        &mut store,
        "Captures durable facts",
        PromotionState::Private,
        vec![evidence],
    );
    let mut ids = vec![secret.id.clone()];
    for (kind, content, event_id) in [
        (UserRecordKind::Preference, secret.content.as_str(), None),
        (UserRecordKind::Fact, diagnosis, Some(insight.id)),
    ] {
        let mut evidence = secret.evidence_refs[0].clone();
        evidence.event_id = event_id.unwrap_or(evidence.event_id);
        let record = store
            .create_user_record(UserRecordCreate {
                kind,
                content: content.to_string(),
                origin: RecordOrigin::User,
                evidence_refs: vec![evidence],
                confidence: 0.9,
                promotion_state: Some(PromotionState::Endorsed),
                valid_from: None,
                valid_until: None,
                links: Vec::new(),
                metadata: HashMap::new(),
            })
            .expect("record should be created");
        ids.push(record.id);
    }
    for id in [&ids[0], &ids[2]] {
        store
            .set_user_record_promotion(id, PromotionState::Private, None)
            .expect("promotion should change");
        let path = temp_dir.path().join(format!("records/{id}.json"));
        std::fs::write(path, "{ not json").expect("file should write");
    }

    let mut store = TwinStore::new(temp_dir.path().to_path_buf());
    let (approved, _, items, gaps, ..) = store
        .select_twin_context(
            "secret mornings",
            "secret mornings",
            PromptTarget::default(),
            0,
        )
        .expect("context should select");
    assert_eq!((approved.len(), items.len(), gaps.len()), (0, 0, 0));
    let bundle = store
        .export_bundle(TwinExportRequest::default())
        .expect("export should succeed");
    let leaks = bundle_files_containing(&bundle, "secret");
    assert_eq!(leaks, Vec::<String>::new());
}

fn excluded_counts(bundle: &ExportBundle) -> Value {
    let manifest = std::fs::read_to_string(&bundle.manifest_path).expect("manifest");
    serde_json::from_str::<Value>(&manifest).expect("manifest should parse")["excluded_counts"]
        .clone()
}

fn decided_episode(store: &mut TwinStore, id: &str, leaning: Option<&str>) {
    decided_question(store, id, "Take the job?", leaning);
}

fn decided_question(store: &mut TwinStore, id: &str, question: &str, leaning: Option<&str>) {
    store
        .record_decision_episode(DecisionEpisodeCreate {
            id: id.to_string(),
            session_id: "session-2".to_string(),
            tile_id: format!("tile-{id}"),
            decision: question.to_string(),
            options: prediction_options(),
            stakes: None,
            initial_leaning: leaning.map(str::to_string),
            review_date: None,
            primitive_assessment: PrimitiveDecisionAssessment::default(),
            context_version: None,
            repeat_of: None,
        })
        .expect("episode should persist");
}

fn choose_austin(store: &mut TwinStore, id: &str) {
    store
        .update_decision_outcome(
            id,
            DecisionOutcomeUpdate {
                chosen_option: Some("Stay in Austin".to_string()),
                ..DecisionOutcomeUpdate::default()
            },
        )
        .expect("outcome should record");
}

fn answer_card(store: &mut TwinStore, episode_id: &str, tile_id: &str, cited: &[&str]) {
    store
        .record_reflection_card(crate::models::twin::ReflectionCardCreate {
            decision_episode_id: episode_id.to_string(),
            session_id: "session-2".to_string(),
            tile_id: tile_id.to_string(),
            model_id: "test/model".to_string(),
            content: format!("card for {tile_id}"),
            cited_note_ids: Vec::new(),
            cited_user_record_ids: cited.iter().map(|id| id.to_string()).collect(),
            cited_constitution_item_ids: Vec::new(),
            cited_action_gap_ids: Vec::new(),
            evidence_packet: None,
        })
        .expect("card should persist");
}

#[test]
fn export_blanks_prediction_text_written_from_a_source_that_is_now_private() {
    let temp_dir = tempdir().expect("temp dir should be created");
    let mut store = TwinStore::new(temp_dir.path().to_path_buf());
    let record = secret_record_with_copies(&mut store);
    let secret = record.id.as_str();
    let matched = r#"{"predicted_option": "Stay in Austin", "option_probabilities": [0.25, 0.75], "rationale": "You value secret mornings."}"#;
    let unmatched = "Austin, for the secret mornings.";
    // Seals from before context_refs have none: their tile's card tells what they held.
    type Case<'a> = (&'a str, &'a str, &'a [&'a str], Option<&'a [&'a str]>, bool);
    let cases: &[Case] = &[
        ("matched", matched, &[secret], None, true),
        ("unmatched", unmatched, &[secret], None, true),
        ("other", matched, &["case-1"], None, false),
        ("old-private-card", matched, &[], Some(&[secret]), true),
        ("old-other-card", matched, &[], Some(&["record-2"]), false),
        // A tile outside Twin mode: its seal had a context of its own.
        ("old-empty-card", matched, &[], Some(&[]), true),
        ("old-no-card", unmatched, &[], None, true),
    ];
    for (id, answer, context_refs, card, _) in cases {
        decided_episode(&mut store, id, None);
        if let Some(cited) = card {
            answer_card(&mut store, id, &format!("tile-{id}"), cited);
        }
        let draft = parse_twin_prediction(answer, &prediction_options());
        store
            .attach_prediction(
                id,
                None,
                draft.clone(),
                "test/model",
                "ctx-test",
                None,
                None,
                None,
                &context_refs
                    .iter()
                    .map(|id| id.to_string())
                    .collect::<Vec<_>>(),
            )
            .expect("prediction should seal");
        for variant in ["reasoning_on", "no_context"] {
            store
                .attach_prediction(
                    id,
                    Some(variant),
                    draft.clone(),
                    "test/model",
                    "ctx-test",
                    None,
                    None,
                    None,
                    &[],
                )
                .expect("shadow should seal");
        }
        choose_austin(&mut store, id);
    }

    for private in [false, true] {
        if private {
            store
                .set_user_record_promotion(secret, PromotionState::Private, None)
                .expect("promotion should change");
        }
        let bundle = store
            .export_bundle(TwinExportRequest::default())
            .expect("export should succeed");
        let expected_count = if private { 10 } else { 0 };
        assert_eq!(excluded_counts(&bundle)["prediction_texts"], expected_count);

        for path in [
            &bundle.decision_episodes.path,
            &bundle.decision_mirror_benchmark.path,
        ] {
            let content = std::fs::read_to_string(path).expect("file should read");
            assert_eq!(content.lines().count(), cases.len());
            for line in content.lines() {
                let line: Value = serde_json::from_str(line).expect("line should parse");
                let episode = line.get("episode").unwrap_or(&line);
                let (id, answer, _, _, cites_private) = cases
                    .iter()
                    .find(|case| episode["id"] == case.0)
                    .expect("episode should be a case");
                for (prediction, saw_context) in [
                    (&episode["twin_prediction"], true),
                    (&episode["shadow_predictions"][0], true),
                    (&episode["shadow_predictions"][1], false),
                ] {
                    let withheld = private && *cites_private && saw_context;
                    assert!(prediction["sealed_payload_hash"].is_string());
                    assert_eq!(prediction["text_withheld"] == true, withheld, "{id}");
                    assert_eq!(prediction.to_string().contains("secret"), !withheld, "{id}");
                    if *answer == matched {
                        assert_eq!(prediction["predicted_option"], "Stay in Austin");
                        assert_eq!(prediction["option_probabilities"], json!([0.25, 0.75]));
                    }
                }
            }
        }
    }
}

#[test]
fn export_withholds_feedback_text_about_answers_that_may_quote_a_private_source() {
    let temp_dir = tempdir().expect("temp dir should be created");
    let mut store = TwinStore::new(temp_dir.path().to_path_buf());
    let record = secret_record_with_copies(&mut store);
    let secret = record.id.as_str();
    let trace = |store: &mut TwinStore, event_type, payload| {
        store
            .append_trace_event("session-2", event_type, payload)
            .expect("event should append")
    };
    let prompt = |tile: &str, parent: Option<&str>, records: &[&str]| {
        json!({
            "tile_id": tile,
            "parent_tile_id": parent,
            "approved_twin_record_ids": records,
            "action_gap_ids": [],
        })
    };
    for (tile, parent, records) in [
        ("tile-twin", None, &[secret][..]),
        ("tile-follow-up", Some("tile-twin"), &[]),
        ("tile-lost-parent", Some("tile-gone"), &[]),
        ("tile-plain", None, &[]),
        ("tile-redone", None, &[]),
    ] {
        let payload = prompt(tile, parent, records);
        trace(&mut store, TraceEventType::PromptSubmitted, payload);
    }
    let mut payload = prompt("tile-change-of-mind", None, &[]);
    payload["belief_change_ids"] = json!([secret]);
    trace(&mut store, TraceEventType::PromptSubmitted, payload);
    trace(
        &mut store,
        TraceEventType::ResponseRegenerated,
        json!({"tile_id": "tile-redone"}),
    );
    trace(&mut store, TraceEventType::DebateStarted, json!({}));
    // The trace of a reply to a debate does not name the debate.
    let payload = prompt("tile-after-debate", None, &[]);
    trace(&mut store, TraceEventType::PromptSubmitted, payload);
    answer_card(&mut store, "episode-1", "tile-private-card", &[secret]);
    answer_card(&mut store, "episode-2", "tile-other-card", &["record-2"]);
    // An insight about no answer holds only the user's own words; a verdict quotes models.
    for (event_type, reason) in [
        (TraceEventType::InsightCaptured, "my own reason"),
        (TraceEventType::DebateVerdictRecorded, "the winning speech"),
    ] {
        let mut payload = json!({"evidence": null, "rationale": reason});
        if event_type == TraceEventType::DebateVerdictRecorded {
            payload["debate_id"] = json!("debate-1");
        }
        let event = trace(&mut store, event_type, payload);
        let named = json!({
            "kind": "fact",
            "content": format!("Record of {}", event.id),
            "evidence_refs": [event_evidence(&event)],
        });
        let named = serde_json::from_value(named).expect("record should parse");
        store.create_user_record(named).expect("record");
    }

    let kept = ["tile-plain", "tile-other-card"];
    let withheld = [
        "tile-twin",
        "tile-follow-up",
        "tile-lost-parent",
        "tile-change-of-mind",
        "tile-redone",
        "tile-after-debate",
        "tile-private-card",
        "tile-unknown",
    ];
    for tile in kept.iter().chain(&withheld) {
        let event = trace(
            &mut store,
            TraceEventType::RankingRecorded,
            json!({
                "ranked_responses": [{"rank": 1, "response": {
                    "tile_id": tile,
                    "model_id": "test/model",
                    "response_content": format!("text of {tile}"),
                }}],
                "rationale": format!("text of {tile}"),
            }),
        );
        store
            .create_user_record(UserRecordCreate {
                kind: UserRecordKind::Preference,
                content: format!("Ranked {tile}"),
                origin: RecordOrigin::User,
                evidence_refs: vec![EvidenceRef {
                    event_id: event.id,
                    note: Some(format!("text of {tile}")),
                    excerpt: Some(format!("text of {tile}")),
                    ..record.evidence_refs[0].clone()
                }],
                confidence: 0.7,
                promotion_state: Some(PromotionState::Endorsed),
                valid_from: None,
                valid_until: None,
                links: Vec::new(),
                metadata: HashMap::from([(
                    "ranked_responses".to_string(),
                    json!([{"rank": 1, "response_excerpt": format!("text of {tile}")}]),
                )]),
            })
            .expect("record should be created");
    }
    store
        .run_constitution_inference()
        .expect("constitution inference should run");

    for private in [false, true] {
        if private {
            store
                .set_user_record_promotion(secret, PromotionState::NoTrain, None)
                .expect("promotion should change");
        }
        let bundle = store
            .export_bundle(TwinExportRequest::default())
            .expect("export should succeed");
        let has_text = |tile: &str| {
            let files = bundle_files_containing(&bundle, &format!("text of {tile}"));
            files.contains(&"feedback_events.jsonl".to_string())
                && files.contains(&"approved_user_records.jsonl".to_string())
                && files.contains(&"constitution_items.jsonl".to_string())
        };
        for tile in kept {
            assert!(has_text(tile), "{tile}, private: {private}");
        }
        for tile in withheld {
            if private {
                let leaks = bundle_files_containing(&bundle, &format!("text of {tile}"));
                assert_eq!(leaks, Vec::<String>::new(), "{tile}");
                // The ranking itself stays.
                let events = std::fs::read_to_string(&bundle.feedback_events.path).unwrap();
                assert!(events.contains(tile), "{tile}");
            } else {
                assert!(has_text(tile), "{tile}");
            }
        }
        assert!(!bundle_files_containing(&bundle, "my own reason").is_empty());
        let verdict = bundle_files_containing(&bundle, "the winning speech");
        assert_eq!(verdict.is_empty(), private);
        let counts = excluded_counts(&bundle);
        let expected = if private { withheld.len() + 1 } else { 0 };
        assert_eq!(counts["feedback_texts"], expected);
        assert_eq!(counts["constitution_items"], usize::from(private));
        // Only the event the secret record itself quotes goes.
        assert_eq!(counts["feedback_events"], usize::from(private));
    }
}

#[test]
fn a_private_decision_gap_takes_its_decisions_out_of_the_export() {
    use crate::models::twin::{ConstitutionReviewRequest, MemoryDigestAction};
    let temp_dir = tempdir().expect("temp dir should be created");
    let mut store = TwinStore::new(temp_dir.path().to_path_buf());
    let secret_evidence = secret_record_with_copies(&mut store)
        .evidence_refs
        .remove(0);
    // Two decisions with the same leaning and choice give one gap.
    for id in ["episode-1", "episode-2"] {
        decided_episode(&mut store, id, Some("Move to Denver"));
        choose_austin(&mut store, id);
        answer_card(&mut store, id, &format!("tile-{id}"), &[]);
    }
    decided_episode(&mut store, "episode-3", Some("Stay in Austin"));
    choose_austin(&mut store, "episode-3");
    // This answer was given the first decision as a past case.
    for (event_type, payload) in [
        (
            TraceEventType::PromptSubmitted,
            json!({
                "tile_id": "tile-episode-3",
                "action_gap_ids": [],
                "decision_case_ids": ["episode-1"],
            }),
        ),
        (
            TraceEventType::RankingRecorded,
            json!({"response": {"tile_id": "tile-episode-3", "response_content": "Denver was your leaning"}}),
        ),
        (
            TraceEventType::RankingRecorded,
            json!({"response": {"tile_id": "tile-episode-1", "prompt": "Move to Denver?"}}),
        ),
        (
            TraceEventType::PromptSubmitted,
            json!({
                "tile_id": "tile-episode-2",
                "action_gap_ids": [],
                "decision_episode_id": "episode-2",
            }),
        ),
        // The answer it follows was given the leaning of the second decision.
        (
            TraceEventType::PromptSubmitted,
            json!({
                "tile_id": "tile-follow-up",
                "parent_tile_id": "tile-episode-2",
                "action_gap_ids": [],
            }),
        ),
        (
            TraceEventType::RankingRecorded,
            json!({"response": {"tile_id": "tile-follow-up", "response_content": "Denver first"}}),
        ),
    ] {
        let event = store
            .append_trace_event("session-2", event_type.clone(), payload.clone())
            .expect("event should append");
        if event_type == TraceEventType::RankingRecorded {
            store
                .create_user_record(UserRecordCreate {
                    kind: UserRecordKind::Preference,
                    content: "Ranked an answer".to_string(),
                    origin: RecordOrigin::User,
                    evidence_refs: vec![EvidenceRef {
                        event_id: event.id,
                        ..secret_evidence.clone()
                    }],
                    confidence: 0.7,
                    promotion_state: None,
                    valid_from: None,
                    valid_until: None,
                    links: Vec::new(),
                    metadata: HashMap::from([(
                        "response_excerpt".to_string(),
                        json!("An excerpt about Denver"),
                    )]),
                })
                .expect("record should be created");
        }
    }
    store
        .run_constitution_inference()
        .expect("constitution inference should run");
    let gaps = store.list_action_gaps().expect("gaps");
    let gap = gaps
        .iter()
        .find(|gap| gap.stated_value.starts_with("Initial leaning"))
        .expect("the decisions should give a gap");
    assert_eq!(gaps.len(), 2);
    // This leaning and choice say enough to be a copy, however the question is worded.
    let other_question = "Is Denver still worth it?";
    decided_question(
        &mut store,
        "episode-4",
        other_question,
        Some("Move to Denver"),
    );
    choose_austin(&mut store, "episode-4");

    for (action, exported, dropped) in [
        (MemoryDigestAction::Private, 1, 3),
        (MemoryDigestAction::Keep, 4, 0),
        (MemoryDigestAction::NoTrain, 1, 3),
    ] {
        let request = ConstitutionReviewRequest {
            action,
            rationale: None,
        };
        store
            .review_action_gap(&gap.id, request)
            .expect("review should apply");
        let bundle = store
            .export_bundle(TwinExportRequest::default())
            .expect("export should succeed");
        assert_eq!(bundle.decision_episodes.count, exported);
        assert_eq!(bundle.decision_mirror_benchmark.count, exported);
        let counts = excluded_counts(&bundle);
        assert_eq!(counts["decision_episodes"], dropped);
        // Only the first two have a card.
        assert_eq!(counts["reflection_cards"], dropped.min(2));
        assert_eq!(counts["action_gaps"], usize::from(dropped > 0));
        for text in [
            "Initial leaning",
            "Move to Denver?",
            "Denver was your",
            "Denver first",
            "An excerpt about Denver",
        ] {
            let found = !bundle_files_containing(&bundle, text).is_empty();
            assert_eq!(found, dropped == 0, "{text}");
        }
    }
}

#[test]
fn export_omits_private_and_no_train_constitution_items_and_action_gaps() {
    use crate::models::twin::{
        ActionGapCreate, ConstitutionItemCreate, ConstitutionReviewRequest, ConstitutionStatus,
        MemoryDigestAction,
    };
    let temp_dir = tempdir().expect("temp dir should be created");
    let mut store = TwinStore::new(temp_dir.path().to_path_buf());

    let item = |claim: &str| ConstitutionItemCreate {
        claim: claim.to_string(),
        dimension: "values".to_string(),
        scope: vec!["general".to_string()],
        priority: 0.8,
        confidence: 0.8,
        status: ConstitutionStatus::Active,
        evidence_refs: Vec::new(),
        tensions: Vec::new(),
        linked_record_ids: Vec::new(),
        source: None,
    };
    let gap = |stated: &str| ActionGapCreate {
        stated_value: stated.to_string(),
        revealed_behavior: "does otherwise".to_string(),
        driver_hypothesis: None,
        somatic_taste_signal: None,
        decision_risk: "risk".to_string(),
        evidence_refs: Vec::new(),
        linked_record_ids: Vec::new(),
        confidence: 0.7,
        status: ConstitutionStatus::Candidate,
    };
    let review = |action| ConstitutionReviewRequest {
        action,
        rationale: None,
    };

    let private_item = store
        .create_constitution_item(item("secret private claim"))
        .expect("item should create");
    let no_train_item = store
        .create_constitution_item(item("secret no-train claim"))
        .expect("item should create");
    store
        .create_constitution_item(item("shareable claim"))
        .expect("item should create");
    store
        .review_constitution_item(&private_item.id, review(MemoryDigestAction::Private))
        .expect("review should apply");
    store
        .review_constitution_item(&no_train_item.id, review(MemoryDigestAction::NoTrain))
        .expect("review should apply");
    let private_gap = store
        .create_action_gap(gap("secret private gap"))
        .expect("gap should create");
    store
        .create_action_gap(gap("shareable gap"))
        .expect("gap should create");
    store
        .review_action_gap(&private_gap.id, review(MemoryDigestAction::Private))
        .expect("gap review should apply");

    let bundle = store
        .export_bundle(TwinExportRequest::default())
        .expect("export should succeed");

    assert_eq!(bundle.constitution_items.count, 1);
    assert_eq!(bundle.action_gaps.count, 1);
    for entry in std::fs::read_dir(&bundle.output_dir).expect("bundle dir should list") {
        let content =
            std::fs::read_to_string(entry.expect("entry").path()).expect("file should read");
        assert!(
            !content.contains("secret"),
            "private text leaked: {content}"
        );
    }
}

#[test]
fn export_split_depends_only_on_record_id() {
    let temp_dir = tempdir().expect("temp dir should be created");
    let mut store = TwinStore::new(temp_dir.path().to_path_buf());
    let mut record = store
        .create_user_record(UserRecordCreate {
            kind: UserRecordKind::Preference,
            content: "Original".to_string(),
            origin: RecordOrigin::User,
            evidence_refs: Vec::new(),
            confidence: 0.9,
            promotion_state: Some(PromotionState::Endorsed),
            valid_from: None,
            valid_until: None,
            links: Vec::new(),
            metadata: HashMap::new(),
        })
        .expect("record should be created");

    // Every id must keep its split no matter how content/kind/updated_at change.
    for index in 0..200 {
        record.id = format!("record-{index}");
        record.content = "Original".to_string();
        record.updated_at = Utc::now();
        let before = TwinStore::split_for_id(&record.id, 10, 10);
        record.content = format!("Edited {index}");
        record.kind = UserRecordKind::Fact;
        record.updated_at = Utc::now() + chrono::Duration::days(1);
        assert_eq!(TwinStore::split_for_id(&record.id, 10, 10), before);
    }

    // Pinned FNV-1a value: the bucket must not drift across Rust toolchains.
    assert_eq!(TwinStore::stable_bucket("record-0"), 49);

    let mut counts = HashMap::new();
    for _ in 0..2000 {
        record.id = uuid::Uuid::new_v4().to_string();
        *counts
            .entry(format!("{:?}", TwinStore::split_for_id(&record.id, 10, 10)))
            .or_insert(0_usize) += 1;
    }
    let holdout = counts.get("Holdout").copied().unwrap_or(0);
    let eval = counts.get("Eval").copied().unwrap_or(0);
    assert!((120..=280).contains(&holdout), "holdout {holdout}");
    assert!((120..=280).contains(&eval), "eval {eval}");
}
