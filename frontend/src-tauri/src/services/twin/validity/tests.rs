use super::super::decisions::parse_twin_prediction;
use super::*;
use crate::models::note::Note;
use crate::models::twin::{
    CaseQuote, ConstitutionReviewRequest, ConstitutionSetup, DecisionEpisodeCreate,
    DecisionOutcomeUpdate, ExportBundle, MemoryDigestAction, PrimitiveDecisionAssessment,
    PromptTarget, RecordedChoice, RecordedPick, TraceEventType, TwinExportRequest, UserRecordKind,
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
        .select_twin_context(query, query, PromptTarget::default(), 0)
        .expect("context");
    let records = approved.into_iter().chain(candidates).map(|r| r.id);
    records
        .chain(items.into_iter().map(|item| item.id))
        .chain(gaps.into_iter().map(|gap| gap.id))
        .collect()
}

fn changes_for(store: &mut TwinStore, query: &str) -> Vec<BeliefChange> {
    let (.., changes) = store
        .select_twin_context(query, query, PromptTarget::default(), 0)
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
    let paths = [
        dir.path().join("records").join(format!("{id}.json")),
        store.constitution_file_path(&item.id),
    ];
    let make_old = |change: &dyn Fn(&mut Value)| {
        for path in &paths {
            let mut file: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            change(&mut file);
            std::fs::write(path, file.to_string()).unwrap();
        }
    };
    make_old(&|file| {
        for key in ["valid_from", "valid_until", "validity_history"] {
            file.as_object_mut().unwrap().remove(key).expect(key);
        }
    });

    let mut store = TwinStore::new(dir.path().to_path_buf());
    let ids = current_ids(&mut store, "quiet mornings");
    assert!(ids.contains(&id) && ids.contains(&item.id), "{ids:?}");

    store.change_statement(&id, ended(None, Some(" "))).unwrap();
    // The first version of the history did not mark lines that were taken out of Setup. Such
    // an entry reads as a normal close.
    make_old(&|file| {
        let entry = file["validity_history"][0].as_object_mut().unwrap();
        entry.remove("removed_from_setup").expect("the mark");
    });
    let mut store = TwinStore::new(dir.path().to_path_buf());
    let items = store.list_constitution_items().unwrap();
    assert!(items[0].validity.has_ended(Utc::now()));
    assert!(!items[0].validity.was_removed_from_setup());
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
                store.private_ids(&items, &gaps).unwrap().ids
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

fn save_lines(store: &mut TwinStore, values: &[&str]) {
    let mut setup = store.get_constitution_setup().unwrap();
    setup.values = values.iter().map(|line| line.to_string()).collect();
    store.save_constitution_setup(setup).unwrap();
}

/// Save Setup with only the name changed, as the form does it: one box per list, one entry
/// per line.
fn save_setup_again(store: &mut TwinStore) {
    let mut setup = store.get_constitution_setup().unwrap();
    setup.twin_name = Some("Alex".to_string());
    for list in [
        &mut setup.values,
        &mut setup.tastes,
        &mut setup.constraints,
        &mut setup.somatic_cues,
        &mut setup.action_tendencies,
    ] {
        *list = list.join("\n").lines().map(str::to_string).collect();
    }
    store.save_constitution_setup(setup).unwrap();
}

fn items_with(store: &TwinStore, claim: &str) -> Vec<ConstitutionItem> {
    let mut items = store.list_constitution_items().unwrap();
    items.retain(|item| item.claim == claim);
    items.sort_by_key(|item| item.created_at);
    items
}

fn current_items(store: &TwinStore) -> Vec<String> {
    let mut items = store.list_constitution_items().unwrap();
    items.retain(|item| item.validity.is_current(Utc::now()));
    let mut claims = items.into_iter().map(|i| i.claim).collect::<Vec<_>>();
    claims.sort();
    claims
}

fn review(store: &mut TwinStore, item_id: &str, action: MemoryDigestAction) {
    let request = ConstitutionReviewRequest {
        action,
        rationale: None,
    };
    store.review_constitution_item(item_id, request).unwrap();
}

fn promote(store: &mut TwinStore, id: &str, state: PromotionState) {
    store.set_user_record_promotion(id, state, None).unwrap();
}

/// What the form sends when only a reason is added to a saved change.
fn add_reason(store: &mut TwinStore, id: &str, why: &str) -> Result<usize> {
    let items = store.list_constitution_items().unwrap();
    let item = items.into_iter().find(|item| item.id == id);
    let validity = item.map(|item| item.validity);
    let validity = validity.unwrap_or_else(|| store.get_user_record(id).unwrap().validity);
    let why = Some(why.to_string());
    let change = match validity.replaced_by() {
        Some(new_id) => StatementChange::Replaced {
            changed_on: validity.valid_until,
            why,
            new_text: None,
            statement_id: Some(new_id.to_string()),
        },
        None => StatementChange::NoLongerTrue {
            valid_until: validity.valid_until,
            why,
        },
    };
    store.change_statement(id, change)
}

/// All that a prompt can hold. It prints no history of an item, so that is left out here.
fn prompt_parts(store: &mut TwinStore, query: &str) -> String {
    let mut context = store
        .select_twin_context(query, query, PromptTarget::default(), 5)
        .unwrap();
    for item in &mut context.2 {
        item.validity.validity_history.clear();
    }
    format!("{context:?}")
}

fn prompt_has(store: &mut TwinStore, text: &str) -> bool {
    prompt_parts(store, text).contains(text)
}

fn assert_stays_in(store: &mut TwinStore, text: &str, case: &str) {
    assert!(!prompt_has(store, text), "{case}: {text} is in the prompt");
    let bundle = export(store);
    let files = files_containing(&bundle, text);
    assert_eq!(files, Vec::<String>::new(), "{case}: {text}");
    let items = std::fs::read_to_string(&bundle.constitution_items.path).unwrap();
    assert!(
        !items.contains(text),
        "{case}: {text} is in constitution_items.jsonl"
    );
}

fn manifest(bundle: &ExportBundle) -> Value {
    serde_json::from_slice(&std::fs::read(&bundle.manifest_path).unwrap()).unwrap()
}

#[test]
fn no_copy_of_a_private_text_comes_back() {
    let trains = "Note-backed preference: I prefer secret trains over planes.";
    let run = |store: &mut TwinStore, note_id: &str| {
        let notes = [note(note_id, "I prefer secret trains over planes.")];
        store.run_constitution_inference_with_notes(&notes).unwrap();
    };
    let count = |store: &TwinStore| store.list_constitution_items().unwrap().len();
    for action in [MemoryDigestAction::Private, MemoryDigestAction::NoTrain] {
        let (_dir, mut store) = new_store();
        save_lines(&mut store, &["Secret rule"]);
        let id = items_with(&store, "Secret rule").remove(0).id;
        review(&mut store, &id, action.clone());
        store.change_statement(&id, ended(None, None)).unwrap();
        save_lines(&mut store, &[]);
        save_lines(&mut store, &["Secret rule"]);
        assert_stays_in(&mut store, "Secret rule", "typed again");
        assert_eq!(count(&store), 1, "typed again");

        // The picked note item is private, or becomes it because the old one is.
        for old_is_private in [false, true] {
            let (_dir, mut store) = new_store();
            save_lines(&mut store, &["Old rule"]);
            run(&mut store, "n1");
            let old = items_with(&store, "Old rule").remove(0).id;
            let picked = items_with(&store, trains).remove(0).id;
            let private = if old_is_private { &old } else { &picked };
            review(&mut store, private, action.clone());
            store
                .change_statement(&old, replaced_by_id(&picked, None))
                .unwrap();
            save_setup_again(&mut store);
            assert_stays_in(&mut store, "secret trains", "moved into Setup");
            assert_eq!(count(&store), 2, "moved into Setup");
        }

        let (_dir, mut store) = new_store();
        run(&mut store, "n1");
        let id = items_with(&store, trains).remove(0).id;
        review(&mut store, &id, action.clone());
        store.change_statement(&id, ended(None, None)).unwrap();
        run(&mut store, "a copy of n1");
        assert_stays_in(&mut store, "secret trains", "a copied note");
        assert_eq!(count(&store), 1, "a copied note");
    }

    let (_dir, mut store) = new_store();
    add_record(&mut store, "Beta secret", PromotionState::Private);
    save_lines(&mut store, &["Old rule"]);
    let old = items_with(&store, "Old rule").remove(0).id;
    let change = replaced_by_text("Beta secret", None, Some("Told by beta"));
    store.change_statement(&old, change).unwrap();
    assert_stays_in(&mut store, "Beta secret", "typed as the new one");
    assert_stays_in(&mut store, "Told by beta", "typed as the new one");
    let new = items_with(&store, "Beta secret").remove(0);
    assert_eq!(new.status, ConstitutionStatus::Private);

    let (_dir, mut store) = new_store();
    save_lines(&mut store, &["Alpha secret"]);
    let alpha = items_with(&store, "Alpha secret").remove(0).id;
    review(&mut store, &alpha, MemoryDigestAction::Private);
    for (old, new) in [("Alpha secret", "Beta secret"), ("Beta secret", "Gamma")] {
        let id = items_with(&store, old).remove(0).id;
        let change = replaced_by_text(new, None, None);
        store.change_statement(&id, change).unwrap();
    }
    add_reason(&mut store, &alpha, "Late secret").unwrap();
    save_setup_again(&mut store);
    for text in ["Alpha secret", "Beta secret", "Late secret"] {
        assert_stays_in(&mut store, text, "a late reason");
    }
}

#[test]
fn a_private_sentence_of_the_app_hides_only_its_own_copies() {
    use super::super::records::fixed_sentence;
    let (_dir, mut store) = new_store();
    let sentence = "Captures durable facts";
    let [private, endorsed] = [PromotionState::Private, PromotionState::Endorsed]
        .map(|state| fixed_sentence(&mut store, sentence, state, Vec::new()).id);
    store.run_constitution_inference().unwrap();
    save_lines(&mut store, &[sentence]);
    let items = items_with(&store, sentence);
    assert_eq!(
        items.len(),
        2,
        "one from the endorsed record, one from Setup"
    );
    let ids = current_ids(&mut store, sentence);
    assert!(!ids.contains(&private));
    assert!(ids.contains(&endorsed) && items.iter().all(|item| ids.contains(&item.id)));

    // The user's own mark on a principle counts for every copy, the app's included.
    review(&mut store, &items[0].id, MemoryDigestAction::Private);
    assert_stays_in(&mut store, sentence, "a private principle");
}

#[test]
fn a_private_reason_does_not_leave_through_a_copy() {
    let text = "I drink wine every evening";
    for private_first in [true, false] {
        let (_dir, mut store) = new_store();
        save_lines(&mut store, &[text]);
        let id = add_record(&mut store, text, PromotionState::Endorsed);
        if private_first {
            promote(&mut store, &id, PromotionState::Private);
        }
        store
            .change_statement(&id, ended(None, Some("SECRETWHY liver")))
            .unwrap();
        promote(&mut store, &id, PromotionState::Private);
        assert_stays_in(&mut store, "SECRETWHY", "the old side");
    }

    let (_dir, mut store) = new_store();
    save_lines(&mut store, &["Old rule", text]);
    let new = add_record(&mut store, text, PromotionState::Endorsed);
    let old = items_with(&store, "Old rule").remove(0).id;
    let mut change = replaced_by_id(&new, None);
    if let StatementChange::Replaced { why, .. } = &mut change {
        *why = Some("SECRETWHY rule".to_string());
    }
    store.change_statement(&old, change).unwrap();
    promote(&mut store, &new, PromotionState::Private);
    assert_stays_in(&mut store, "SECRETWHY", "the new side");
}

#[test]
fn a_change_row_takes_the_split_of_every_held_out_copy() {
    let (_dir, mut store) = new_store();
    let mut old_ids = Vec::new();
    for index in 0..60 {
        for kind in ["New", "Old"] {
            let text = format!("{kind} view {index}.");
            let id = add_record(&mut store, &text, PromotionState::Endorsed);
            add_record(&mut store, &text, PromotionState::Candidate);
            if kind == "Old" {
                old_ids.push(id);
            }
        }
    }
    let held_out = |bundle: &ExportBundle| {
        let rows = rows(&bundle.holdout.path).into_iter();
        rows.map(|row| row["content"].as_str().unwrap().to_string())
            .collect::<HashSet<_>>()
    };
    // Ids are random. With the usual 10 % this has too few held-out records now and then.
    let export = |store: &mut TwinStore| {
        let request = TwinExportRequest {
            holdout_percentage: Some(20),
            ..Default::default()
        };
        store.export_bundle(request).unwrap()
    };
    let texts = held_out(&export(&mut store));
    for id in &old_ids {
        store
            .change_statement(id, ended(None, Some("Reason")))
            .unwrap();
    }
    let picks = texts.iter().filter(|text| text.starts_with("New"));
    let picks = picks.cloned().collect::<Vec<_>>();
    assert!(picks.len() > 2 && picks.len() < texts.len());
    let lines = picks.iter().map(|text| format!("Before {text}"));
    let lines = lines.collect::<Vec<_>>();
    save_lines(
        &mut store,
        &lines.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    for (pick, line) in picks.iter().zip(&lines) {
        let old = items_with(&store, line).remove(0).id;
        let review = store.get_twin_review().unwrap();
        let new = review.iter().find(|row| {
            row.record.content == *pick && row.record.promotion_state == PromotionState::Endorsed
        });
        let change = replaced_by_id(&new.unwrap().record.id, None);
        store.change_statement(&old, change).unwrap();
    }

    let bundle = export(&mut store);
    assert_eq!(held_out(&bundle), texts);
    let changes = rows(&bundle.belief_changes.path);
    assert_eq!(changes.len(), 60 + picks.len());
    for change in changes {
        let is_held_out = |key: &str| change[key].as_str().is_some_and(|t| texts.contains(t));
        if is_held_out("old_text") || is_held_out("new_text") {
            assert_eq!(change["split"], "holdout", "{change}");
        }
    }
}

#[test]
fn rejected_changes_stay_out_of_the_export() {
    for (reject_old, with_items) in [(true, true), (false, true), (true, false), (false, false)] {
        let (_dir, mut store) = new_store();
        let old = add_record(&mut store, OLD, PromotionState::Endorsed);
        if with_items {
            store.run_constitution_inference().unwrap();
        }
        store
            .change_statement(&old, replaced_by_text("I like dawn", None, Some("Reason")))
            .unwrap();
        assert_eq!(export(&mut store).belief_changes.count, 1);
        let new = store.get_user_record(&old).unwrap();
        let new = new.validity.replaced_by().unwrap().to_string();
        let rejected = if reject_old { &old } else { &new };
        promote(&mut store, rejected, PromotionState::Rejected);
        let bundle = export(&mut store);
        assert_eq!(bundle.belief_changes.count, 0, "old: {reject_old}");
        // The count is for what was left out because it is private.
        assert_eq!(manifest(&bundle)["excluded_counts"]["belief_changes"], 0);
        assert!(changes_for(&mut store, "dawn").is_empty());
    }
}

#[test]
fn a_removed_setup_line_stays_in_history_and_out_of_the_export() {
    let (_dir, mut store) = new_store();
    save_lines(&mut store, &["Removed line", "Closed line", "Kept line"]);
    let closed = items_with(&store, "Closed line").remove(0).id;
    store.change_statement(&closed, ended(None, None)).unwrap();
    save_lines(&mut store, &["Kept line"]);

    let history = store.list_constitution_for_review().unwrap();
    assert_eq!(history.iter().filter(|item| item.has_ended).count(), 2);
    let bundle = export(&mut store);
    let files = files_containing(&bundle, "Removed line");
    assert_eq!(files, Vec::<String>::new());
    let files = files_containing(&bundle, "Closed line");
    assert_eq!(files, ["belief_changes.jsonl", "constitution_items.jsonl"]);
    let counts = &manifest(&bundle)["excluded_counts"];
    assert_eq!(counts["removed_setup_lines"], 1);
    assert_eq!(counts["belief_changes"], 0);

    // With a reason it is a change of mind after all.
    let removed = items_with(&store, "Removed line").remove(0).id;
    add_reason(&mut store, &removed, "I grew up").unwrap();
    let bundle = export(&mut store);
    let files = files_containing(&bundle, "Removed line");
    assert_eq!(files, ["belief_changes.jsonl", "constitution_items.jsonl"]);
    // Private works on a closed one, and stays when the line is typed again.
    review(&mut store, &removed, MemoryDigestAction::Private);
    save_lines(&mut store, &["Kept line", "Removed line"]);
    assert_stays_in(&mut store, "Removed line", "private in History");
}

#[test]
fn a_late_reason_does_not_put_an_ended_line_back() {
    let (_dir, mut store) = new_store();
    save_lines(&mut store, &["Alpha rule"]);
    let alpha = items_with(&store, "Alpha rule").remove(0).id;
    store
        .change_statement(&alpha, replaced_by_text("Beta rule", None, None))
        .unwrap();
    let beta = items_with(&store, "Beta rule").remove(0).id;
    store
        .change_statement(&beta, replaced_by_text("Gamma rule", None, None))
        .unwrap();

    add_reason(&mut store, &alpha, "Reason").unwrap();
    let setup = store.get_constitution_setup().unwrap();
    assert_eq!(setup.values, ["Gamma rule"]);
    save_setup_again(&mut store);
    assert_eq!(current_items(&store), ["Gamma rule"]);
}

#[test]
fn a_late_reason_does_not_remove_a_line_typed_again() {
    let (_dir, mut store) = new_store();
    save_lines(&mut store, &["Alpha rule"]);
    let old = items_with(&store, "Alpha rule").remove(0).id;
    store.change_statement(&old, ended(None, None)).unwrap();
    save_lines(&mut store, &["Alpha rule"]);

    assert_eq!(add_reason(&mut store, &old, "Reason").unwrap(), 1);
    let setup = store.get_constitution_setup().unwrap();
    assert_eq!(setup.values, ["Alpha rule"]);
    assert_eq!(current_items(&store), ["Alpha rule"]);
}

#[test]
fn a_late_reason_makes_no_new_principle() {
    let (_dir, mut store) = new_store();
    let alpha = add_record(&mut store, "Alpha view", PromotionState::Endorsed);
    store.run_constitution_inference().unwrap();
    store
        .change_statement(&alpha, replaced_by_text("Beta view", None, None))
        .unwrap();
    let beta = store.get_user_record(&alpha).unwrap();
    let beta = beta.validity.replaced_by().unwrap().to_string();
    let item = items_with(&store, "Beta view").remove(0).id;
    review(&mut store, &item, MemoryDigestAction::NotMe);
    store.change_statement(&beta, ended(None, None)).unwrap();
    add_reason(&mut store, &alpha, "Reason").unwrap();
    assert_eq!(items_with(&store, "Beta view").len(), 1);

    // A picked record that has not started gives its new principle the same dates.
    let later = Some(Utc::now() + Duration::days(30));
    let pick = add_record(&mut store, "Later view", PromotionState::Endorsed);
    store
        .change_statement(&pick, StatementChange::StillTrue { valid_from: later })
        .unwrap();
    save_lines(&mut store, &["Old rule"]);
    let old = items_with(&store, "Old rule").remove(0).id;
    store
        .change_statement(&old, replaced_by_id(&pick, later))
        .unwrap();
    let item = items_with(&store, "Later view").remove(0);
    assert_eq!(item.validity.valid_from, later);
}

#[test]
fn a_late_reason_keeps_the_corrected_start_of_the_new_statement() {
    let (_dir, mut store) = new_store();
    let alpha = add_record(&mut store, "Alpha view", PromotionState::Endorsed);
    store
        .change_statement(&alpha, replaced_by_text("Beta view", day(20), None))
        .unwrap();
    let beta = store.get_user_record(&alpha).unwrap();
    let beta = beta.validity.replaced_by().unwrap().to_string();
    store
        .change_statement(&beta, StatementChange::StillTrue { valid_from: day(4) })
        .unwrap();
    add_reason(&mut store, &alpha, "Reason").unwrap();
    let start = |store: &mut TwinStore| store.get_user_record(&beta).unwrap().validity.valid_from;
    assert_eq!(start(&mut store), day(4));

    store.change_statement(&beta, ended(day(9), None)).unwrap();
    add_reason(&mut store, &alpha, "Better reason").unwrap();
    let old = store.get_user_record(&alpha).unwrap().validity;
    assert_eq!(old.last().unwrap().why.as_deref(), Some("Better reason"));
    assert_eq!(old.valid_until, day(20));

    // A corrected day of the change still moves the start of the new statement.
    store
        .change_statement(&alpha, replaced_by_id(&beta, day(6)))
        .unwrap();
    assert_eq!(start(&mut store), day(6));
}

#[test]
fn a_closed_belief_takes_its_setup_line_with_it() {
    let claim = "I value honest work";
    let trains = "Note-backed preference: I prefer trains over planes.";
    // Inference made the item first, so Setup made none for the line.
    let (_dir, mut store) = new_store();
    let id = add_record(&mut store, claim, PromotionState::Endorsed);
    store.run_constitution_inference().unwrap();
    save_lines(&mut store, &[claim]);
    store.change_statement(&id, ended(None, None)).unwrap();
    save_setup_again(&mut store);
    assert_eq!(current_items(&store), Vec::<String>::new());

    // The line came from picking a note item, whose dimension has no Setup list.
    let (_dir, mut store) = new_store();
    save_lines(&mut store, &["Old rule"]);
    let notes = [note("n1", "I prefer trains over planes.")];
    store.run_constitution_inference_with_notes(&notes).unwrap();
    let old = items_with(&store, "Old rule").remove(0).id;
    let new = items_with(&store, trains).remove(0).id;
    store
        .change_statement(&old, replaced_by_id(&new, None))
        .unwrap();
    assert_eq!(store.get_constitution_setup().unwrap().values, [trains]);
    store.change_statement(&new, ended(None, None)).unwrap();
    save_setup_again(&mut store);
    assert_eq!(current_items(&store), Vec::<String>::new());
}

#[test]
fn a_copy_of_the_note_does_not_make_a_closed_item_again() {
    let (_dir, mut store) = new_store();
    let trains = "Note-backed preference: I prefer trains over planes.";
    let run = |store: &mut TwinStore, id: &str| {
        let text = "I prefer trains over planes.";
        let notes = [note("n1", text), note(id, text)];
        store.run_constitution_inference_with_notes(&notes).unwrap();
    };
    run(&mut store, "n1");
    let id = items_with(&store, trains).remove(0).id;
    store.change_statement(&id, ended(None, None)).unwrap();
    run(&mut store, "n2");
    assert_eq!(items_with(&store, trains).len(), 1);

    // Closed as a Setup line, so under another dimension.
    let (_dir, mut store) = new_store();
    save_lines(&mut store, &[trains]);
    let id = items_with(&store, trains).remove(0).id;
    store.change_statement(&id, ended(None, None)).unwrap();
    run(&mut store, "n2");
    assert_eq!(items_with(&store, trains).len(), 1);
}

#[test]
fn a_replacement_of_two_lines_stays_one_principle() {
    let (_dir, mut store) = new_store();
    save_lines(&mut store, &["Alpha rule"]);
    let id = items_with(&store, "Alpha rule").remove(0).id;
    let text = "I no longer drink\nexcept at weddings";
    store
        .change_statement(&id, replaced_by_text(text, None, None))
        .unwrap();
    save_setup_again(&mut store);
    assert_eq!(current_items(&store), [text]);
}

#[test]
fn a_belief_that_is_true_again_is_not_shown_as_the_past() {
    let (_dir, mut store) = new_store();
    save_lines(&mut store, &["Family first"]);
    let id = items_with(&store, "Family first").remove(0).id;
    store
        .change_statement(&id, ended(None, Some("I got a big job")))
        .unwrap();
    assert_eq!(changes_for(&mut store, "family").len(), 1);
    save_lines(&mut store, &["Family first"]);
    assert!(changes_for(&mut store, "family").is_empty());
    // It did happen, so the export keeps it.
    assert_eq!(export(&mut store).belief_changes.count, 1);

    let (_dir, mut store) = new_store();
    let trains = add_record(&mut store, "I like trains", PromotionState::Endorsed);
    store
        .change_statement(
            &trains,
            replaced_by_text("I like planes", None, Some("Fast")),
        )
        .unwrap();
    let planes = store.get_user_record(&trains).unwrap();
    let planes = planes.validity.replaced_by().unwrap().to_string();
    store
        .change_statement(
            &planes,
            replaced_by_text("I like trains", None, Some("Calm")),
        )
        .unwrap();
    let changes = changes_for(&mut store, "trains or planes");
    let shown = changes.iter().map(|c| c.old_text.as_str());
    assert_eq!(shown.collect::<Vec<_>>(), ["I like planes"]);

    // The same for the new side: closed, and then true again as another statement.
    let (_dir, mut store) = new_store();
    let cats = add_record(&mut store, "I like cats", PromotionState::Endorsed);
    store
        .change_statement(&cats, replaced_by_text("I like dogs", None, Some("Walks")))
        .unwrap();
    let dogs = store.get_user_record(&cats).unwrap();
    let dogs = dogs.validity.replaced_by().unwrap().to_string();
    store.change_statement(&dogs, ended(None, None)).unwrap();
    assert!(!changes_for(&mut store, "cats")[0].new_is_current);
    add_record(&mut store, "I like dogs", PromotionState::Endorsed);
    assert!(changes_for(&mut store, "cats")[0].new_is_current);
}

#[test]
fn saving_a_change_again_leaves_the_privacy_of_the_new_statement_alone() {
    let (_dir, mut store) = new_store();
    let old = add_record(&mut store, "Old view", PromotionState::Private);
    let new = add_record(&mut store, "New view", PromotionState::Endorsed);
    store.run_constitution_inference().unwrap();
    store
        .change_statement(&old, replaced_by_id(&new, None))
        .unwrap();
    let item = items_with(&store, "New view").remove(0).id;
    assert!(!current_ids(&mut store, "new view").contains(&new));
    // The user takes the new one back on purpose.
    promote(&mut store, &new, PromotionState::Endorsed);
    review(&mut store, &item, MemoryDigestAction::Keep);
    store
        .change_statement(&old, replaced_by_id(&new, day(4)))
        .unwrap();
    let ids = current_ids(&mut store, "new view");
    assert!(ids.contains(&new) && ids.contains(&item));

    for with_item in [false, true] {
        let (_dir, mut store) = new_store();
        let old = add_record(&mut store, "Old view", PromotionState::Endorsed);
        if with_item {
            store.run_constitution_inference().unwrap();
        }
        store
            .change_statement(&old, replaced_by_text("New view", None, None))
            .unwrap();
        promote(&mut store, &old, PromotionState::Private);
        let before = current_ids(&mut store, "new view");
        add_reason(&mut store, &old, "Reason").unwrap();
        assert_eq!(current_ids(&mut store, "new view"), before);
        assert_eq!(before.len(), 1 + usize::from(with_item));
    }
}

#[test]
fn constitution_numbers_export_as_they_are() {
    let (_dir, mut store) = new_store();
    save_lines(&mut store, &["Alpha rule"]);
    let bundle = export(&mut store);
    let row = std::fs::read_to_string(&bundle.constitution_items.path).unwrap();
    assert!(row.contains(r#""priority":0.9,"confidence":0.9,"#), "{row}");
    assert!(row.contains(r#""is_current":true"#), "{row}");
}

#[test]
fn a_change_that_failed_half_way_can_be_saved_again() {
    let claim = "I value honest work";
    // Two records and two items. Whichever is chosen and whichever fails, nothing stays true.
    for (chosen, failing) in (0..4).flat_map(|a| (0..4).map(move |b| (a, b))) {
        let (dir, mut store) = new_store();
        let mut ids = vec![
            add_record(&mut store, claim, PromotionState::Endorsed),
            add_record(&mut store, claim, PromotionState::Endorsed),
        ];
        let mut setup = store.get_constitution_setup().unwrap();
        setup.values = vec![claim.to_string()];
        setup.constraints = vec![claim.to_string()];
        store.save_constitution_setup(setup).unwrap();
        let items = items_with(&store, claim);
        ids.extend(items.iter().map(|item| item.id.clone()));
        let id = &ids[chosen];
        let path = if failing < 2 {
            record_path(&dir, &ids[failing])
        } else {
            store.constitution_file_path(&ids[failing])
        };
        let group = store.statement_group(id, &items).unwrap();
        let recorded_at = Utc::now();
        let change = |old: &Validity, _: bool| ValidityChange {
            recorded_at,
            valid_from: old.valid_from,
            valid_until: None,
            ended: true,
            replaced_by: None,
            why: None,
            removed_from_setup: false,
        };
        let result = while_blocked(&path, || store.write_validity(id, group, change));
        assert!(result.is_err());

        store.change_statement(id, ended(None, None)).unwrap();
        let ids = current_ids(&mut store, "honest work");
        assert_eq!(ids, Vec::<String>::new(), "{chosen}, {failing}");
    }
}

fn record_path(dir: &TempDir, id: &str) -> std::path::PathBuf {
    dir.path().join("records").join(format!("{id}.json"))
}

/// A folder in place of the file makes the write fail on every system.
fn while_blocked<T>(path: &std::path::Path, run: impl FnOnce() -> T) -> T {
    let blocked = path.with_extension("blocked");
    std::fs::rename(path, &blocked).unwrap();
    std::fs::create_dir(path).unwrap();
    let result = run();
    std::fs::remove_dir(path).unwrap();
    std::fs::rename(&blocked, path).unwrap();
    result
}

#[test]
fn a_typed_replacement_that_failed_is_not_made_twice() {
    let claim = "I value honest work";
    let new = "I act fast when tired";
    for changed_on in [None, day(4), Some(Utc::now() + Duration::days(9))] {
        let (dir, mut store) = new_store();
        let id = add_record(&mut store, claim, PromotionState::Endorsed);
        save_lines(&mut store, &[claim]);
        let change = || replaced_by_text(new, changed_on, Some("Tired"));
        // The chosen record is written last, so the new statement is there already.
        let result = while_blocked(&record_path(&dir, &id), || {
            store.change_statement(&id, change())
        });
        assert!(result.is_err());

        let mut store = TwinStore::new(dir.path().to_path_buf());
        store.change_statement(&id, change()).unwrap();
        let records = store.list_user_records().unwrap();
        let count = records.iter().filter(|r| r.content == new).count();
        assert_eq!((count, items_with(&store, new).len()), (1, 1));
        assert_eq!(items_with(&store, new)[0].validity.valid_from, changed_on);
    }
}

#[test]
fn a_line_typed_again_before_a_planned_end_stays_true_after_it() {
    let (_dir, mut store) = new_store();
    save_lines(&mut store, &["Alpha rule"]);
    let old = items_with(&store, "Alpha rule").remove(0).id;
    let later = Some(Utc::now() + Duration::days(9));
    store.change_statement(&old, ended(later, None)).unwrap();
    save_lines(&mut store, &["Alpha rule"]);
    save_setup_again(&mut store);
    let items = items_with(&store, "Alpha rule");
    let ends = items.iter().map(|item| item.validity.valid_until);
    assert_eq!(ends.collect::<Vec<_>>(), [later, None]);

    // A reason for the planned end leaves the new one open.
    assert_eq!(add_reason(&mut store, &old, "Reason").unwrap(), 1);
    let items = items_with(&store, "Alpha rule");
    assert!(items[1].validity.last().is_none());
    // Taking the line out again ends the new one and keeps the plan of the old one.
    save_lines(&mut store, &[]);
    let items = items_with(&store, "Alpha rule");
    assert_eq!(items[0].validity.valid_until, later);
    assert!(items[1].validity.has_ended(Utc::now()));
}

#[test]
fn closing_a_principle_closes_the_old_sentence_it_was_made_from() {
    use super::super::records::fixed_sentence;
    let (_dir, mut store) = new_store();
    let sentence = "Values structured answers";
    let record = fixed_sentence(&mut store, sentence, PromotionState::Endorsed, Vec::new());
    store.run_constitution_inference().unwrap();
    let item = store.list_constitution_for_review().unwrap().remove(0);
    let review = store.get_twin_review().unwrap().remove(0);
    assert_eq!((item.copies, review.copies), (1, 1));
    let changed = store
        .change_statement(&item.item.id, ended(None, None))
        .unwrap();
    assert_eq!(changed, 2);
    assert!(current_ids(&mut store, "structured answers").is_empty());
    let record = store.get_user_record(&record.id).unwrap();
    assert!(record.validity.has_ended(Utc::now()));
}

#[test]
fn the_manifest_names_the_utc_offset_of_the_dates() {
    let (_dir, mut store) = new_store();
    let offset = manifest(&export(&mut store))["local_utc_offset"].clone();
    let offset = offset.as_str().unwrap();
    assert!(offset.parse::<chrono::FixedOffset>().is_ok(), "{offset}");
    assert_eq!(offset, chrono::Local::now().offset().to_string());
}

#[test]
fn a_statement_that_has_not_started_replaces_nothing_today() {
    let (_dir, mut store) = new_store();
    let rent = add_record(&mut store, "I rent in the city", PromotionState::Endorsed);
    let own = add_record(&mut store, "I own a house", PromotionState::Endorsed);
    let later = Some(Utc::now() + Duration::days(200));
    store
        .change_statement(&own, StatementChange::StillTrue { valid_from: later })
        .unwrap();
    let error = store.change_statement(&rent, replaced_by_id(&own, None));
    let error = error.unwrap_err().to_string();
    assert_eq!(error, "Pick a statement that is true now");
    let ids = current_ids(&mut store, "rent city house");
    assert_eq!(ids, std::slice::from_ref(&rent));
    // With a date the two follow each other.
    store
        .change_statement(&rent, replaced_by_id(&own, later))
        .unwrap();
    assert_eq!(current_ids(&mut store, "rent city house"), [rent]);
}

#[test]
fn a_private_gap_hides_every_copy_of_its_sentence() {
    let line = "I love early swims but I snooze the alarm";
    let opening = "I prefer early swims but I snooze the alarm";
    let claim = format!("Note-backed preference: {opening}");
    let run = |store: &mut TwinStore, count: usize| {
        let notes = ["n1", "n2", "n3"].map(|id| note(id, opening));
        store
            .run_constitution_inference_with_notes(&notes[..count])
            .unwrap();
    };
    for action in [MemoryDigestAction::Private, MemoryDigestAction::NoTrain] {
        for (text, notes) in [(line, 0), (claim.as_str(), 1)] {
            let (_dir, mut store) = new_store();
            if notes == 0 {
                save_lines(&mut store, &[text]);
            }
            run(&mut store, notes);
            let old = add_record(&mut store, "I sleep long", PromotionState::Endorsed);
            let id = add_record(&mut store, text, PromotionState::Endorsed);
            let mut change = replaced_by_id(&id, None);
            if let StatementChange::Replaced { why, .. } = &mut change {
                *why = Some("WHYNEW swims".to_string());
            }
            store.change_statement(&old, change).unwrap();
            run(&mut store, notes);
            let gap = store.list_action_gaps().unwrap().remove(0);
            let request = ConstitutionReviewRequest {
                action: action.clone(),
                rationale: None,
            };
            store.review_action_gap(&gap.id, request).unwrap();
            // The hidden item does not block its text, so without a check each run adds one.
            let count = items_with(&store, text).len();
            run(&mut store, 3 * notes);
            assert_eq!(items_with(&store, text).len(), count, "{text}");
            store
                .change_statement(&id, ended(None, Some("WHYOLD swims")))
                .unwrap();
            for count_notes in [notes, 3 * notes, 3 * notes] {
                run(&mut store, count_notes);
                save_lines(&mut store, &[]);
                save_lines(&mut store, &[text]);
            }
            for secret in ["early swims", "WHYOLD", "WHYNEW"] {
                assert_stays_in(&mut store, secret, text);
            }
            assert_eq!(items_with(&store, text).len(), count, "{text}");

            // Typed as a replacement, it starts private.
            save_lines(&mut store, &["Old rule"]);
            let old = items_with(&store, "Old rule").remove(0).id;
            store
                .change_statement(&old, replaced_by_text(text, None, Some("WHYTYPED")))
                .unwrap();
            let new = store.list_constitution_items().unwrap();
            let new = new.iter().find(|item| {
                let old = items_with(&store, "Old rule").remove(0);
                Some(item.id.as_str()) == old.validity.replaced_by()
            });
            assert_eq!(new.unwrap().status, ConstitutionStatus::Private);
            assert_stays_in(&mut store, "WHYTYPED", text);
        }
    }
}

fn add_ranking(store: &mut TwinStore, state: PromotionState) -> String {
    let id = add_record(store, "Ranked model A over model B", state);
    let mut record = store.get_user_record(&id).unwrap();
    let kind = Value::from("ranking");
    record.metadata.insert("feedback_type".to_string(), kind);
    store.save_record(record).unwrap();
    id
}

#[test]
fn a_private_text_of_the_app_hides_nothing_of_the_user() {
    use super::super::records::fixed_sentence;
    let sentence = "Captures durable facts";
    let private = |store: &mut TwinStore| {
        fixed_sentence(store, sentence, PromotionState::Private, Vec::new()).id
    };
    let (_dir, mut store) = new_store();
    let app = private(&mut store);
    let own = add_record(&mut store, sentence, PromotionState::Endorsed);
    store.run_constitution_inference().unwrap();
    let item = items_with(&store, sentence).remove(0).id;
    let ids = current_ids(&mut store, sentence);
    assert!(ids.contains(&own) && ids.contains(&item) && !ids.contains(&app));
    let approved = rows(&export(&mut store).approved_user_records.path);
    let approved = approved.iter().map(|row| row["id"].as_str().unwrap());
    assert_eq!(approved.collect::<Vec<_>>(), [own.as_str()]);

    // Also when it becomes private after one principle was made from both.
    let (_dir, mut store) = new_store();
    let endorsed = PromotionState::Endorsed;
    let app = fixed_sentence(&mut store, sentence, endorsed.clone(), Vec::new()).id;
    let own = add_record(&mut store, sentence, endorsed);
    store.run_constitution_inference().unwrap();
    promote(&mut store, &app, PromotionState::Private);
    for _ in 0..3 {
        store.run_constitution_inference().unwrap();
    }
    let items = items_with(&store, sentence);
    let ids = current_ids(&mut store, sentence);
    assert!(ids.contains(&own) && !ids.contains(&app));
    let shown = items.iter().filter(|item| ids.contains(&item.id)).count();
    assert_eq!((items.len(), shown), (2, 1));

    // Also when it is typed as a replacement.
    let (_dir, mut store) = new_store();
    private(&mut store);
    let old = add_record(&mut store, "Old view", PromotionState::Endorsed);
    store
        .change_statement(&old, replaced_by_text(sentence, None, None))
        .unwrap();
    let old = store.get_user_record(&old).unwrap();
    let new = old.validity.replaced_by().unwrap().to_string();
    assert!(current_ids(&mut store, sentence).contains(&new));

    // One private ranking says nothing about another with the same order.
    let (_dir, mut store) = new_store();
    let ranking = add_ranking(&mut store, PromotionState::Endorsed);
    let other = add_ranking(&mut store, PromotionState::Private);
    let change = ended(None, Some("The model changed"));
    store.change_statement(&ranking, change).unwrap();
    assert_eq!(changes_for(&mut store, "model")[0].old_id, ranking);
    assert_eq!(export(&mut store).belief_changes.count, 1);
    let change = ended(None, Some("WHYSEC model"));
    store.change_statement(&other, change).unwrap();
    assert_stays_in(&mut store, "WHYSEC", "the private ranking");

    // A reason given for the private sentence is on every copy that closed with it.
    for with_record in [true, false] {
        let (_dir, mut store) = new_store();
        let app = private(&mut store);
        if with_record {
            add_record(&mut store, sentence, PromotionState::Endorsed);
        } else {
            save_lines(&mut store, &[sentence]);
        }
        let change = ended(None, Some("WHYSEC facts"));
        assert_eq!(store.change_statement(&app, change).unwrap(), 2);
        assert_stays_in(&mut store, "WHYSEC", "the private sentence");
    }
}

#[test]
fn the_users_private_text_hides_every_copy_without_a_link() {
    use super::super::records::fixed_sentence;
    let sentence = "Captures durable facts";
    let (_dir, mut store) = new_store();
    fixed_sentence(&mut store, sentence, PromotionState::Endorsed, Vec::new());
    add_record(&mut store, sentence, PromotionState::Private);
    assert_stays_in(&mut store, sentence, "a sentence of the app");

    let (_dir, mut store) = new_store();
    let claim = "Note-backed preference: I prefer trains over planes.";
    add_record(&mut store, claim, PromotionState::Private);
    let notes = [note("n1", "I prefer trains over planes.")];
    store.run_constitution_inference_with_notes(&notes).unwrap();
    assert_eq!(items_with(&store, claim).len(), 0);
}

#[test]
fn a_closed_statement_that_was_rejected_still_blocks_its_text() {
    let claim = "I value honest work";
    let (_dir, mut store) = new_store();
    save_lines(&mut store, &[claim]);
    let id = items_with(&store, claim).remove(0).id;
    review(&mut store, &id, MemoryDigestAction::NotMe);
    store.change_statement(&id, ended(None, None)).unwrap();
    save_lines(&mut store, &[]);
    save_lines(&mut store, &[claim]);
    assert_eq!(items_with(&store, claim).len(), 1, "typed again");

    let (_dir, mut store) = new_store();
    let record = add_record(&mut store, claim, PromotionState::Endorsed);
    store.run_constitution_inference().unwrap();
    let id = items_with(&store, claim).remove(0).id;
    review(&mut store, &id, MemoryDigestAction::NotMe);
    store.change_statement(&id, ended(None, None)).unwrap();
    store
        .change_statement(&record, StatementChange::StillTrue { valid_from: None })
        .unwrap();
    let still = items_with(&store, claim).remove(0);
    assert!(
        still.validity.has_ended(Utc::now()),
        "a rejected item stays closed"
    );
    store.run_constitution_inference().unwrap();
    assert_eq!(items_with(&store, claim).len(), 1, "from a record");
}

#[test]
fn a_typo_taken_out_of_setup_is_in_no_change_row() {
    let (_dir, mut store) = new_store();
    save_lines(&mut store, &["Alpha rule"]);
    let alpha = items_with(&store, "Alpha rule").remove(0).id;
    store
        .change_statement(
            &alpha,
            replaced_by_text("Betta typo rule", None, Some("I grew up")),
        )
        .unwrap();
    save_lines(&mut store, &["Beta rule"]);

    assert_stays_in(&mut store, "Betta typo", "a corrected typo");
    let row = rows(&export(&mut store).belief_changes.path).remove(0);
    assert_eq!(row["old_text"], "Alpha rule");
    assert_eq!(row["why"], "I grew up");
    assert_eq!(
        (&row["new_id"], &row["new_text"]),
        (&Value::Null, &Value::Null)
    );
    assert_eq!(changes_for(&mut store, "alpha")[0].new_text, None);

    // Private is still private, also when it is only an old line.
    let typo = items_with(&store, "Betta typo rule").remove(0).id;
    review(&mut store, &typo, MemoryDigestAction::Private);
    assert_stays_in(&mut store, "I grew up", "a private line that was removed");
}

#[test]
fn a_change_covers_and_counts_every_copy_in_the_same_state() {
    let claim = "I value honest work";
    let counts = |store: &mut TwinStore| {
        let records = store.get_twin_review().unwrap();
        let items = store.list_constitution_for_review().unwrap();
        (records[0].copies, items[0].copies)
    };
    let (_dir, mut store) = new_store();
    let id = add_record(&mut store, claim, PromotionState::Endorsed);
    store.run_constitution_inference().unwrap();
    assert_eq!(counts(&mut store), (1, 1));
    // With an end ahead, and after it: one change covers both, so the form says so.
    for end in [Some(Utc::now() + Duration::days(9)), None] {
        assert_eq!(store.change_statement(&id, ended(end, None)).unwrap(), 2);
        assert_eq!(counts(&mut store), (1, 1), "{end:?}");
    }
    let change = StatementChange::StillTrue { valid_from: None };
    assert_eq!(store.change_statement(&id, change).unwrap(), 2);

    // A copy that starts later has no end either.
    for click_item in [true, false] {
        let (_dir, mut store) = new_store();
        save_lines(&mut store, &[claim]);
        let item = items_with(&store, claim).remove(0).id;
        let later = Some(Utc::now() + Duration::days(30));
        let change = StatementChange::StillTrue { valid_from: later };
        store.change_statement(&item, change).unwrap();
        let record = add_record(&mut store, claim, PromotionState::Endorsed);
        assert_eq!(counts(&mut store), (1, 1));

        // It does not stand in the way of picking the one that is true now.
        let old = add_record(&mut store, "I value fast work", PromotionState::Endorsed);
        store
            .change_statement(&old, replaced_by_id(&record, None))
            .unwrap();

        // A day before its start cannot be its end, and the message says whose start it is.
        let error = store.change_statement(&record, ended(day(4), None));
        let error = error.unwrap_err().to_string();
        assert!(error.contains("or of a copy"), "{error}");
        let chosen = if click_item { &item } else { &record };
        let changed = store.change_statement(chosen, ended(None, None));
        assert_eq!(changed.unwrap(), 2);
        let item = items_with(&store, claim).remove(0);
        assert!(item.validity.has_ended(Utc::now()));
    }
}

#[test]
fn a_new_setup_line_takes_the_dates_of_its_other_copy() {
    let trains = "Note-backed preference: I prefer trains over planes.";
    let later = Some(Utc::now() + Duration::days(29));
    // Picked from another list, planned or in the past.
    for changed_on in [later, day(4)] {
        let (_dir, mut store) = new_store();
        save_lines(&mut store, &["Alpha rule"]);
        let notes = [note("n1", "I prefer trains over planes.")];
        store.run_constitution_inference_with_notes(&notes).unwrap();
        let old = items_with(&store, "Alpha rule").remove(0).id;
        let new = items_with(&store, trains).remove(0).id;
        store
            .change_statement(&old, replaced_by_id(&new, changed_on))
            .unwrap();
        save_setup_again(&mut store);
        let items = items_with(&store, trains);
        assert!(items.iter().all(|i| i.validity.valid_from == changed_on));
    }

    // One text in two lists.
    let (_dir, mut store) = new_store();
    let mut setup = store.get_constitution_setup().unwrap();
    setup.values = vec!["Alpha rule".to_string()];
    setup.constraints = vec!["Alpha rule".to_string()];
    store.save_constitution_setup(setup).unwrap();
    let old = items_with(&store, "Alpha rule").remove(0).id;
    store
        .change_statement(&old, replaced_by_text("Beta rule", later, None))
        .unwrap();
    save_setup_again(&mut store);
    let items = items_with(&store, "Beta rule");
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(|i| i.validity.valid_from == later));

    // One that is picked with a planned end is not put back in the form.
    let (_dir, mut store) = new_store();
    save_lines(&mut store, &["Alpha rule", "Beta rule"]);
    let beta = items_with(&store, "Beta rule").remove(0).id;
    store.change_statement(&beta, ended(later, None)).unwrap();
    let alpha = items_with(&store, "Alpha rule").remove(0).id;
    store
        .change_statement(&alpha, replaced_by_id(&beta, None))
        .unwrap();
    save_setup_again(&mut store);
    let setup = store.get_constitution_setup().unwrap();
    assert_eq!(setup.values, Vec::<String>::new());
    assert_eq!(items_with(&store, "Beta rule").len(), 1);
}

#[test]
fn the_date_of_a_planned_replacement_cannot_be_cleared() {
    let (_dir, mut store) = new_store();
    let rent = add_record(&mut store, "I rent in the city", PromotionState::Endorsed);
    let later = Some(Utc::now() + Duration::days(30));
    store
        .change_statement(&rent, replaced_by_text("I own a house", later, None))
        .unwrap();
    let saved = store.get_user_record(&rent).unwrap().validity;
    let house = saved.replaced_by().unwrap().to_string();
    let error = store.change_statement(&rent, replaced_by_id(&house, None));
    let error = error.unwrap_err().to_string();
    assert_eq!(error, "Give a date: the new statement has not started yet");
    let ids = current_ids(&mut store, "rent city house");
    assert_eq!(ids, std::slice::from_ref(&rent));
    let after = store.get_user_record(&rent).unwrap().validity;
    assert_eq!(after.valid_until, later);

    // A reason, or another day, is still fine.
    add_reason(&mut store, &rent, "My lease ends").unwrap();
    store
        .change_statement(&rent, replaced_by_id(&house, day(4)))
        .unwrap();
    assert_eq!(current_ids(&mut store, "rent city house"), [house]);
}

/// The private texts, read from the files and not with the code under test.
fn private_texts_on_disk(dir: &std::path::Path, all_texts: &[&str]) -> HashSet<String> {
    let mut texts = HashSet::new();
    for entry in std::fs::read_dir(dir.join("action_gaps")).expect("action gaps") {
        let file = std::fs::read(entry.unwrap().path()).unwrap();
        let gap: Value = serde_json::from_slice(&file).unwrap();
        if ["private", "no_train"].contains(&gap["status"].as_str().unwrap()) {
            // Whatever says both halves says what the gap says.
            let halves = [&gap["stated_value"], &gap["revealed_behavior"]];
            let halves = halves.map(|half| one_line(half.as_str().unwrap()));
            let copies = all_texts.iter().map(|text| one_line(text));
            texts.extend(copies.filter(|text| halves.iter().all(|half| text.contains(half))));
            texts.extend(halves);
        }
    }
    for (folder, state, text) in [
        ("records", "promotion_state", "content"),
        ("constitution", "status", "claim"),
    ] {
        for entry in std::fs::read_dir(dir.join(folder)).expect(folder) {
            let file = std::fs::read(entry.unwrap().path()).unwrap();
            let file: Value = serde_json::from_slice(&file).unwrap();
            if ["private", "no_train"].contains(&file[state].as_str().unwrap()) {
                texts.insert(one_line(file[text].as_str().unwrap()));
            }
        }
    }
    texts
}

fn one_line(text: &str) -> String {
    let words = text.split_whitespace().collect::<Vec<_>>();
    words.join(" ").to_lowercase()
}

/// While a text is private anywhere, open or ended, it is in no prompt and no exported file,
/// and neither is a reason given for a change from or to it.
#[test]
fn private_text_stays_in_after_any_order_of_changes() {
    const TEXTS: [&str; 6] = [
        "I value alpha work",
        "i value  alpha work",
        "I value beta calm but I sleep past noon",
        "Gamma tastes better",
        "Note-backed preference: I prefer delta trains to all planes",
        "Note-backed preference: I prefer omega ships but I fly every time",
    ];
    let notes = [
        note("n1", "I prefer delta trains to all planes"),
        note("n2", "I prefer omega ships but I fly every time"),
        note("n3", "I prefer delta trains to all planes"),
        note("n4", "I prefer omega ships but I fly every time"),
    ];
    for seed in 0..RANDOM_SEQUENCES {
        let (dir, mut store) = new_store();
        let mut random = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        let mut pick = |count: usize| {
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            (random >> 33) as usize % count
        };
        let mut reasons: Vec<(String, [String; 2])> = Vec::new();
        let mut steps = Vec::new();
        for step in 0..30 {
            let mut statements = Vec::new();
            for record in store.list_user_records().unwrap() {
                statements.push((record.created_at, record.id, record.content, true));
            }
            for item in store.list_constitution_items().unwrap() {
                statements.push((item.created_at, item.id, item.claim, false));
            }
            statements.sort();
            let text = TEXTS[pick(TEXTS.len())];
            let gaps = store.list_action_gaps().unwrap();
            let action = if statements.is_empty() { 0 } else { pick(13) };
            let mut name = format!("{action} {text}");
            match action {
                0 | 1 => {
                    let state = [PromotionState::Endorsed, PromotionState::Candidate];
                    add_record(&mut store, text, state[pick(2)].clone());
                }
                2 => {
                    let lines = (0..pick(4)).map(|_| TEXTS[pick(TEXTS.len())]);
                    save_lines(&mut store, &lines.collect::<Vec<_>>());
                }
                3 => save_setup_again(&mut store),
                4 => {
                    let notes = &notes[..=pick(notes.len())];
                    store.run_constitution_inference_with_notes(notes).unwrap();
                }
                5 => store = TwinStore::new(dir.path().to_path_buf()),
                12 if gaps.is_empty() => store.run_constitution_inference().map(drop).unwrap(),
                12 => {
                    let gap = &gaps[pick(gaps.len())];
                    let actions = [
                        MemoryDigestAction::Private,
                        MemoryDigestAction::NoTrain,
                        MemoryDigestAction::Keep,
                    ];
                    let change = pick(actions.len());
                    name = format!("12 on the gap {}, review {change}", gap.stated_value);
                    let request = ConstitutionReviewRequest {
                        action: actions[change].clone(),
                        rationale: None,
                    };
                    store.review_action_gap(&gap.id, request).unwrap();
                }
                _ => {
                    let (_, id, old_text, is_record) = &statements[pick(statements.len())];
                    name = format!("{action} on {old_text}, a record: {is_record}, with {text}");
                    let why = format!("reason-{step}-of-{seed}.");
                    let date = [None, day(4), Some(Utc::now() + Duration::days(5))][pick(3)];
                    let (_, other_id, other_text, _) = &statements[pick(statements.len())];
                    let picks = pick(2) == 0;
                    let new_text = if picks { other_text } else { text };
                    match action {
                        6 | 7 => {
                            let change = pick(5);
                            name = format!("{name}, review {change}");
                            if *is_record {
                                let state = [
                                    PromotionState::Private,
                                    PromotionState::NoTrain,
                                    PromotionState::Private,
                                    PromotionState::Endorsed,
                                    PromotionState::Rejected,
                                ];
                                promote(&mut store, id, state[change].clone());
                            } else {
                                let review_action = [
                                    MemoryDigestAction::Private,
                                    MemoryDigestAction::NoTrain,
                                    MemoryDigestAction::Private,
                                    MemoryDigestAction::Keep,
                                    MemoryDigestAction::NotMe,
                                ];
                                review(&mut store, id, review_action[change].clone());
                            }
                        }
                        8 => {
                            let change = StatementChange::StillTrue { valid_from: date };
                            store.change_statement(id, change).unwrap();
                        }
                        // The rules refuse some of these. That is fine here.
                        9 if add_reason(&mut store, id, &why).is_ok() => {
                            let items = store.list_constitution_items().unwrap();
                            let item = items.iter().find(|item| item.id == *id);
                            let validity = item.map(|item| item.validity.clone());
                            let validity = validity
                                .unwrap_or_else(|| store.get_user_record(id).unwrap().validity);
                            let new = validity.replaced_by().unwrap_or_default();
                            let new = statements.iter().find(|(_, id, ..)| id == new);
                            let new = new.map_or("", |(_, _, text, _)| text);
                            reasons.push((why, [old_text, new].map(one_line)));
                        }
                        10 if store.change_statement(id, ended(date, Some(&why))).is_ok() => {
                            reasons.push((why, [old_text, ""].map(one_line)));
                        }
                        11 => {
                            let change = StatementChange::Replaced {
                                changed_on: date,
                                why: Some(why.clone()),
                                new_text: (!picks).then(|| text.to_string()),
                                statement_id: picks.then(|| other_id.clone()),
                            };
                            name = format!("{name}, picks {other_text}: {picks}");
                            if store.change_statement(id, change).is_ok() {
                                reasons.push((why, [old_text, new_text].map(one_line)));
                            }
                        }
                        _ => {}
                    }
                }
            }
            steps.push(name);

            let private = private_texts_on_disk(dir.path(), &TEXTS);
            let mut secrets = private.iter().collect::<Vec<_>>();
            for (why, texts) in &reasons {
                if texts.iter().any(|text| private.contains(text)) {
                    secrets.push(why);
                }
            }
            if secrets.is_empty() {
                continue;
            }
            let query = TEXTS.join(" ");
            let prompt = prompt_parts(&mut store, &query);
            let bundle = export(&mut store);
            let mut places = vec![("the prompt".to_string(), prompt)];
            for entry in std::fs::read_dir(&bundle.output_dir).unwrap() {
                let path = entry.unwrap().path();
                let content = std::fs::read_to_string(&path).unwrap();
                places.push((path.display().to_string(), content));
            }
            for (place, content) in &places {
                let content = one_line(content);
                for secret in &secrets {
                    assert!(
                        !content.contains(secret.as_str()),
                        "seed {seed}: {secret} is in {place} after\n{}",
                        steps.join("\n")
                    );
                }
            }
        }
    }
}

const RANDOM_SEQUENCES: u64 = 8;

#[test]
fn typing_the_saved_replacement_cannot_clear_a_planned_date() {
    let (_dir, mut store) = new_store();
    let rent = add_record(&mut store, "I rent in the city", PromotionState::Endorsed);
    let later = Some(Utc::now() + Duration::days(30));
    store
        .change_statement(&rent, replaced_by_text("I own a house", later, None))
        .unwrap();
    let error = store.change_statement(&rent, replaced_by_text("I own a house", None, None));
    let error = error.unwrap_err().to_string();
    assert_eq!(error, "Give a date: the new statement has not started yet");
    assert_eq!(
        current_ids(&mut store, "rent city house"),
        std::slice::from_ref(&rent)
    );
    let after = store.get_user_record(&rent).unwrap().validity;
    assert_eq!(after.valid_until, later);
    let houses = store
        .list_user_records()
        .unwrap()
        .into_iter()
        .filter(|record| record.content == "I own a house")
        .count();
    assert_eq!(houses, 1);
}

#[test]
fn retrying_a_failed_planned_typed_replacement_cannot_clear_the_date() {
    let (dir, mut store) = new_store();
    let rent = add_record(&mut store, "I rent in the city", PromotionState::Endorsed);
    let later = Some(Utc::now() + Duration::days(30));
    let planned = || replaced_by_text("I own a house", later, None);
    let result = while_blocked(&record_path(&dir, &rent), || {
        store.change_statement(&rent, planned())
    });
    assert!(result.is_err());

    let mut store = TwinStore::new(dir.path().to_path_buf());
    let retry = store.change_statement(&rent, replaced_by_text("I own a house", None, None));
    assert!(retry.is_err(), "a cleared date must not finish the retry");
    let houses = store
        .list_user_records()
        .unwrap()
        .into_iter()
        .filter(|record| record.content == "I own a house")
        .collect::<Vec<_>>();
    assert_eq!(houses.len(), 1);
    assert!(!houses[0].validity.is_current(Utc::now()));
    assert_eq!(
        current_ids(&mut store, "rent city house"),
        std::slice::from_ref(&rent)
    );
}

#[test]
fn a_new_setup_line_takes_the_dates_of_a_user_record_copy() {
    let later = Some(Utc::now() + Duration::days(30));

    // A planned replacement that lives only as a user record.
    let (_dir, mut store) = new_store();
    let rent = add_record(&mut store, "I rent in the city", PromotionState::Endorsed);
    store
        .change_statement(&rent, replaced_by_text("I own a house", later, None))
        .unwrap();
    save_lines(&mut store, &["I own a house"]);
    let items = items_with(&store, "I own a house");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].validity.valid_from, later);
    assert!(!items[0].validity.is_current(Utc::now()));
    let house = store
        .get_user_record(&rent)
        .unwrap()
        .validity
        .replaced_by()
        .unwrap()
        .to_string();
    let error = store.change_statement(&rent, replaced_by_id(&house, None));
    let error = error.unwrap_err().to_string();
    assert_eq!(error, "Give a date: the new statement has not started yet");
    assert_eq!(
        current_ids(&mut store, "rent city house"),
        std::slice::from_ref(&rent)
    );

    // A planned user record that has not started yet.
    let (_dir, mut store) = new_store();
    let house = store
        .create_user_record(UserRecordCreate {
            kind: UserRecordKind::Preference,
            content: "I own a house".to_string(),
            evidence_refs: Vec::new(),
            confidence: 0.9,
            origin: RecordOrigin::User,
            promotion_state: Some(PromotionState::Endorsed),
            valid_from: later,
            valid_until: None,
            links: Vec::new(),
            metadata: HashMap::new(),
        })
        .unwrap()
        .id;
    save_lines(&mut store, &["I own a house"]);
    let items = items_with(&store, "I own a house");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].validity.valid_from, later);
    assert!(!items[0].validity.is_current(Utc::now()));
    let rent = add_record(&mut store, "I rent in the city", PromotionState::Endorsed);
    let error = store.change_statement(&rent, replaced_by_id(&house, None));
    let error = error.unwrap_err().to_string();
    assert_eq!(error, "Pick a statement that is true now");
    let error = store.change_statement(&rent, replaced_by_text("I own a house", None, None));
    let error = error.unwrap_err().to_string();
    assert_eq!(error, "Give a date: the new statement has not started yet");
    assert_eq!(
        current_ids(&mut store, "rent city house"),
        std::slice::from_ref(&rent)
    );
}

#[test]
fn a_private_unprefixed_sentence_hides_the_note_backed_copy() {
    let sentence = "I prefer secret trains over planes.";
    let claim = format!("Note-backed preference: {sentence}");
    let notes = [note("n1", sentence)];
    for (record_state, item_action) in [
        (PromotionState::Private, MemoryDigestAction::Private),
        (PromotionState::NoTrain, MemoryDigestAction::NoTrain),
    ] {
        let (_dir, mut store) = new_store();
        let id = add_record(&mut store, sentence, PromotionState::Endorsed);
        store.run_constitution_inference_with_notes(&notes).unwrap();
        assert_eq!(items_with(&store, &claim).len(), 1);
        promote(&mut store, &id, record_state.clone());
        assert_stays_in(&mut store, "secret trains", sentence);

        let (_dir, mut store) = new_store();
        store.run_constitution_inference_with_notes(&notes).unwrap();
        let item = items_with(&store, &claim).remove(0).id;
        review(&mut store, &item, item_action);
        add_record(&mut store, sentence, PromotionState::Endorsed);
        save_lines(&mut store, &[sentence]);
        assert_stays_in(&mut store, "secret trains", claim.as_str());
        assert!(items_with(&store, sentence).is_empty());

        let (_dir, mut store) = new_store();
        let finding = format!("Interview finding: {sentence}");
        add_record(&mut store, &finding, PromotionState::Endorsed);
        let id = add_record(&mut store, sentence, PromotionState::Endorsed);
        promote(&mut store, &id, record_state);
        assert_stays_in(&mut store, "secret trains", finding.as_str());
    }
}

#[test]
fn a_private_gap_hides_the_note_backed_copy_of_its_sentence() {
    let sentence = "I prefer secret swims but I snooze the alarm";
    let claim = format!("Note-backed preference: {sentence}");
    for action in [MemoryDigestAction::Private, MemoryDigestAction::NoTrain] {
        let (_dir, mut store) = new_store();
        add_record(&mut store, sentence, PromotionState::Endorsed);
        store.run_constitution_inference_with_notes(&[]).unwrap();
        let notes = [note("n1", sentence)];
        store.run_constitution_inference_with_notes(&notes).unwrap();
        assert_eq!(items_with(&store, &claim).len(), 1);
        let gap = store.list_action_gaps().unwrap().remove(0);
        let request = ConstitutionReviewRequest {
            action,
            rationale: None,
        };
        store.review_action_gap(&gap.id, request).unwrap();
        assert_stays_in(&mut store, "secret swims", sentence);
        assert!(!prompt_has(&mut store, &claim));
    }
}

#[test]
fn a_closed_unprefixed_sentence_blocks_the_note_backed_copy() {
    let sentence = "I prefer trains over planes.";
    let claim = format!("Note-backed preference: {sentence}");
    let (_dir, mut store) = new_store();
    let id = add_record(&mut store, sentence, PromotionState::Endorsed);
    store.change_statement(&id, ended(None, None)).unwrap();
    let notes = [note("n1", sentence)];
    store.run_constitution_inference_with_notes(&notes).unwrap();
    assert!(items_with(&store, &claim).is_empty());
}

#[test]
fn typed_text_never_continues_a_statement_the_twin_does_not_use() {
    use super::super::records::fixed_sentence;
    let sentence = "Captures durable facts";
    for by_app in [false, true] {
        for date in [None, day(3)] {
            let (_dir, mut store) = new_store();
            let endorsed = PromotionState::Endorsed;
            let (earlier, state) = if by_app {
                let record = fixed_sentence(&mut store, sentence, endorsed, Vec::new());
                (record.id, PromotionState::Private)
            } else {
                let id = add_record(&mut store, sentence, endorsed);
                (id, PromotionState::Rejected)
            };
            store.run_constitution_inference().unwrap();
            promote(&mut store, &earlier, state);
            assert!(!prompt_has(&mut store, sentence));

            let old = add_record(&mut store, "Old view", PromotionState::Endorsed);
            let change = replaced_by_text(sentence, date, None);
            store.change_statement(&old, change).unwrap();
            assert!(prompt_has(&mut store, sentence), "{by_app} {date:?}");
            let approved = rows(&export(&mut store).approved_user_records.path);
            assert!(approved.iter().any(|row| row["content"] == sentence));
        }
    }

    // Also when it is the replacement that the old statement already has.
    for has_ended in [true, false] {
        let (_dir, mut store) = new_store();
        let rent = add_record(&mut store, "I rent in the city", PromotionState::Endorsed);
        let house = || replaced_by_text("I own a house", None, None);
        store.change_statement(&rent, house()).unwrap();
        let validity = store.get_user_record(&rent).unwrap().validity;
        let first = validity.replaced_by().unwrap();
        if has_ended {
            store.change_statement(first, ended(None, None)).unwrap();
        } else {
            promote(&mut store, first, PromotionState::Rejected);
        }
        assert!(current_ids(&mut store, "own house").is_empty());
        store.change_statement(&rent, house()).unwrap();
        assert_eq!(current_ids(&mut store, "own house").len(), 1);
    }

    // And when it is a principle that the user marked as not theirs.
    let (_dir, mut store) = new_store();
    save_lines(&mut store, &["I rent in the city"]);
    let rent = items_with(&store, "I rent in the city").remove(0).id;
    let house = || replaced_by_text("I own a house", None, None);
    store.change_statement(&rent, house()).unwrap();
    let first = items_with(&store, "I own a house").remove(0).id;
    review(&mut store, &first, MemoryDigestAction::NotMe);
    store.change_statement(&rent, house()).unwrap();
    assert_eq!(current_ids(&mut store, "own house").len(), 1);
}

#[test]
fn a_private_sentence_of_the_app_leaves_the_users_own_principle_alone() {
    use super::super::records::fixed_sentence;
    let sentence = "Captures durable facts";
    for typed in [true, false] {
        let (_dir, mut store) = new_store();
        fixed_sentence(&mut store, sentence, PromotionState::Private, Vec::new());
        save_lines(&mut store, &[sentence]);
        let own = items_with(&store, sentence).remove(0).id;
        let old = add_record(&mut store, "Old view", PromotionState::Endorsed);
        let change = if typed {
            replaced_by_text(sentence, None, None)
        } else {
            replaced_by_id(&own, None)
        };
        store.change_statement(&old, change).unwrap();
        let items = items_with(&store, sentence);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].status, ConstitutionStatus::Active);
        assert!(prompt_has(&mut store, sentence), "typed: {typed}");
    }
}

#[test]
fn a_lost_replacement_does_not_block_a_new_one() {
    for typed in ["I live on a boat", "I own a house"] {
        for damaged in [true, false] {
            let (dir, mut store) = new_store();
            let rent = add_record(&mut store, "I rent in the city", PromotionState::Endorsed);
            let house = replaced_by_text("I own a house", None, None);
            store.change_statement(&rent, house).unwrap();
            let validity = store.get_user_record(&rent).unwrap().validity;
            let path = record_path(&dir, validity.replaced_by().unwrap());
            if damaged {
                std::fs::write(&path, "{broken").unwrap();
            } else {
                std::fs::remove_file(&path).unwrap();
            }
            let mut store = TwinStore::new(dir.path().to_path_buf());
            let change = replaced_by_text(typed, None, None);
            store.change_statement(&rent, change).unwrap();
            assert!(prompt_has(&mut store, typed), "{typed} {damaged}");
        }
    }
}

#[test]
fn a_ranking_does_not_tell_the_reason_of_a_private_principle() {
    let (_dir, mut store) = new_store();
    let ranking = add_ranking(&mut store, PromotionState::Endorsed);
    let other = add_ranking(&mut store, PromotionState::Endorsed);
    let text = store.get_user_record(&ranking).unwrap().content;
    // Older versions made a principle from a ranking.
    save_lines(&mut store, &[&text]);
    let item = items_with(&store, &text).remove(0).id;
    let change = ended(None, Some("WHYSEC model"));
    assert_eq!(store.change_statement(&ranking, change).unwrap(), 2);
    let change = ended(None, Some("The model changed"));
    store.change_statement(&other, change).unwrap();
    assert_eq!(export(&mut store).belief_changes.count, 2);
    review(&mut store, &item, MemoryDigestAction::Private);
    assert_stays_in(&mut store, "WHYSEC", "the principle");
    // The other ranking ended in a change of its own.
    assert_eq!(export(&mut store).belief_changes.count, 1);
}

#[test]
fn saving_setup_does_not_bring_back_a_rejected_replacement() {
    for (typed, lists) in [(true, 1), (false, 1), (true, 2)] {
        let case = format!("typed: {typed}, lists: {lists}");
        let (_dir, mut store) = new_store();
        add_record(&mut store, "Alpha rule", PromotionState::Endorsed);
        let mut setup = store.get_constitution_setup().unwrap();
        setup.values = vec!["Alpha rule".to_string(), "Other".to_string()];
        if lists == 2 {
            setup.tastes = vec!["Alpha rule".to_string()];
        }
        store.save_constitution_setup(setup).unwrap();
        let alpha = items_with(&store, "Alpha rule").remove(0).id;
        let change = if typed {
            replaced_by_text("Beta rule", None, None)
        } else {
            let beta = add_record(&mut store, "Beta rule", PromotionState::Candidate);
            replaced_by_id(&beta, None)
        };
        store.change_statement(&alpha, change).unwrap();
        let records = store.list_user_records().unwrap();
        let beta = records.iter().find(|r| r.content == "Beta rule").unwrap();
        let beta = beta.id.clone();
        promote(&mut store, &beta, PromotionState::Rejected);

        save_setup_again(&mut store);
        save_setup_again(&mut store);
        assert!(!prompt_has(&mut store, "Beta rule"), "{case}");
        assert_eq!(items_with(&store, "Beta rule").len(), 1, "{case}");

        // The user can still change their mind: by endorsing it, or by typing the line again.
        promote(&mut store, &beta, PromotionState::Endorsed);
        assert!(prompt_has(&mut store, "Beta rule"), "{case}");
        promote(&mut store, &beta, PromotionState::Rejected);
        save_lines(&mut store, &["Other"]);
        assert!(!prompt_has(&mut store, "Beta rule"), "{case}");
        save_lines(&mut store, &["Other", "Beta rule"]);
        assert!(prompt_has(&mut store, "Beta rule"), "{case}");
    }
}

#[test]
fn saving_setup_does_not_bring_back_a_picked_sentence_that_became_private() {
    use super::super::records::fixed_sentence;
    let sentence = "Captures durable facts";
    let (_dir, mut store) = new_store();
    save_lines(&mut store, &["Alpha rule"]);
    let app = fixed_sentence(&mut store, sentence, PromotionState::Endorsed, Vec::new()).id;
    let alpha = items_with(&store, "Alpha rule").remove(0).id;
    store
        .change_statement(&alpha, replaced_by_id(&app, None))
        .unwrap();
    promote(&mut store, &app, PromotionState::Private);
    save_setup_again(&mut store);
    assert_stays_in(&mut store, sentence, "the picked sentence");
}

/// Setup with one line in one or two lists, and the id of its principle.
fn setup_with(store: &mut TwinStore, line: &str, lists: usize) -> String {
    let mut setup = store.get_constitution_setup().unwrap();
    setup.values = vec![line.to_string(), "Other".to_string()];
    if lists == 2 {
        setup.tastes = vec![line.to_string()];
    }
    store.save_constitution_setup(setup).unwrap();
    items_with(store, line).remove(0).id
}

fn record_with(store: &mut TwinStore, content: &str) -> String {
    let mut records = store.list_user_records().unwrap();
    records.retain(|record| record.content == content);
    records.remove(0).id
}

#[test]
fn a_rejected_replacement_stays_out_wherever_its_principle_came_from() {
    // Run Constitution had made a principle from the picked record, in no list of Setup.
    for saved_first in [false, true] {
        let (_dir, mut store) = new_store();
        add_record(&mut store, "Alpha rule", PromotionState::Endorsed);
        let alpha = setup_with(&mut store, "Alpha rule", 1);
        let beta = add_record(&mut store, "Beta rule", PromotionState::Candidate);
        store.run_constitution_inference().unwrap();
        store
            .change_statement(&alpha, replaced_by_id(&beta, None))
            .unwrap();
        if saved_first {
            save_setup_again(&mut store);
            assert_eq!(items_with(&store, "Beta rule").len(), 2);
        }
        promote(&mut store, &beta, PromotionState::Rejected);
        save_setup_again(&mut store);
        let case = format!("saved first: {saved_first}");
        assert!(!prompt_has(&mut store, "Beta rule"), "{case}");
    }

    // Run Constitution had made the principle of the old line.
    let (_dir, mut store) = new_store();
    add_record(&mut store, "I value trains", PromotionState::Endorsed);
    store.run_constitution_inference().unwrap();
    let old = setup_with(&mut store, "I value trains", 1);
    store
        .change_statement(&old, replaced_by_text("I value planes", None, None))
        .unwrap();
    let planes = record_with(&mut store, "I value planes");
    promote(&mut store, &planes, PromotionState::Rejected);
    save_setup_again(&mut store);
    assert!(!prompt_has(&mut store, "I value planes"));

    // Two lists: saved before the rejection, and taken out of one list after it.
    let (_dir, mut store) = new_store();
    add_record(&mut store, "Alpha rule", PromotionState::Endorsed);
    let alpha = setup_with(&mut store, "Alpha rule", 2);
    store
        .change_statement(&alpha, replaced_by_text("Beta rule", None, None))
        .unwrap();
    save_setup_again(&mut store);
    assert_eq!(items_with(&store, "Beta rule").len(), 2);
    let beta = record_with(&mut store, "Beta rule");
    promote(&mut store, &beta, PromotionState::Rejected);
    assert!(!prompt_has(&mut store, "Beta rule"));
    for lines in [["Other"].as_slice(), &["Other", "Third"]] {
        save_lines(&mut store, lines);
        assert!(!prompt_has(&mut store, "Beta rule"), "{lines:?}");
    }
}

#[test]
fn a_replacement_rejected_on_its_card_does_not_return_through_another_list() {
    let (_dir, mut store) = new_store();
    let alpha = setup_with(&mut store, "Alpha rule", 2);
    store
        .change_statement(&alpha, replaced_by_text("Beta rule", None, None))
        .unwrap();
    let beta = items_with(&store, "Beta rule").remove(0).id;
    review(&mut store, &beta, MemoryDigestAction::NotMe);
    save_setup_again(&mut store);
    assert!(!prompt_has(&mut store, "Beta rule"));

    // One from a note is in no list of Setup.
    let trains = "Note-backed preference: I prefer trains over planes.";
    let (_dir, mut store) = new_store();
    let alpha = setup_with(&mut store, "Alpha rule", 1);
    let notes = [note("n1", "I prefer trains over planes.")];
    store.run_constitution_inference_with_notes(&notes).unwrap();
    let picked = items_with(&store, trains).remove(0).id;
    store
        .change_statement(&alpha, replaced_by_id(&picked, None))
        .unwrap();
    review(&mut store, &picked, MemoryDigestAction::NotMe);
    save_setup_again(&mut store);
    assert!(!prompt_has(&mut store, "I prefer trains over planes."));
}

#[test]
fn a_principle_kept_after_its_record_was_rejected_counts() {
    for (action, state) in [
        (MemoryDigestAction::Keep, PromotionState::Endorsed),
        (MemoryDigestAction::Soften, PromotionState::Candidate),
    ] {
        let (dir, mut store) = new_store();
        add_record(&mut store, "Alpha rule", PromotionState::Endorsed);
        let alpha = setup_with(&mut store, "Alpha rule", 1);
        store
            .change_statement(&alpha, replaced_by_text("Beta rule", None, None))
            .unwrap();
        let record = record_with(&mut store, "Beta rule");
        promote(&mut store, &record, PromotionState::Rejected);
        let beta = items_with(&store, "Beta rule").remove(0).id;
        // Again after a failed write.
        let request = || ConstitutionReviewRequest {
            action: action.clone(),
            rationale: Some("I was tired".to_string()),
        };
        let path = record_path(&dir, &record);
        let failed = while_blocked(&path, || store.review_constitution_item(&beta, request()));
        assert!(failed.is_err());
        store.review_constitution_item(&beta, request()).unwrap();
        let mut store = TwinStore::new(dir.path().to_path_buf());
        assert!(prompt_has(&mut store, "Beta rule"), "{action:?}");
        let kept = store.get_user_record(&record).unwrap();
        assert_eq!(kept.promotion_state, state);
        let history = serde_json::to_string(&kept.metadata).unwrap();
        assert!(history.contains("I was tired"), "{history}");
        save_setup_again(&mut store);
        assert!(prompt_has(&mut store, "Beta rule"), "{action:?}");
        // The last decision counts, on the record or on the card.
        promote(&mut store, &record, PromotionState::Rejected);
        save_setup_again(&mut store);
        assert!(!prompt_has(&mut store, "Beta rule"), "{action:?}");
        // Right after a start.
        let mut store = TwinStore::new(dir.path().to_path_buf());
        review(&mut store, &beta, action.clone());
        assert!(prompt_has(&mut store, "Beta rule"), "{action:?}");
        review(&mut store, &beta, MemoryDigestAction::NotMe);
        promote(&mut store, &record, PromotionState::Rejected);
        save_setup_again(&mut store);
        assert!(!prompt_has(&mut store, "Beta rule"), "{action:?}");
    }

    // One made from a private sentence stays hidden.
    let (_dir, mut store) = new_store();
    let id = add_record(&mut store, "Beta rule", PromotionState::Endorsed);
    store.run_constitution_inference().unwrap();
    promote(&mut store, &id, PromotionState::Private);
    let beta = items_with(&store, "Beta rule").remove(0).id;
    review(&mut store, &beta, MemoryDigestAction::Keep);
    assert_stays_in(&mut store, "Beta rule", "kept");

    // One that still counts through another record leaves the rejected one alone.
    let (_dir, mut store) = new_store();
    let rejected = add_record(&mut store, "Beta rule", PromotionState::Endorsed);
    let other = add_record(&mut store, "Beta rule", PromotionState::Candidate);
    store.run_constitution_inference().unwrap();
    let beta = items_with(&store, "Beta rule").remove(0);
    assert_eq!(beta.linked_record_ids.len(), 2);
    promote(&mut store, &rejected, PromotionState::Rejected);
    review(&mut store, &beta.id, MemoryDigestAction::Keep);
    let state = |store: &mut TwinStore, id| store.get_user_record(id).unwrap().promotion_state;
    assert_eq!(state(&mut store, &rejected), PromotionState::Rejected);
    assert_eq!(state(&mut store, &other), PromotionState::Candidate);
}

#[test]
fn keeping_a_closed_principle_does_not_bring_back_its_rejected_record() {
    for closed_by in ["replaced", "ended", "dropped", "record ended"] {
        for action in [MemoryDigestAction::Keep, MemoryDigestAction::Soften] {
            let (_dir, mut store) = new_store();
            add_record(&mut store, "Alpha rule", PromotionState::Endorsed);
            let alpha = setup_with(&mut store, "Alpha rule", 1);
            store
                .change_statement(&alpha, replaced_by_text("Beta rule", None, None))
                .unwrap();
            let record = record_with(&mut store, "Beta rule");
            promote(&mut store, &record, PromotionState::Rejected);
            let beta = items_with(&store, "Beta rule").remove(0).id;
            match closed_by {
                "replaced" => {
                    let change = replaced_by_text("Gamma rule", None, None);
                    store.change_statement(&beta, change).unwrap();
                }
                "ended" => {
                    store.change_statement(&beta, ended(None, None)).unwrap();
                }
                "record ended" => {
                    // A card that was rejected stays open when its record is closed.
                    review(&mut store, &beta, MemoryDigestAction::NotMe);
                    promote(&mut store, &record, PromotionState::Endorsed);
                    store.change_statement(&record, ended(None, None)).unwrap();
                    promote(&mut store, &record, PromotionState::Rejected);
                }
                _ => save_lines(&mut store, &["Other"]),
            }
            review(&mut store, &beta, action.clone());
            let kept = store.get_user_record(&record).unwrap();
            assert_eq!(kept.promotion_state, PromotionState::Rejected);
            let ids = current_ids(&mut store, "Beta rule");
            assert!(!ids.contains(&record), "{closed_by}");
            assert!(!ids.contains(&beta), "{closed_by}");
        }
    }
}

#[test]
fn a_guess_of_the_app_does_not_bring_back_a_rejected_replacement() {
    // Another record has the same text, but the user never confirmed it.
    let (_dir, mut store) = new_store();
    add_record(&mut store, "Alpha rule", PromotionState::Endorsed);
    let alpha = setup_with(&mut store, "Alpha rule", 2);
    store
        .change_statement(&alpha, replaced_by_text("Beta rule", None, None))
        .unwrap();
    let beta = record_with(&mut store, "Beta rule");
    add_record(&mut store, "Beta rule", PromotionState::Candidate);
    promote(&mut store, &beta, PromotionState::Rejected);
    save_setup_again(&mut store);
    assert_eq!(items_with(&store, "Beta rule").len(), 1);

    // Run Constitution guesses the principle again after it was rejected on its card.
    let (_dir, mut store) = new_store();
    add_record(&mut store, "Alpha rule", PromotionState::Endorsed);
    let alpha = setup_with(&mut store, "Alpha rule", 2);
    store
        .change_statement(&alpha, replaced_by_text("Beta rule", None, None))
        .unwrap();
    let card = items_with(&store, "Beta rule").remove(0).id;
    review(&mut store, &card, MemoryDigestAction::NotMe);
    store.run_constitution_inference().unwrap();
    save_setup_again(&mut store);
    let items = items_with(&store, "Beta rule");
    assert!(items.iter().all(|i| i.status != ConstitutionStatus::Active));
}

#[test]
fn a_rejected_replacement_is_known_after_later_changes() {
    // Written another way, and the old statement is true again.
    let (_dir, mut store) = new_store();
    add_record(&mut store, "Alpha rule", PromotionState::Endorsed);
    let alpha = setup_with(&mut store, "Alpha rule", 2);
    store
        .change_statement(&alpha, replaced_by_text("Beta\nRULE ", None, None))
        .unwrap();
    let mut records = store.list_user_records().unwrap();
    records.retain(|record| record.content.contains("RULE"));
    promote(&mut store, &records[0].id, PromotionState::Rejected);
    let still_true = StatementChange::StillTrue { valid_from: None };
    store.change_statement(&alpha, still_true).unwrap();
    save_setup_again(&mut store);
    assert!(!prompt_has(&mut store, "RULE"));

    // The same without a record, rejected on its card.
    let (_dir, mut store) = new_store();
    let alpha = setup_with(&mut store, "Alpha rule", 2);
    store
        .change_statement(&alpha, replaced_by_text("Beta\nRULE ", None, None))
        .unwrap();
    let mut items = store.list_constitution_items().unwrap();
    items.retain(|item| item.claim.contains("RULE"));
    review(&mut store, &items[0].id, MemoryDigestAction::NotMe);
    save_setup_again(&mut store);
    assert!(!prompt_has(&mut store, "RULE"));

    // The old principle was rejected before its record was replaced.
    let (_dir, mut store) = new_store();
    let record = add_record(&mut store, "Alpha rule", PromotionState::Endorsed);
    let alpha = setup_with(&mut store, "Alpha rule", 1);
    review(&mut store, &alpha, MemoryDigestAction::NotMe);
    store
        .change_statement(&record, replaced_by_text("Beta rule", None, None))
        .unwrap();
    let beta = record_with(&mut store, "Beta rule");
    promote(&mut store, &beta, PromotionState::Rejected);
    let mut setup = store.get_constitution_setup().unwrap();
    assert!(setup.values.contains(&"Beta rule".to_string()));
    save_setup_again(&mut store);
    assert!(!prompt_has(&mut store, "Beta rule"));

    // Typed in another list it counts, and taking it out there leaves the rejection.
    setup.tastes = vec!["Beta rule".to_string()];
    store.save_constitution_setup(setup.clone()).unwrap();
    assert!(prompt_has(&mut store, "Beta rule"));
    setup.tastes.clear();
    store.save_constitution_setup(setup).unwrap();
    assert!(!prompt_has(&mut store, "Beta rule"));
}

#[test]
fn a_typed_line_stays_when_a_suggestion_with_its_text_is_rejected() {
    let (_dir, mut store) = new_store();
    let id = add_record(&mut store, "I value trains", PromotionState::Candidate);
    // Its principle was there before the line, so the line got none of its own.
    store.run_constitution_inference().unwrap();
    save_lines(&mut store, &["I value trains"]);
    assert_eq!(items_with(&store, "I value trains").len(), 1);
    promote(&mut store, &id, PromotionState::Rejected);
    save_setup_again(&mut store);
    assert!(prompt_has(&mut store, "I value trains"));
}

#[test]
fn a_text_chosen_again_gets_a_principle_in_its_new_list() {
    for rejected in [false, true] {
        let (_dir, mut store) = new_store();
        add_record(&mut store, "Alpha rule", PromotionState::Endorsed);
        let mut setup = store.get_constitution_setup().unwrap();
        setup.values = vec!["Alpha rule".to_string()];
        setup.tastes = vec!["Gamma rule".to_string()];
        store.save_constitution_setup(setup).unwrap();
        let alpha = items_with(&store, "Alpha rule").remove(0).id;
        store
            .change_statement(&alpha, replaced_by_text("Beta rule", None, None))
            .unwrap();
        let beta = record_with(&mut store, "Beta rule");
        if rejected {
            promote(&mut store, &beta, PromotionState::Rejected);
            save_lines(&mut store, &[]);
        } else {
            store.change_statement(&beta, ended(None, None)).unwrap();
        }
        save_lines(&mut store, &["Beta rule"]);

        let gamma = items_with(&store, "Gamma rule").remove(0).id;
        store
            .change_statement(&gamma, replaced_by_text("Beta rule", None, None))
            .unwrap();
        save_setup_again(&mut store);
        save_lines(&mut store, &[]);
        let setup = store.get_constitution_setup().unwrap();
        assert_eq!(setup.tastes, ["Beta rule"], "rejected: {rejected}");
        let has_it = prompt_has(&mut store, "Beta rule");
        assert!(has_it, "rejected: {rejected}");
    }
}

#[test]
fn a_rejected_line_typed_again_counts_after_a_failed_save() {
    let (_dir, mut store) = new_store();
    add_record(&mut store, "Alpha rule", PromotionState::Endorsed);
    let alpha = setup_with(&mut store, "Alpha rule", 1);
    store
        .change_statement(&alpha, replaced_by_text("Beta rule", None, None))
        .unwrap();
    let beta = record_with(&mut store, "Beta rule");
    promote(&mut store, &beta, PromotionState::Rejected);
    save_lines(&mut store, &["Other"]);

    let mut setup = store.get_constitution_setup().unwrap();
    setup.values = vec!["Beta rule".to_string()];
    let trace = store.trace_file_path("constitution-setup");
    let failed = while_blocked(&trace, || store.save_constitution_setup(setup.clone()));
    assert!(failed.is_err());
    assert!(prompt_has(&mut store, "Other"));
    store.save_constitution_setup(setup).unwrap();
    assert!(prompt_has(&mut store, "Beta rule"));
}

#[test]
fn a_replaced_fact_keeps_its_line_in_every_list() {
    let (_dir, mut store) = new_store();
    let fact = add_record(&mut store, "Alpha rule", PromotionState::Endorsed);
    let mut record = store.get_user_record(&fact).unwrap();
    record.kind = UserRecordKind::Fact;
    store.save_record(record).unwrap();
    let alpha = setup_with(&mut store, "Alpha rule", 2);
    store
        .change_statement(&alpha, replaced_by_text("Beta rule", None, None))
        .unwrap();
    save_setup_again(&mut store);
    assert_eq!(items_with(&store, "Beta rule").len(), 2);
}

/// A private case whose reason holds this text among other words. Returns its id.
fn private_case_with(store: &mut TwinStore, text: &str) -> String {
    private_case(store, format!("{text}. My doctor told me so."))
}

fn private_case(store: &mut TwinStore, reason: String) -> String {
    let quote = |text: String| CaseQuote {
        text,
        speaker: None,
        ..Default::default()
    };
    let event = store
        .append_trace_event("chat-9", TraceEventType::FeedbackRecorded, Value::Null)
        .unwrap();
    let case = store
        .record_choice(RecordedChoice {
            pick: RecordedPick::MatchesMe,
            situation: vec![quote("Which way do I go to Berlin?".to_string())],
            options: Vec::new(),
            picked: Vec::new(),
            reason,
            session_id: "chat-9".to_string(),
            tile_ids: Vec::new(),
            event,
            local_only: false,
        })
        .unwrap();
    let state = PromotionState::Private;
    store.review_case(&case.id, state).unwrap().id
}

#[test]
fn a_replacement_that_a_private_case_hides_counts_again_when_the_mark_is_lifted() {
    // With a record, the line in the other list waits for its principle until the mark is lifted.
    for (has_record, count) in [(true, 1), (false, 2)] {
        let (_dir, mut store) = new_store();
        if has_record {
            add_record(&mut store, "Alpha rule", PromotionState::Endorsed);
        }
        let alpha = setup_with(&mut store, "Alpha rule", 2);
        let new = "I prefer trains over planes";
        store
            .change_statement(&alpha, replaced_by_text(new, None, None))
            .unwrap();
        let case = private_case_with(&mut store, new);
        for _ in 0..2 {
            save_setup_again(&mut store);
            assert_stays_in(&mut store, new, "a private case has it");
            assert_eq!(items_with(&store, new).len(), count, "{has_record}");
        }

        store.review_case(&case, PromotionState::Endorsed).unwrap();
        assert!(prompt_has(&mut store, new), "{has_record}");
        save_setup_again(&mut store);
        assert_eq!(items_with(&store, new).len(), 2, "{has_record}");
        assert!(prompt_has(&mut store, new), "{has_record}");
    }
}

#[test]
fn what_a_private_case_hides_is_not_made_twice() {
    let (_dir, mut store) = new_store();
    let line = "I prefer trains over planes";
    let sentence = "I prefer quiet hotels near the station.";
    let claim = "Note-backed preference: I prefer quiet hotels near the station.";
    let notes = [note("n1", sentence)];
    save_lines(&mut store, &[line]);
    store
        .record_decision_episode(DecisionEpisodeCreate {
            id: "decision-1".to_string(),
            session_id: "chat-1".to_string(),
            tile_id: "tile-1".to_string(),
            decision: "How do I travel?".to_string(),
            options: Vec::new(),
            stakes: None,
            initial_leaning: Some("Take the slow night train".to_string()),
            review_date: None,
            primitive_assessment: PrimitiveDecisionAssessment::default(),
            context_version: None,
            repeat_of: None,
        })
        .unwrap();
    let outcome = serde_json::json!({"chosen_option": "Book the early flight"});
    let outcome = serde_json::from_value::<DecisionOutcomeUpdate>(outcome).unwrap();
    store
        .update_decision_outcome("decision-1", outcome)
        .unwrap();
    store.run_constitution_inference_with_notes(&notes).unwrap();
    let counts = |store: &TwinStore| {
        let gaps = store.list_action_gaps().unwrap().len();
        (
            items_with(store, line).len(),
            items_with(store, claim).len(),
            gaps,
        )
    };
    assert_eq!(counts(&store), (1, 1, 1));

    let cases = [line, sentence, "Take the slow night train"]
        .map(|text| private_case_with(&mut store, text));
    for _ in 0..2 {
        save_setup_again(&mut store);
        store.run_constitution_inference_with_notes(&notes).unwrap();
        assert_eq!(counts(&store), (1, 1, 1));
    }
    assert_stays_in(&mut store, line, "a private case has it");
    for case in cases {
        store.review_case(&case, PromotionState::Endorsed).unwrap();
    }
    assert!(prompt_has(&mut store, line));
}

#[test]
fn keeping_a_rejected_principle_does_not_show_what_a_private_case_hides() {
    for action in [MemoryDigestAction::Keep, MemoryDigestAction::Soften] {
        let (_dir, mut store) = new_store();
        add_record(&mut store, "Alpha rule", PromotionState::Endorsed);
        let alpha = setup_with(&mut store, "Alpha rule", 1);
        let new = "I prefer trains over planes";
        store
            .change_statement(&alpha, replaced_by_text(new, None, None))
            .unwrap();
        let record = record_with(&mut store, new);
        promote(&mut store, &record, PromotionState::Rejected);
        let case = private_case_with(&mut store, new);
        let item = items_with(&store, new).remove(0).id;
        review(&mut store, &item, action.clone());
        let kept = store.get_user_record(&record).unwrap().promotion_state;
        assert_ne!(kept, PromotionState::Rejected);
        assert_stays_in(&mut store, new, "a private case has it");
        // The user kept it, so it counts as soon as the case is not private any more.
        store.review_case(&case, PromotionState::Endorsed).unwrap();
        assert!(prompt_has(&mut store, new), "{action:?}");
    }
}

#[test]
fn a_typed_replacement_that_failed_is_not_made_twice_when_a_private_case_has_it() {
    let new = "I prefer trains over planes";
    let (dir, mut store) = new_store();
    let id = add_record(&mut store, "Alpha rule", PromotionState::Endorsed);
    let case = private_case_with(&mut store, new);
    let change = || replaced_by_text(new, None, None);
    let result = while_blocked(&record_path(&dir, &id), || {
        store.change_statement(&id, change())
    });
    assert!(result.is_err());
    store.change_statement(&id, change()).unwrap();
    let records = store.list_user_records().unwrap();
    assert_eq!(records.iter().filter(|r| r.content == new).count(), 1);
    assert_stays_in(&mut store, new, "a private case has it");
    store.review_case(&case, PromotionState::Endorsed).unwrap();
    assert!(prompt_has(&mut store, new));
}

#[test]
fn a_principle_hidden_with_its_record_gets_no_second_one() {
    let (_dir, mut store) = new_store();
    let id = add_record(&mut store, "I value honesty", PromotionState::Endorsed);
    let mut record = store.get_user_record(&id).unwrap();
    let note = Value::from("I told him a lie");
    record.metadata.insert("rationale".to_string(), note);
    store.save_record(record).unwrap();
    store.run_constitution_inference().unwrap();
    assert_eq!(items_with(&store, "I value honesty").len(), 1);

    let case = private_case_with(&mut store, "I told him a lie");
    save_lines(&mut store, &["I value honesty"]);
    store.review_case(&case, PromotionState::Endorsed).unwrap();
    assert_eq!(items_with(&store, "I value honesty").len(), 1);
    assert!(prompt_has(&mut store, "I value honesty"));
}

#[test]
fn a_new_statement_with_the_words_of_a_private_case_counts_when_the_mark_is_lifted() {
    let (_dir, mut store) = new_store();
    let old = setup_with(&mut store, "My family comes first", 1);
    let new = "I told him a lie";
    let case = private_case(&mut store, new.to_string());
    store
        .change_statement(&old, replaced_by_text(new, None, None))
        .unwrap();
    assert!(!prompt_has(&mut store, new));
    store.review_case(&case, PromotionState::Endorsed).unwrap();
    assert!(prompt_has(&mut store, new));
}
