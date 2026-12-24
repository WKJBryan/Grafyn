use super::*;
use crate::models::note::{Note, NoteStatus};
use crate::models::twin::{
    DecisionEpisodeCreate, DecisionOutcomeUpdate, PrimitiveDecisionAssessment, PromotionState,
    UserRecordKind,
};
use crate::services::twin::records::fixed_sentence;
use tempfile::tempdir;

use crate::models::twin::ConstitutionStatus;
fn test_note(id: &str, title: &str, content: &str, source_type: Option<&str>) -> Note {
    let now = Utc::now();
    let mut properties = HashMap::new();
    if let Some(source_type) = source_type {
        properties.insert(
            "source_type".to_string(),
            Value::String(source_type.to_string()),
        );
    }
    Note {
        id: id.to_string(),
        title: title.to_string(),
        content: content.to_string(),
        relative_path: format!("{}.md", id),
        aliases: Vec::new(),
        status: NoteStatus::Evidence,
        tags: Vec::new(),
        created_at: now,
        updated_at: now,
        schema_version: crate::models::note::CURRENT_NOTE_SCHEMA_VERSION,
        migration_source: None,
        parsed_links: Vec::new(),
        properties,
        ..Default::default()
    }
}

#[test]
fn only_an_endorsed_fixed_sentence_becomes_a_constitution_item() {
    let temp_dir = tempdir().expect("temp dir should be created");
    let mut store = TwinStore::new(temp_dir.path().to_path_buf());
    fixed_sentence(
        &mut store,
        "Prefers structured answers",
        PromotionState::Candidate,
        Vec::new(),
    );
    let endorsed = fixed_sentence(
        &mut store,
        "Compares models first",
        PromotionState::Endorsed,
        Vec::new(),
    );

    store
        .run_constitution_inference()
        .expect("constitution inference should run");
    let items = store
        .list_constitution_items()
        .expect("constitution should list");

    assert_eq!(items.len(), 1);
    assert_eq!(items[0].linked_record_ids, [endorsed.id]);
    assert_eq!(items[0].status, ConstitutionStatus::Candidate);
    assert_eq!(items[0].source.as_deref(), Some("behavior_inference"));
}

#[test]
fn an_active_copy_of_a_fixed_sentence_stays_only_when_the_user_reviewed_it() {
    let temp_dir = tempdir().expect("temp dir should be created");
    let mut store = TwinStore::new(temp_dir.path().to_path_buf());
    let evidence: EvidenceRef = serde_json::from_value(
        serde_json::json!({"trace_id": "t", "event_id": "e", "session_id": "s"}),
    )
    .expect("evidence should parse");
    let sentences = ["Prefers structured answers", "Compares models first"].map(|content| {
        let evidence_refs = vec![evidence.clone(); REVIEW_SUPPORT_COUNT];
        fixed_sentence(&mut store, content, PromotionState::Endorsed, evidence_refs)
    });
    store
        .run_constitution_inference()
        .expect("constitution inference should run");
    let items = store.list_shown_constitution_items().expect("items");
    assert_eq!(items.len(), 2);
    assert!(items
        .iter()
        .all(|item| item.status == ConstitutionStatus::Active));

    let kept = &items[0].id;
    store
        .review_constitution_item(
            kept,
            ConstitutionReviewRequest {
                action: MemoryDigestAction::Keep,
                rationale: None,
            },
        )
        .expect("item should review");
    for sentence in &sentences {
        store
            .set_user_record_promotion(&sentence.id, PromotionState::Candidate, None)
            .expect("record should soften");
    }

    let shown = store.list_shown_constitution_items().expect("items");
    assert_eq!(shown.len(), 1);
    assert_eq!(&shown[0].id, kept);
    let (_, _, selected, ..) = store
        .select_twin_context("lunch", "lunch", PromptTarget::default(), 0)
        .expect("context should select");
    assert_eq!(selected.len(), 1);
    assert_eq!(&selected[0].id, kept);
}

#[test]
fn interviewee_answers_become_research_findings_not_personal_constitution() {
    let temp_dir = tempdir().expect("temp dir should be created");
    let mut store = TwinStore::new(temp_dir.path().to_path_buf());
    let notes = vec![test_note(
            "interview-1",
            "Interview: onboarding",
            "### Message 1: User\n\nHow do you decide whether an AI workflow is useful?\n\n### Message 2: Interviewee\n\nI need to see a working demo before I trust the system.\n\n### Message 3: User\n\nCan you give a concrete example and compare it with your current workflow?",
            Some("interview"),
        )];

    let summary = store
        .run_constitution_inference_with_notes(&notes)
        .expect("constitution inference should run");
    let items = store
        .list_constitution_items()
        .expect("constitution should list");
    let records = store.list_user_records().expect("records should list");

    assert_eq!(summary.scanned_interviews, 1);
    assert_eq!(summary.extracted_research_findings, 1);
    assert!(items
        .iter()
        .any(|item| item.claim.contains("concrete examples")));
    assert!(!items
        .iter()
        .any(|item| item.claim.contains("working demo before I trust")));
    assert!(records.iter().any(|record| {
        record.kind == UserRecordKind::Fact
            && record.content.contains("working demo before I trust")
            && record.metadata.get("source_type").and_then(Value::as_str)
                == Some("interview_answer")
    }));
}

#[test]
fn unlabeled_interview_notes_import_but_do_not_extract() {
    let temp_dir = tempdir().expect("temp dir should be created");
    let mut store = TwinStore::new(temp_dir.path().to_path_buf());
    let notes = vec![test_note(
        "interview-2",
        "Unlabeled interview",
        "How do you decide whether an AI workflow is useful?\nI need a working demo.",
        Some("interview"),
    )];

    let summary = store
        .run_constitution_inference_with_notes(&notes)
        .expect("constitution inference should run");

    assert_eq!(summary.scanned_interviews, 1);
    assert_eq!(summary.extracted_research_findings, 0);
    assert_eq!(summary.skipped_domain_claims, 1);
    assert!(store
        .list_constitution_items()
        .expect("constitution should list")
        .is_empty());
}

#[test]
fn constitution_inference_prunes_stale_vault_derived_items_and_records() {
    let temp_dir = tempdir().expect("temp dir should be created");
    let mut store = TwinStore::new(temp_dir.path().to_path_buf());

    store
        .create_constitution_item(ConstitutionItemCreate {
            claim: "Old note-backed claim".to_string(),
            dimension: "reasoning".to_string(),
            scope: vec!["note".to_string()],
            priority: 0.58,
            confidence: 0.58,
            status: ConstitutionStatus::Candidate,
            evidence_refs: vec![EvidenceRef {
                trace_id: "note-old-note".to_string(),
                event_id: "old-note".to_string(),
                session_id: "vault-note".to_string(),
                tile_id: None,
                model_id: None,
                note: Some("Old note".to_string()),
                source_type: Some("note".to_string()),
                source_id: Some("old-note".to_string()),
                source_label: Some("Vault note".to_string()),
                excerpt: Some("old evidence".to_string()),
                speaker_role: Some("user".to_string()),
            }],
            tensions: Vec::new(),
            linked_record_ids: Vec::new(),
            source: Some("note_inference".to_string()),
        })
        .expect("old constitution item should be created");
    store
        .create_user_record(UserRecordCreate {
            kind: UserRecordKind::Fact,
            content: "Interview finding: old vault finding".to_string(),
            origin: RecordOrigin::Inferred,
            evidence_refs: Vec::new(),
            confidence: 0.66,
            promotion_state: Some(PromotionState::Candidate),
            valid_from: None,
            valid_until: None,
            links: Vec::new(),
            metadata: HashMap::from([
                ("source_type".to_string(), json!("interview_answer")),
                ("source_note_id".to_string(), json!("old-note")),
            ]),
        })
        .expect("old record should be created");
    store
        .create_user_record(UserRecordCreate {
            kind: UserRecordKind::Fact,
            content: "Interview finding: endorsed by the user".to_string(),
            origin: RecordOrigin::Inferred,
            evidence_refs: Vec::new(),
            confidence: 0.66,
            promotion_state: Some(PromotionState::Endorsed),
            valid_from: None,
            valid_until: None,
            links: Vec::new(),
            metadata: HashMap::from([
                ("source_type".to_string(), json!("interview_answer")),
                ("source_note_id".to_string(), json!("old-note")),
            ]),
        })
        .expect("endorsed record should be created");

    let current_notes = vec![test_note(
            "current-interview",
            "Current interview",
            "### Message 1: User\n\nCan you give a concrete example of how you make tradeoffs?\n\n### Message 2: Interviewee\n\nI compare impact and risk before deciding.",
            Some("interview"),
        )];
    let summary = store
        .run_constitution_inference_with_notes(&current_notes)
        .expect("constitution inference should run");

    assert_eq!(summary.pruned_stale_constitution_items, 1);
    assert_eq!(summary.pruned_stale_records, 1);
    assert!(store
        .list_constitution_items()
        .expect("constitution should list")
        .iter()
        .all(|item| !item.claim.contains("Old note-backed claim")));
    let records = store.list_user_records().expect("records should list");
    assert!(records
        .iter()
        .all(|record| !record.content.contains("old vault finding")));
    assert!(records
        .iter()
        .any(|record| record.content.contains("endorsed by the user")));
}

#[test]
fn constitution_inference_leaves_the_setup_file_unchanged() {
    let temp_dir = tempdir().expect("temp dir should be created");
    let mut store = TwinStore::new(temp_dir.path().to_path_buf());
    let notes = [
            test_note(
                "imported-chat",
                "Imported chat",
                "Budget was not mentioned in the call, and AI needs were left open.",
                None,
            ),
            test_note(
                "interview-setup",
                "Interview: strategy",
                "### Message 1: User\n\nWhat are some personal values or cultural values that drive your decisions?\n\n### Message 2: Interviewee\n\nI want work to make something better and different.",
                Some("interview"),
            ),
        ];

    store
        .run_constitution_inference_with_notes(&notes)
        .expect("constitution inference should run");
    assert!(!store.setup_path.exists());

    store
        .save_constitution_setup(ConstitutionSetup {
            values: vec!["Family before career moves".to_string()],
            ..ConstitutionSetup::default()
        })
        .expect("setup should save");
    let saved = std::fs::read(&store.setup_path).expect("setup file should read");
    store
        .run_constitution_inference_with_notes(&notes)
        .expect("constitution inference should run");
    assert_eq!(
        std::fs::read(&store.setup_path).expect("setup file should read"),
        saved
    );
}

#[test]
fn dropping_a_setup_line_ends_its_seeded_principle() {
    let temp_dir = tempdir().expect("temp dir should be created");
    let mut store = TwinStore::new(temp_dir.path().to_path_buf());
    let setup = |values: &[&str]| ConstitutionSetup {
        values: values.iter().map(|value| value.to_string()).collect(),
        ..ConstitutionSetup::default()
    };
    let claims = |store: &TwinStore| {
        let mut claims = store
            .list_constitution_items()
            .expect("constitution should list")
            .into_iter()
            .filter(|item| item.validity.is_current(Utc::now()))
            .map(|item| item.claim)
            .collect::<Vec<_>>();
        claims.sort();
        claims
    };
    store
        .save_constitution_setup(setup(&["Kept line", "Dropped line", "Rejected line"]))
        .expect("setup should save");
    // Same text as a dropped line, but not written by the setup form.
    store
        .create_constitution_item(ConstitutionItemCreate {
            claim: "Dropped line".to_string(),
            dimension: "values".to_string(),
            scope: Vec::new(),
            priority: 0.5,
            confidence: 0.5,
            status: ConstitutionStatus::Active,
            evidence_refs: Vec::new(),
            tensions: Vec::new(),
            linked_record_ids: Vec::new(),
            source: None,
        })
        .expect("item should be created");
    let rejected = store
        .list_constitution_items()
        .expect("constitution should list")
        .into_iter()
        .find(|item| item.claim == "Rejected line")
        .expect("line should be seeded");
    store
        .review_constitution_item(
            &rejected.id,
            ConstitutionReviewRequest {
                action: MemoryDigestAction::Reject,
                rationale: None,
            },
        )
        .expect("review should apply");

    store
        .save_constitution_setup(setup(&["Kept line"]))
        .expect("setup should save");
    assert_eq!(
        claims(&store),
        ["Dropped line", "Kept line", "Rejected line"]
    );
    let (ended, open): (Vec<_>, Vec<_>) = store
        .list_constitution_items()
        .expect("constitution should list")
        .into_iter()
        .filter(|item| item.claim == "Dropped line")
        .partition(|item| item.validity.has_ended(Utc::now()));
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0].source.as_deref(), Some("guided_setup"));
    assert_eq!(ended[0].validity.valid_until, None);
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].source, None);

    // A second save must not end it again, and typing the line again makes it true again.
    store
        .save_constitution_setup(setup(&["Kept line"]))
        .expect("setup should save");
    let saved = store.list_constitution_items().expect("items");
    let again = saved.iter().find(|item| item.id == ended[0].id);
    assert_eq!(
        again.expect("item stays").validity.validity_history.len(),
        1
    );
    let other = open[0].id.clone();
    store
        .change_statement(
            &other,
            crate::models::twin::StatementChange::NoLongerTrue {
                valid_until: None,
                why: None,
            },
        )
        .expect("the other item should end");
    store
        .save_constitution_setup(setup(&["Kept line", "Dropped line"]))
        .expect("setup should save");
    assert_eq!(
        claims(&store),
        ["Dropped line", "Kept line", "Rejected line"]
    );
}

#[test]
fn a_reworded_setup_principle_outlives_the_line_it_came_from() {
    let temp_dir = tempdir().expect("temp dir should be created");
    let mut store = TwinStore::new(temp_dir.path().to_path_buf());
    store
        .save_constitution_setup(ConstitutionSetup {
            values: vec!["Family first".to_string()],
            ..ConstitutionSetup::default()
        })
        .expect("setup should save");
    let mut item = store.list_constitution_items().expect("items").remove(0);
    item.claim = "Family before career moves".to_string();
    store
        .write_constitution_file(&item)
        .expect("item should save");

    store
        .save_constitution_setup(ConstitutionSetup::default())
        .expect("setup should save");

    let items = store.list_constitution_items().expect("items");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].claim, "Family before career moves");
}

#[test]
fn reviewed_note_items_survive_a_missing_note_and_are_not_proposed_again() {
    let temp_dir = tempdir().expect("temp dir should be created");
    let mut store = TwinStore::new(temp_dir.path().to_path_buf());
    let note = |content: &str| test_note("note-1", "Working style", content, None);
    let run = |store: &mut TwinStore, notes: &[Note]| {
        store
            .run_constitution_inference_with_notes(notes)
            .expect("constitution inference should run");
        store
            .list_constitution_items()
            .expect("constitution should list")
    };

    let items = run(
        &mut store,
        &[note("I prefer short meetings with an agenda.")],
    );
    assert_eq!(items.len(), 1);
    store
        .review_constitution_item(
            &items[0].id,
            ConstitutionReviewRequest {
                action: MemoryDigestAction::Reject,
                rationale: None,
            },
        )
        .expect("review should apply");

    // An edited opening is a new claim text, but the note was already reviewed.
    let items = run(
        &mut store,
        &[note("These days I prefer short meetings with an agenda.")],
    );
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].status, ConstitutionStatus::Rejected);

    // A missing vault folder lists no notes.
    let items = run(&mut store, &[]);
    assert_eq!(items.len(), 1);
}

#[test]
fn constitution_setup_accepts_legacy_json_without_identity() {
    let setup: ConstitutionSetup = serde_json::from_str(
        r#"{
                "values": ["evidence-backed work"],
                "tastes": ["clean UX"],
                "constraints": [],
                "somatic_cues": [],
                "action_tendencies": []
            }"#,
    )
    .expect("legacy setup should parse");

    assert_eq!(setup.twin_name, None);
    assert_eq!(setup.twin_role, None);
    assert!(setup.source_boundaries.is_empty());
    assert_eq!(setup.values, vec!["evidence-backed work"]);
}

#[test]
fn save_constitution_setup_trims_identity_fields() {
    let temp_dir = tempdir().expect("temp dir should be created");
    let mut store = TwinStore::new(temp_dir.path().to_path_buf());

    let saved = store
        .save_constitution_setup(ConstitutionSetup {
            twin_name: Some("  Alex Chen  ".to_string()),
            twin_role: Some("  founder deciding from product evidence  ".to_string()),
            source_boundaries: vec![
                "  Use reviewed notes only.  ".to_string(),
                "".to_string(),
                " Uploaded interviews define domain context. ".to_string(),
            ],
            values: vec![" evidence-backed work ".to_string()],
            ..ConstitutionSetup::default()
        })
        .expect("setup should save");

    assert_eq!(saved.twin_name.as_deref(), Some("Alex Chen"));
    assert_eq!(
        saved.twin_role.as_deref(),
        Some("founder deciding from product evidence")
    );
    assert_eq!(
        saved.source_boundaries,
        vec![
            "Use reviewed notes only.".to_string(),
            "Uploaded interviews define domain context.".to_string()
        ]
    );
    assert_eq!(saved.values, vec!["evidence-backed work"]);
}

#[test]
fn constitution_inference_preserves_configured_identity() {
    let temp_dir = tempdir().expect("temp dir should be created");
    let mut store = TwinStore::new(temp_dir.path().to_path_buf());
    store
        .save_constitution_setup(ConstitutionSetup {
            twin_name: Some("Alex Chen".to_string()),
            twin_role: Some("founder deciding from product evidence".to_string()),
            source_boundaries: vec!["Use reviewed notes only.".to_string()],
            values: vec!["evidence-backed work".to_string()],
            ..ConstitutionSetup::default()
        })
        .expect("identity setup should save");

    let notes = vec![test_note(
            "interview-setup",
            "Interview: strategy",
            "### Message 1: User\n\nCan you walk us through a concrete example and how you balance innovation and stability?",
            Some("interview"),
        )];
    store
        .run_constitution_inference_with_notes(&notes)
        .expect("constitution inference should run");
    let setup = store
        .get_constitution_setup()
        .expect("setup should load after inference");

    assert_eq!(setup.twin_name.as_deref(), Some("Alex Chen"));
    assert_eq!(
        setup.twin_role.as_deref(),
        Some("founder deciding from product evidence")
    );
    assert_eq!(
        setup.source_boundaries,
        vec!["Use reviewed notes only.".to_string()]
    );
}

#[test]
fn constitution_inference_preserves_user_setup_values_and_guided_items() {
    let temp_dir = tempdir().expect("temp dir should be created");
    let mut store = TwinStore::new(temp_dir.path().to_path_buf());
    store
        .save_constitution_setup(ConstitutionSetup {
            values: vec!["Family before career moves".to_string()],
            tastes: vec!["Plain-spoken writing".to_string()],
            constraints: vec!["Never relocate abroad".to_string()],
            somatic_cues: vec!["Tight chest means slow down".to_string()],
            action_tendencies: vec!["Sleep on big decisions".to_string()],
            ..ConstitutionSetup::default()
        })
        .expect("setup should save");

    let notes = vec![test_note(
            "interview-setup",
            "Interview: strategy",
            "### Message 1: User\n\nWhat are some personal values or cultural values that drive your decisions?\n\n### Message 2: Interviewee\n\nI want work to make something better.\n\n### Message 3: User\n\nCan you walk us through a concrete example and how you balance innovation and stability?",
            Some("interview"),
        )];
    store
        .run_constitution_inference_with_notes(&notes)
        .expect("constitution inference should run");
    store
        .run_constitution_inference_with_notes(&[])
        .expect("second inference should run");

    let setup = store.get_constitution_setup().expect("setup should load");
    assert_eq!(setup.values, vec!["Family before career moves"]);
    assert!(setup.tastes.contains(&"Plain-spoken writing".to_string()));
    assert!(setup
        .constraints
        .contains(&"Never relocate abroad".to_string()));
    assert!(setup
        .somatic_cues
        .contains(&"Tight chest means slow down".to_string()));
    assert!(setup
        .action_tendencies
        .contains(&"Sleep on big decisions".to_string()));

    let guided = store
        .list_constitution_items()
        .expect("constitution should list")
        .into_iter()
        .filter(|item| item.source.as_deref() == Some("guided_setup"))
        .count();
    assert_eq!(guided, 5);
}

#[test]
fn items_and_gaps_copied_from_hidden_records_leave_the_context() {
    for state in [
        PromotionState::Private,
        PromotionState::NoTrain,
        PromotionState::Rejected,
    ] {
        let temp_dir = tempdir().expect("temp dir should be created");
        let mut store = TwinStore::new(temp_dir.path().to_path_buf());
        let record = store
            .create_user_record(UserRecordCreate {
                kind: UserRecordKind::Preference,
                content: "I value early mornings but I sleep past noon".to_string(),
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
        store
            .run_constitution_inference_with_notes(&[])
            .expect("constitution inference should run");
        let (_, _, items, gaps, ..) = store
            .select_twin_context(
                "early mornings",
                "early mornings",
                PromptTarget::default(),
                0,
            )
            .expect("context should select");
        assert_eq!((items.len(), gaps.len()), (1, 1));

        store
            .set_user_record_promotion(&record.id, state, None)
            .expect("promotion should change");
        let (_, _, items, gaps, ..) = store
            .select_twin_context(
                "early mornings",
                "early mornings",
                PromptTarget::default(),
                0,
            )
            .expect("context should select");
        assert_eq!((items.len(), gaps.len()), (0, 0));
    }
}

fn endorsed_record(store: &mut TwinStore, content: &str) -> UserRecord {
    store
        .create_user_record(UserRecordCreate {
            kind: UserRecordKind::Preference,
            content: content.to_string(),
            origin: RecordOrigin::User,
            evidence_refs: Vec::new(),
            confidence: 0.9,
            promotion_state: Some(PromotionState::Endorsed),
            valid_from: None,
            valid_until: None,
            links: Vec::new(),
            metadata: HashMap::new(),
        })
        .expect("record should be created")
}

#[test]
fn a_private_item_or_gap_hides_its_record_and_siblings_until_taken_back() {
    let temp_dir = tempdir().expect("temp dir should be created");
    let mut store = TwinStore::new(temp_dir.path().to_path_buf());
    let record = endorsed_record(&mut store, "I value early mornings but I sleep past noon");
    let visible = |store: &mut TwinStore| {
        store
            .run_constitution_inference_with_notes(&[])
            .expect("constitution inference should run");
        let stored = (
            store.list_constitution_items().expect("items").len(),
            store.list_action_gaps().expect("gaps").len(),
        );
        assert_eq!(stored, (1, 1), "inference must not copy the record again");
        let (approved, _, items, gaps, ..) = store
            .select_twin_context(
                "early mornings",
                "early mornings",
                PromptTarget::default(),
                0,
            )
            .expect("context should select");
        (approved.len(), items.len(), gaps.len())
    };
    assert_eq!(visible(&mut store), (1, 1, 1));
    let item_id = store.list_constitution_items().expect("items")[0]
        .id
        .clone();
    let gap_id = store.list_action_gaps().expect("gaps")[0].id.clone();

    for on_item in [true, false] {
        let review = |store: &mut TwinStore, action| {
            let request = ConstitutionReviewRequest {
                action,
                rationale: None,
            };
            if on_item {
                store
                    .review_constitution_item(&item_id, request)
                    .expect("review should apply");
            } else {
                store
                    .review_action_gap(&gap_id, request)
                    .expect("review should apply");
            }
        };
        for action in [MemoryDigestAction::Private, MemoryDigestAction::NoTrain] {
            review(&mut store, action);
            assert_eq!(visible(&mut store), (0, 0, 0));
            review(&mut store, MemoryDigestAction::Keep);
            assert_eq!(visible(&mut store), (1, 1, 1));
        }
    }
    let record = store
        .get_user_record(&record.id)
        .expect("record should load");
    assert_eq!(record.promotion_state, PromotionState::Endorsed);
}

#[test]
fn a_private_item_gap_or_record_hides_every_record_with_its_text() {
    for hidden in ["item", "gap", "record"] {
        let temp_dir = tempdir().expect("temp dir should be created");
        let mut store = TwinStore::new(temp_dir.path().to_path_buf());
        let text = "I value early mornings but I sleep past noon";
        let first = endorsed_record(&mut store, text);
        let second = endorsed_record(&mut store, &format!(" {text}\n"));
        store
            .run_constitution_inference()
            .expect("constitution inference should run");
        let items = store.list_constitution_items().expect("items");
        let gaps = store.list_action_gaps().expect("gaps");
        assert_eq!((items.len(), gaps.len()), (1, 1));
        for linked in [&items[0].linked_record_ids, &gaps[0].linked_record_ids] {
            assert!(linked.contains(&first.id) && linked.contains(&second.id));
        }
        let visible = |store: &mut TwinStore| {
            let (approved, _, items, gaps, ..) = store
                .select_twin_context(
                    "early mornings",
                    "early mornings",
                    PromptTarget::default(),
                    0,
                )
                .expect("context should select");
            (approved.len(), items.len(), gaps.len())
        };

        // Rejecting one of two equal records leaves the copy of the other.
        store
            .set_user_record_promotion(&second.id, PromotionState::Rejected, None)
            .expect("promotion should change");
        assert_eq!(visible(&mut store), (1, 1, 1));
        store
            .set_user_record_promotion(&second.id, PromotionState::Endorsed, None)
            .expect("promotion should change");

        let request = ConstitutionReviewRequest {
            action: MemoryDigestAction::Private,
            rationale: None,
        };
        match hidden {
            "item" => {
                store
                    .review_constitution_item(&items[0].id, request)
                    .expect("review should apply");
            }
            "gap" => {
                store
                    .review_action_gap(&gaps[0].id, request)
                    .expect("review should apply");
            }
            _ => {
                store
                    .set_user_record_promotion(&first.id, PromotionState::Private, None)
                    .expect("promotion should change");
            }
        }
        // Nothing links a record from before links were kept, or from after the last run.
        endorsed_record(&mut store, text);
        assert_eq!(visible(&mut store), (0, 0, 0), "{hidden}");
        store
            .run_constitution_inference()
            .expect("constitution inference should run");
        assert_eq!(visible(&mut store), (0, 0, 0), "{hidden} after inference");
    }
}

#[test]
fn a_private_ranking_hides_no_other_ranking_with_the_same_order() {
    let temp_dir = tempdir().expect("temp dir should be created");
    let mut store = TwinStore::new(temp_dir.path().to_path_buf());
    let rankings = [0, 1].map(|_| {
        store
            .create_user_record(UserRecordCreate {
                kind: UserRecordKind::Preference,
                // The app writes this sentence, so equal ones are different rankings.
                content: "Preference ranking recorded: 1. Claude > 2. GPT".to_string(),
                origin: RecordOrigin::User,
                evidence_refs: Vec::new(),
                confidence: 0.9,
                promotion_state: Some(PromotionState::Endorsed),
                valid_from: None,
                valid_until: None,
                links: Vec::new(),
                metadata: HashMap::from([("feedback_type".to_string(), json!("ranking"))]),
            })
            .expect("record should be created")
    });
    store
        .run_constitution_inference()
        .expect("constitution inference should run");
    assert!(store.list_constitution_items().expect("items").is_empty());

    // Earlier versions made an item from the first of them.
    let item = store
        .create_constitution_item(ConstitutionItemCreate {
            claim: rankings[0].content.clone(),
            dimension: "value".to_string(),
            scope: Vec::new(),
            priority: 0.9,
            confidence: 0.9,
            status: ConstitutionStatus::Active,
            evidence_refs: Vec::new(),
            tensions: Vec::new(),
            linked_record_ids: vec![rankings[0].id.clone()],
            source: Some("constitution_inference".to_string()),
        })
        .expect("item should be created");
    store
        .run_constitution_inference()
        .expect("constitution inference should run");
    let other_ranking = |store: &mut TwinStore| {
        let (approved, ..) = store
            .select_twin_context(
                "preference ranking",
                "preference ranking",
                PromptTarget::default(),
                0,
            )
            .expect("context should select");
        let ids = approved.iter().map(|record| record.id.as_str());
        assert_eq!(ids.collect::<Vec<_>>(), [rankings[1].id.as_str()]);
    };

    store
        .set_user_record_promotion(&rankings[0].id, PromotionState::Private, None)
        .expect("promotion should change");
    other_ranking(&mut store);
    store
        .set_user_record_promotion(&rankings[0].id, PromotionState::Endorsed, None)
        .expect("promotion should change");
    let request = ConstitutionReviewRequest {
        action: MemoryDigestAction::Private,
        rationale: None,
    };
    store
        .review_constitution_item(&item.id, request)
        .expect("review should apply");
    other_ranking(&mut store);
}

#[test]
fn a_hidden_copy_does_not_keep_the_same_text_from_a_new_source_away() {
    for from_setup in [true, false] {
        let temp_dir = tempdir().expect("temp dir should be created");
        let mut store = TwinStore::new(temp_dir.path().to_path_buf());
        let claim = "I value early mornings";
        let record = endorsed_record(&mut store, claim);
        store
            .run_constitution_inference()
            .expect("constitution inference should run");
        store
            .set_user_record_promotion(&record.id, PromotionState::Rejected, None)
            .expect("promotion should change");

        // The second round must find the visible item and leave it alone.
        for _ in 0..2 {
            if from_setup {
                store
                    .save_constitution_setup(ConstitutionSetup {
                        values: vec![claim.to_string()],
                        ..ConstitutionSetup::default()
                    })
                    .expect("setup should save");
            } else {
                endorsed_record(&mut store, claim);
            }
            store
                .run_constitution_inference()
                .expect("constitution inference should run");
            let (_, _, items, ..) = store
                .select_twin_context(claim, claim, PromptTarget::default(), 0)
                .expect("context should select");
            assert_eq!(items.len(), 1, "from_setup: {from_setup}");
        }
    }
}

#[test]
fn a_softened_interview_finding_survives_a_missing_note() {
    let temp_dir = tempdir().expect("temp dir should be created");
    let mut store = TwinStore::new(temp_dir.path().to_path_buf());
    let notes = [test_note(
            "interview-1",
            "Interview",
            "### Message 1: User\n\nWhat do you need?\n\n### Message 2: Interviewee\n\nI need to see a working demo before I trust the system.",
            Some("interview"),
        )];
    store
        .run_constitution_inference_with_notes(&notes)
        .expect("constitution inference should run");
    let record = store.list_user_records().expect("records should list")[0].clone();
    store
        .set_user_record_promotion(&record.id, PromotionState::Candidate, None)
        .expect("promotion should change");
    store
        .update_user_record(
            &record.id,
            crate::models::twin::UserRecordUpdate {
                confidence: Some(0.4),
                ..Default::default()
            },
        )
        .expect("record should update");

    // A missing vault folder lists no notes.
    for notes in [&[][..], &notes] {
        store
            .run_constitution_inference_with_notes(notes)
            .expect("constitution inference should run");
        let records = store.list_user_records().expect("records should list");
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].confidence, 0.4);
    }
}

#[test]
fn a_decision_does_not_see_its_own_outcome_as_an_action_gap() {
    let temp_dir = tempdir().expect("temp dir should be created");
    let mut store = TwinStore::new(temp_dir.path().to_path_buf());
    store
        .record_decision_episode(DecisionEpisodeCreate {
            id: "decision-1".to_string(),
            session_id: "session-1".to_string(),
            tile_id: "tile-1".to_string(),
            decision: "Which city?".to_string(),
            options: vec!["Oslo".to_string(), "Lisbon".to_string()],
            stakes: None,
            initial_leaning: Some("Oslo".to_string()),
            review_date: None,
            primitive_assessment: PrimitiveDecisionAssessment::default(),
            context_version: None,
            repeat_of: None,
        })
        .expect("episode should persist");
    store
        .update_decision_outcome(
            "decision-1",
            DecisionOutcomeUpdate {
                chosen_option: Some("Lisbon".to_string()),
                ..DecisionOutcomeUpdate::default()
            },
        )
        .expect("outcome should persist");
    store
        .run_constitution_inference()
        .expect("constitution inference should run");

    let mut gaps_for = |episode_id| {
        let target = PromptTarget {
            episode_id,
            ..Default::default()
        };
        store
            .select_twin_context("Oslo or Lisbon", "Oslo or Lisbon", target, 0)
            .expect("context should select")
            .3
    };
    assert_eq!(
        gaps_for(Some("decision-2"))[0].revealed_behavior,
        "Chosen option: Lisbon"
    );
    assert!(gaps_for(Some("decision-1")).is_empty());
}

#[test]
fn action_gaps_come_from_the_users_words_not_a_judged_prompt() {
    let temp_dir = tempdir().expect("temp dir should be created");
    let mut store = TwinStore::new(temp_dir.path().to_path_buf());
    let sentence = "Should I take the job but stay in Singapore";
    for feedback_type in ["accept", "reject", "ranking", "correction"] {
        store
            .create_user_record(UserRecordCreate {
                kind: UserRecordKind::Preference,
                content: format!("{feedback_type}: {sentence}"),
                origin: RecordOrigin::User,
                evidence_refs: Vec::new(),
                confidence: 0.9,
                promotion_state: Some(PromotionState::Candidate),
                valid_from: None,
                valid_until: None,
                links: Vec::new(),
                metadata: HashMap::from([("feedback_type".to_string(), json!(feedback_type))]),
            })
            .expect("record should be created");
    }

    store
        .run_constitution_inference()
        .expect("constitution inference should run");

    let gaps = store.list_action_gaps().expect("gaps should list");
    let stated = gaps
        .iter()
        .map(|gap| gap.stated_value.as_str())
        .collect::<Vec<_>>();
    assert_eq!(stated, ["correction: Should I take the job"]);
}

#[test]
fn action_gap_split_keeps_text_whose_lowercase_is_longer() {
    assert_eq!(
        split_action_gap_claim("İİİ early starts BUT ışık late nights"),
        Some((
            "İİİ early starts".to_string(),
            "ışık late nights".to_string()
        ))
    );
}

#[test]
fn only_endorsed_records_become_active_constitution_items() {
    let mut record = UserRecord {
        id: "r1".to_string(),
        kind: UserRecordKind::Preference,
        content: "Prefers exact commands".to_string(),
        evidence_refs: vec![
            EvidenceRef {
                trace_id: "t".to_string(),
                event_id: "e".to_string(),
                session_id: "s".to_string(),
                tile_id: None,
                model_id: None,
                note: None,
                source_type: None,
                source_id: None,
                source_label: None,
                excerpt: None,
                speaker_role: None,
            };
            REVIEW_SUPPORT_COUNT
        ],
        confidence: 0.9,
        origin: RecordOrigin::Inferred,
        promotion_state: PromotionState::Candidate,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        validity: Validity::default(),
        links: Vec::new(),
        metadata: HashMap::new(),
    };
    assert_eq!(
        constitution_status_from_record(&record),
        ConstitutionStatus::Candidate
    );
    record.promotion_state = PromotionState::Endorsed;
    assert_eq!(
        constitution_status_from_record(&record),
        ConstitutionStatus::Active
    );
}

#[test]
fn claims_from_a_saved_canvas_have_no_canvas_markers() {
    let temp_dir = tempdir().expect("temp dir should be created");
    let mut store = TwinStore::new(temp_dir.path().to_path_buf());
    let content = crate::services::canvas_block::wrap("I prefer trains over planes.");

    store
        .run_constitution_inference_with_notes(&[test_note("c", "Canvas", &content, None)])
        .unwrap();

    let items = store.list_constitution_items().unwrap();
    assert_eq!(items.len(), 1);
    let saved = serde_json::to_string(&items).unwrap();
    assert!(!saved.contains("GRAFYN"), "{saved}");
}
