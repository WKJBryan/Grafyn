use super::super::decisions::parse_twin_prediction;
use super::*;
use crate::models::note::Note;
use crate::models::twin::{
    ConstitutionReviewRequest, ConstitutionSetup, DecisionEpisodeCreate, DecisionOutcomeUpdate,
    ExportBundle, MemoryDigestAction, PrimitiveDecisionAssessment, TwinExportRequest,
    UserRecordKind,
};
use chrono::{Duration, TimeZone};
use serde_json::Value;
use tempfile::{tempdir, TempDir};

const OLD: &str = "I value quiet mornings but I sleep past noon";
const WHY: &str = "  The baby wakes at six,\nand I like it now. ";

fn new_store() -> (TempDir, TwinStore) {
    let dir = tempdir().expect("temp dir");
    let store = TwinStore::new(dir.path().to_path_buf());
    (dir, store)
}

fn add_record(store: &mut TwinStore, content: &str, state: PromotionState) -> String {
    store
        .create_user_record(UserRecordCreate {
            kind: UserRecordKind::Preference,
            content: content.to_string(),
            evidence_refs: Vec::new(),
            confidence: 0.9,
            origin: RecordOrigin::User,
            promotion_state: Some(state),
            valid_from: None,
            valid_until: None,
            links: Vec::new(),
            metadata: HashMap::new(),
        })
        .expect("record")
        .id
}

fn day(day: u32) -> Option<DateTime<Utc>> {
    Some(Utc.with_ymd_and_hms(2026, 3, day, 0, 0, 0).unwrap())
}

fn ended(valid_until: Option<DateTime<Utc>>, why: Option<&str>) -> StatementChange {
    StatementChange::NoLongerTrue {
        valid_until,
        why: why.map(str::to_string),
    }
}

fn replaced_by_text(
    text: &str,
    changed_on: Option<DateTime<Utc>>,
    why: Option<&str>,
) -> StatementChange {
    StatementChange::Replaced {
        changed_on,
        why: why.map(str::to_string),
        new_text: Some(text.to_string()),
        statement_id: None,
    }
}

fn replaced_by_id(id: &str, changed_on: Option<DateTime<Utc>>) -> StatementChange {
    StatementChange::Replaced {
        changed_on,
        why: None,
        new_text: None,
        statement_id: Some(id.to_string()),
    }
}

/// Every id a prompt would use as a current view.
fn current_ids(store: &mut TwinStore, query: &str) -> Vec<String> {
    let (approved, candidates, items, gaps, ..) = store
        .select_twin_context(query, query, None, 0)
        .expect("context");
    let records = approved.into_iter().chain(candidates).map(|r| r.id);
    records
        .chain(items.into_iter().map(|item| item.id))
        .chain(gaps.into_iter().map(|gap| gap.id))
        .collect()
}

fn changes_for(store: &mut TwinStore, query: &str) -> Vec<BeliefChange> {
    let (.., changes) = store
        .select_twin_context(query, query, None, 0)
        .expect("context");
    changes
}

fn export(store: &mut TwinStore) -> ExportBundle {
    store
        .export_bundle(TwinExportRequest::default())
        .expect("export")
}

fn rows(path: &str) -> Vec<Value> {
    std::fs::read_to_string(path)
        .expect("file")
        .lines()
        .map(|line| serde_json::from_str(line).expect("row"))
        .collect()
}

fn files_containing(bundle: &ExportBundle, text: &str) -> Vec<String> {
    let mut names = std::fs::read_dir(&bundle.output_dir)
        .expect("bundle dir")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| {
            let content = std::fs::read_to_string(path).expect("file");
            content.contains(text)
        })
        .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    names.sort();
    names
}

#[test]
fn an_ended_record_and_its_copies_leave_the_prompt_and_stay_in_history() {
    let (dir, mut store) = new_store();
    let id = add_record(&mut store, OLD, PromotionState::Endorsed);
    let copy = add_record(
        &mut store,
        "i value quiet  mornings but I sleep past noon",
        PromotionState::Candidate,
    );
    store.run_constitution_inference().expect("inference");
    // Two records, one item and one gap.
    assert_eq!(current_ids(&mut store, "quiet mornings").len(), 4);
    let review = store.get_twin_review().expect("review");
    assert!(review.iter().all(|entry| entry.copies == 2));

    let changed = store.change_statement(&id, ended(None, None)).unwrap();

    assert_eq!(changed, 3);
    // From disk, so the saved files say the same.
    let mut store = TwinStore::new(dir.path().to_path_buf());
    assert!(current_ids(&mut store, "quiet mornings").is_empty());
    assert!(changes_for(&mut store, "quiet mornings").is_empty());
    let review = store.get_twin_review().expect("review");
    assert_eq!(review.len(), 2);
    assert!(review.iter().all(|entry| entry.has_ended));
    assert!(review.iter().any(|entry| entry.record.id == copy));
    let items = store.list_constitution_for_review().expect("items");
    assert!(items.iter().all(|item| item.has_ended));
}

#[test]
fn a_statement_is_true_from_its_start_until_its_end() {
    let validity = Validity {
        valid_from: day(4),
        valid_until: day(8),
        ..Default::default()
    };
    for (date, seconds, is_current, has_ended) in [
        (4, -1, false, false),
        (4, 0, true, false),
        (8, -1, true, false),
        (8, 0, false, true),
    ] {
        let now = day(date).unwrap() + Duration::seconds(seconds);
        assert_eq!(validity.is_current(now), is_current, "{now}");
        assert_eq!(validity.has_ended(now), has_ended, "{now}");
    }
}

#[test]
fn unknown_dates_stay_unknown_and_old_files_stay_true() {
    let (dir, mut store) = new_store();
    let id = add_record(&mut store, OLD, PromotionState::Endorsed);
    store.run_constitution_inference().expect("inference");
    let item = store.list_constitution_items().unwrap().remove(0);
    for path in [
        dir.path().join("records").join(format!("{id}.json")),
        store.constitution_file_path(&item.id),
    ] {
        let mut old_file: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        for key in ["valid_from", "valid_until", "validity_history"] {
            old_file.as_object_mut().unwrap().remove(key).expect(key);
        }
        std::fs::write(&path, old_file.to_string()).unwrap();
    }

    let mut store = TwinStore::new(dir.path().to_path_buf());
    let ids = current_ids(&mut store, "quiet mornings");
    assert!(ids.contains(&id) && ids.contains(&item.id), "{ids:?}");

    store.change_statement(&id, ended(None, Some(" "))).unwrap();
    let mut store = TwinStore::new(dir.path().to_path_buf());
    let record = store.get_user_record(&id).unwrap();
    assert_eq!(record.validity.valid_from, None);
    assert_eq!(record.validity.valid_until, None);
    assert_eq!(record.validity.last().unwrap().why, None);
    assert!(current_ids(&mut store, "quiet mornings").is_empty());

    let bundle = export(&mut store);
    let row = &rows(&bundle.approved_user_records.path)[0];
    assert_eq!(row["valid_from"], Value::Null);
    assert_eq!(row["valid_until"], Value::Null);
    assert_eq!(row["is_current"], false);
    assert_eq!(row["validity_history"][0]["ended"], true);
}

#[test]
fn a_typed_replacement_shares_the_date_and_keeps_the_reason_word_for_word() {
    let (_dir, mut store) = new_store();
    let id = add_record(&mut store, OLD, PromotionState::Endorsed);
    store.run_constitution_inference().expect("inference");

    store
        .change_statement(
            &id,
            replaced_by_text("Early mornings are the best time", day(4), Some(WHY)),
        )
        .unwrap();

    let old = store.get_user_record(&id).unwrap();
    let new_id = old.validity.replaced_by().expect("replacement").to_string();
    let new = store.get_user_record(&new_id).unwrap();
    assert_eq!(old.content, OLD);
    assert_eq!(old.validity.valid_until, day(4));
    assert_eq!(old.validity.last().unwrap().why.as_deref(), Some(WHY));
    assert_eq!(new.validity.valid_from, day(4));
    assert_eq!(new.promotion_state, PromotionState::Endorsed);
    assert_eq!(new.links[0].relation, RecordLinkType::Supersedes);
    assert_eq!(new.links[0].target_record_id, id);
    let ids = current_ids(&mut store, "mornings");
    assert_eq!(ids.len(), 2, "the new record and its item: {ids:?}");
    assert!(ids.contains(&new_id));

    let changes = changes_for(&mut store, "mornings");
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].old_text, OLD);
    assert_eq!(changes[0].new_id.as_ref(), Some(&new_id));
    assert!(changes[0].new_is_current);

    // Open again: both are true, and the link that said otherwise is gone.
    store
        .change_statement(&id, StatementChange::StillTrue { valid_from: None })
        .unwrap();
    assert!(current_ids(&mut store, "mornings").contains(&id));
    assert!(store.get_user_record(&new_id).unwrap().links.is_empty());
    assert!(changes_for(&mut store, "mornings").is_empty());
}

#[test]
fn a_picked_replacement_must_be_true_now_and_counts_as_endorsed() {
    let (_dir, mut store) = new_store();
    let id = add_record(&mut store, OLD, PromotionState::Endorsed);
    let gone = add_record(&mut store, "I like noon", PromotionState::Endorsed);
    store.change_statement(&gone, ended(None, None)).unwrap();
    let new = add_record(&mut store, "I like dawn", PromotionState::Candidate);

    assert!(store
        .change_statement(&id, replaced_by_id(&gone, None))
        .is_err());
    assert!(store
        .change_statement(&id, replaced_by_id(&id, None))
        .is_err());
    assert!(store
        .change_statement(&id, replaced_by_text(OLD, None, None))
        .is_err());
    assert!(store
        .change_statement(&id, replaced_by_text(" ", None, None))
        .is_err());
    assert!(store
        .get_user_record(&id)
        .unwrap()
        .validity
        .last()
        .is_none());

    store
        .change_statement(&id, replaced_by_id(&new, day(4)))
        .unwrap();
    let record = store.get_user_record(&new).unwrap();
    assert_eq!(record.promotion_state, PromotionState::Endorsed);
    assert_eq!(record.validity.valid_from, day(4));

    // The reason can come later, also when the new one has ended since. Grafyn learned the
    // change itself the first time.
    let learned = store.get_user_record(&id).unwrap();
    let learned = learned.validity.last_recorded_at();
    store.change_statement(&new, ended(day(9), None)).unwrap();
    store
        .change_statement(
            &id,
            StatementChange::Replaced {
                changed_on: day(4),
                why: Some("Dawn is quiet".to_string()),
                new_text: None,
                statement_id: Some(new.clone()),
            },
        )
        .unwrap();
    let changes = changes_for(&mut store, "dawn");
    assert_eq!(changes.len(), 1);
    assert!(!changes[0].new_is_current);
    assert_eq!(Some(changes[0].recorded_at), learned);
    assert!(current_ids(&mut store, "dawn").is_empty());
}

#[test]
fn future_dates_wait_and_an_end_before_the_start_is_refused() {
    let (_dir, mut store) = new_store();
    let id = add_record(&mut store, OLD, PromotionState::Endorsed);
    store.run_constitution_inference().expect("inference");
    store
        .change_statement(&id, StatementChange::StillTrue { valid_from: day(8) })
        .unwrap();
    assert!(store.change_statement(&id, ended(day(7), None)).is_err());
    assert_eq!(
        store
            .get_user_record(&id)
            .unwrap()
            .validity
            .validity_history
            .len(),
        1
    );

    let tomorrow = Some(Utc::now() + Duration::days(1));
    store
        .change_statement(&id, replaced_by_text("I like dawn", tomorrow, Some("Work")))
        .unwrap();
    let ids = current_ids(&mut store, "quiet mornings dawn");
    assert_eq!(
        ids.len(),
        3,
        "the old record, its item and its gap: {ids:?}"
    );
    assert!(ids.contains(&id));
    assert!(changes_for(&mut store, "dawn").is_empty());
}

#[test]
fn an_old_prediction_does_not_see_a_later_change() {
    let (_dir, mut store) = new_store();
    let id = add_record(&mut store, OLD, PromotionState::Endorsed);
    store
        .record_decision_episode(DecisionEpisodeCreate {
            id: "decision-1".to_string(),
            session_id: "session-1".to_string(),
            tile_id: "tile-1".to_string(),
            decision: "Take the early shift?".to_string(),
            options: vec!["Yes".to_string(), "No".to_string()],
            stakes: None,
            initial_leaning: None,
            review_date: None,
            primitive_assessment: PrimitiveDecisionAssessment::default(),
            context_version: None,
            repeat_of: None,
        })
        .unwrap();
    let options = ["Yes".to_string(), "No".to_string()];
    let draft = parse_twin_prediction(
        r#"{"predicted_option": "No", "rationale": "sleeps past noon"}"#,
        &options,
    );
    store
        .attach_prediction(
            "decision-1",
            None,
            draft,
            "test/model",
            "ctx-test",
            None,
            None,
            None,
            std::slice::from_ref(&id),
        )
        .unwrap();
    store
        .update_decision_outcome(
            "decision-1",
            DecisionOutcomeUpdate {
                chosen_option: Some("No".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
    let before = rows(&export(&mut store).decision_episodes.path);

    store
        .change_statement(&id, replaced_by_text("I like dawn", day(4), Some(WHY)))
        .unwrap();

    let bundle = export(&mut store);
    let after = rows(&bundle.decision_episodes.path);
    assert_eq!(before, after);
    let prediction = &after[0]["twin_prediction"];
    assert_eq!(prediction["context_refs"][0], id.as_str());
    let records = rows(&bundle.approved_user_records.path);
    let old = records.iter().find(|row| row["id"] == id.as_str()).unwrap();
    assert_eq!(old["content"], OLD);
    let at = |value: &Value| value.as_str().unwrap().parse::<DateTime<Utc>>().unwrap();
    assert!(at(&old["validity_history"][0]["recorded_at"]) > at(&prediction["sealed_at"]));
}

#[test]
fn a_private_statement_hides_the_same_after_it_ends_and_hides_its_replacement() {
    for (state, action) in [
        (PromotionState::Private, MemoryDigestAction::Private),
        (PromotionState::NoTrain, MemoryDigestAction::NoTrain),
    ] {
        // Private by its own state, and only by its Constitution copy.
        for by_copy in [false, true] {
            let (_dir, mut store) = new_store();
            let id = add_record(&mut store, OLD, PromotionState::Endorsed);
            add_record(&mut store, OLD, PromotionState::Candidate);
            store.run_constitution_inference().expect("inference");
            if by_copy {
                let item = store.list_constitution_items().unwrap().remove(0);
                let request = ConstitutionReviewRequest {
                    action: action.clone(),
                    rationale: None,
                };
                store.review_constitution_item(&item.id, request).unwrap();
            } else {
                store
                    .set_user_record_promotion(&id, state.clone(), None)
                    .unwrap();
            }
            let hidden = |store: &mut TwinStore| {
                let items = store.list_constitution_items().unwrap();
                let gaps = store.list_action_gaps().unwrap();
                store.private_ids(&items, &gaps).unwrap()
            };
            let before = hidden(&mut store);

            store
                .change_statement(
                    &id,
                    replaced_by_text("Secret dawn walks", day(4), Some("Secret reason")),
                )
                .unwrap();

            assert!(before.is_subset(&hidden(&mut store)));
            let old = store.get_user_record(&id).unwrap();
            let new_id = old.validity.replaced_by().unwrap().to_string();
            let new = store.get_user_record(&new_id).unwrap();
            assert_eq!(new.promotion_state, state);
            assert!(current_ids(&mut store, "secret dawn quiet mornings").is_empty());
            assert!(changes_for(&mut store, "secret dawn quiet mornings").is_empty());
            let bundle = export(&mut store);
            for text in ["quiet", "Secret", &id, &new_id] {
                assert_eq!(files_containing(&bundle, text), Vec::<String>::new());
            }
            let manifest: Value =
                serde_json::from_slice(&std::fs::read(&bundle.manifest_path).unwrap()).unwrap();
            assert_eq!(manifest["excluded_counts"]["belief_changes"], 1);
        }
    }
}

#[test]
fn a_replacement_made_private_later_takes_the_change_and_its_reason_with_it() {
    let (_dir, mut store) = new_store();
    let id = add_record(&mut store, OLD, PromotionState::Endorsed);
    store
        .change_statement(
            &id,
            replaced_by_text("Secret dawn walks", None, Some("Secret reason")),
        )
        .unwrap();
    let old = store.get_user_record(&id).unwrap();
    let new_id = old.validity.replaced_by().unwrap().to_string();
    store
        .set_user_record_promotion(&new_id, PromotionState::Private, None)
        .unwrap();

    assert!(changes_for(&mut store, "secret dawn quiet mornings").is_empty());
    let bundle = export(&mut store);
    assert_eq!(bundle.belief_changes.count, 0);
    assert_eq!(bundle.approved_user_records.count, 1);
    for text in ["Secret", &new_id] {
        assert_eq!(files_containing(&bundle, text), Vec::<String>::new());
    }
}

#[test]
fn a_change_exports_once_with_its_reason_in_the_stricter_split() {
    let (_dir, mut store) = new_store();
    let mut pairs = Vec::new();
    for index in 0..40 {
        let id = add_record(
            &mut store,
            &format!("Old view {index}"),
            PromotionState::Endorsed,
        );
        pairs.push(id);
    }
    store.run_constitution_inference().expect("inference");
    let split_files = |bundle: &ExportBundle| {
        let mut split_of = HashMap::new();
        for (name, file) in [
            ("train", &bundle.train),
            ("eval", &bundle.eval),
            ("holdout", &bundle.holdout),
        ] {
            for row in rows(&file.path) {
                split_of.insert(row["id"].as_str().unwrap().to_string(), name);
            }
        }
        split_of
    };
    let before = split_files(&export(&mut store));
    for (index, id) in pairs.iter().enumerate() {
        let why = format!("Reason {index}.");
        store
            .change_statement(
                id,
                replaced_by_text(&format!("New view {index}"), day(4), Some(&why)),
            )
            .unwrap();
    }

    let bundle = export(&mut store);
    let after = split_files(&bundle);
    for (id, split) in &before {
        assert_eq!(after.get(id), Some(split), "a record changed its split");
    }
    let changes = rows(&bundle.belief_changes.path);
    assert_eq!(changes.len(), 40, "one row per change, not per copy");
    let rank = |split: &str| {
        ["train", "eval", "holdout"]
            .iter()
            .position(|s| *s == split)
    };
    for change in &changes {
        let old = after[change["old_id"].as_str().unwrap()];
        let new = after[change["new_id"].as_str().unwrap()];
        let split = change["split"].as_str().unwrap();
        assert_eq!(rank(split), rank(old).max(rank(new)));
        assert!(change["why"].as_str().unwrap().starts_with("Reason"));
    }
    assert_eq!(
        files_containing(&bundle, "Reason "),
        ["belief_changes.jsonl"]
    );
    let manifest: Value =
        serde_json::from_slice(&std::fs::read(&bundle.manifest_path).unwrap()).unwrap();
    assert_eq!(manifest["ended_user_records"], 40);
}

#[test]
fn only_fitting_changes_with_a_reason_reach_the_prompt() {
    let (_dir, mut store) = new_store();
    let mut add = |text: &str, why: Option<&str>| {
        let id = add_record(&mut store, text, PromotionState::Endorsed);
        store.change_statement(&id, ended(None, why)).unwrap();
        id
    };
    let fits = add("Trains are slow", Some("I tried a night train"));
    add("Trains are loud", None);
    add("Coffee is bitter", Some("Better beans"));
    let rejected = add("Trains are late", Some("They were on time"));
    store
        .set_user_record_promotion(&rejected, PromotionState::Rejected, None)
        .unwrap();

    let changes = changes_for(&mut store, "take the trains");
    let ids = changes.iter().map(|c| c.old_id.clone()).collect::<Vec<_>>();
    assert_eq!(ids, [fits]);
    assert_eq!(changes[0].new_id, None);

    for index in 0..4 {
        let id = add_record(
            &mut store,
            &format!("Trains view {index}"),
            PromotionState::Endorsed,
        );
        store
            .change_statement(&id, ended(None, Some("Reason")))
            .unwrap();
    }
    assert_eq!(changes_for(&mut store, "take the trains").len(), 3);
}

fn note(id: &str, content: &str) -> Note {
    Note {
        id: id.to_string(),
        title: id.to_string(),
        content: content.to_string(),
        relative_path: format!("{id}.md"),
        ..Default::default()
    }
}

#[test]
fn inference_neither_revives_nor_deletes_an_ended_statement() {
    let (_dir, mut store) = new_store();
    let notes = [note("n1", "I prefer trains over planes.")];
    store.run_constitution_inference_with_notes(&notes).unwrap();
    let item = store.list_constitution_items().unwrap().remove(0);
    assert_eq!(item.status, ConstitutionStatus::Candidate);
    store.change_statement(&item.id, ended(None, None)).unwrap();

    store.run_constitution_inference_with_notes(&notes).unwrap();
    store.run_constitution_inference().unwrap();
    let items = store.list_constitution_items().unwrap();
    assert_eq!(items.len(), 1);
    assert!(!items[0].validity.is_current(Utc::now()));
}

#[test]
fn a_belief_that_is_true_again_is_a_new_record_and_the_old_period_stays_closed() {
    let (_dir, mut store) = new_store();
    let first = add_record(&mut store, OLD, PromotionState::Endorsed);
    store.run_constitution_inference().unwrap();
    store.change_statement(&first, ended(day(4), None)).unwrap();
    let again = add_record(&mut store, OLD, PromotionState::Endorsed);
    store.run_constitution_inference().unwrap();
    let ids = current_ids(&mut store, "quiet mornings");
    assert_eq!(ids.len(), 3, "record, new item and gap: {ids:?}");
    assert!(ids.contains(&again) && !ids.contains(&first));

    // A reason for the old period must not touch the new record.
    let changed = store
        .change_statement(&first, ended(day(4), Some("New job")))
        .unwrap();
    assert_eq!(changed, 2);
    assert_eq!(current_ids(&mut store, "quiet mornings").len(), 3);
}

#[test]
fn setup_lines_follow_the_principles_that_came_from_them() {
    let (_dir, mut store) = new_store();
    let setup = ConstitutionSetup {
        values: vec!["Family first".to_string(), "Honest work".to_string()],
        ..ConstitutionSetup::default()
    };
    store.save_constitution_setup(setup).unwrap();
    let id = |store: &TwinStore, claim: &str| {
        let items = store.list_constitution_items().unwrap();
        let item = items.into_iter().find(|item| item.claim == claim);
        item.expect(claim).id
    };
    let family = id(&store, "Family first");

    store
        .change_statement(&family, replaced_by_text("Friends and family", None, None))
        .unwrap();
    let lines = store.get_constitution_setup().unwrap().values;
    assert_eq!(lines, ["Friends and family", "Honest work"]);

    let honest = id(&store, "Honest work");
    store.change_statement(&honest, ended(None, None)).unwrap();
    let setup = store.get_constitution_setup().unwrap();
    assert_eq!(setup.values, ["Friends and family"]);

    // Saving the form as it is now changes nothing.
    store.save_constitution_setup(setup).unwrap();
    let items = store.list_constitution_items().unwrap();
    assert_eq!(items.len(), 3);
    let current = items.iter().filter(|i| i.validity.is_current(Utc::now()));
    let current = current.map(|i| i.claim.as_str()).collect::<Vec<_>>();
    assert_eq!(current, ["Friends and family"]);

    store
        .change_statement(&honest, StatementChange::StillTrue { valid_from: None })
        .unwrap();
    let lines = store.get_constitution_setup().unwrap().values;
    assert_eq!(lines, ["Friends and family", "Honest work"]);
}

#[test]
fn an_ended_record_asks_for_no_review() {
    let (_dir, mut store) = new_store();
    let event = store
        .append_trace_event(
            "session-1",
            crate::models::twin::TraceEventType::InsightCaptured,
            serde_json::json!({}),
        )
        .unwrap();
    let record = store
        .create_user_record(UserRecordCreate {
            kind: UserRecordKind::Preference,
            content: OLD.to_string(),
            evidence_refs: vec![crate::models::twin::EvidenceRef {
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
            origin: RecordOrigin::User,
            promotion_state: Some(PromotionState::Candidate),
            valid_from: None,
            valid_until: None,
            links: Vec::new(),
            metadata: HashMap::new(),
        })
        .unwrap();
    assert_eq!(store.list_memory_digest().unwrap().len(), 1);
    store
        .change_statement(&record.id, ended(None, None))
        .unwrap();
    assert!(store.list_memory_digest().unwrap().is_empty());
}
