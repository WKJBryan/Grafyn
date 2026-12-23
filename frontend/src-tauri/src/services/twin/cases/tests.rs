use super::*;
use crate::models::twin::{
    ActionGapCreate, ConstitutionItemCreate, ConstitutionReviewRequest, MemoryDigestAction,
    PromptTarget, RecordOrigin, RecordedPick, TraceEventType, TwinExportRequest, UserRecord,
    UserRecordCreate, UserRecordKind,
};
use serde_json::json;
use tempfile::{tempdir, TempDir};

const QUERY: &str = "repair or sell the van";

fn new_store() -> (TwinStore, TempDir) {
    let dir = tempdir().expect("temp dir should be created");
    (TwinStore::new(dir.path().to_path_buf()), dir)
}

fn mine(text: &str) -> CaseQuote {
    CaseQuote {
        text: text.to_string(),
        speaker: None,
    }
}

/// An answer to a prompt that had these twin sources.
fn ask(store: &mut TwinStore, session_id: &str, tile_id: &str, sources: &[&str]) {
    store
        .append_trace_event(
            session_id,
            TraceEventType::PromptSubmitted,
            json!({"tile_id": tile_id, "action_gap_ids": [], "decision_case_ids": sources}),
        )
        .expect("prompt should append");
}

/// "Matches Me" on an answer about the van, with this typed reason.
fn case_with(store: &mut TwinStore, session_id: &str, reason: &str) -> LearnedCase {
    let event = store
        .append_trace_event(
            session_id,
            TraceEventType::FeedbackRecorded,
            json!({"feedback_type": "accept", "rationale": reason}),
        )
        .expect("event should append");
    store
        .record_choice(RecordedChoice {
            pick: RecordedPick::MatchesMe,
            situation: vec![mine("Do I repair or sell the van?")],
            options: Vec::new(),
            picked: vec![CaseQuote {
                text: "Sell it while it still runs.".to_string(),
                speaker: Some("Model A".to_string()),
            }],
            reason: reason.to_string(),
            session_id: session_id.to_string(),
            tile_ids: vec!["tile-1".to_string()],
            event,
            local_only: false,
        })
        .expect("case should save")
}

fn approved_case(store: &mut TwinStore, session_id: &str, reason: &str) -> LearnedCase {
    let case = case_with(store, session_id, reason);
    store
        .review_case(&case.id, PromotionState::Endorsed)
        .expect("case should be approved")
}

fn record(store: &mut TwinStore, content: &str) -> String {
    let record = UserRecordCreate {
        kind: UserRecordKind::Fact,
        content: content.to_string(),
        origin: RecordOrigin::User,
        evidence_refs: Vec::new(),
        confidence: 0.9,
        promotion_state: Some(PromotionState::Endorsed),
        valid_from: None,
        valid_until: None,
        links: Vec::new(),
        metadata: Default::default(),
    };
    store.create_user_record(record).expect("record").id
}

fn mark(store: &mut TwinStore, record_id: &str, state: PromotionState) {
    store
        .set_user_record_promotion(record_id, state, None)
        .expect("record should be marked");
}

/// All ids a prompt with this target gets, for a question about the van.
fn ids_in_prompt(store: &mut TwinStore, target: PromptTarget<'_>) -> Vec<String> {
    let (approved, candidates, items, gaps, cases, _) = store
        .select_twin_context(QUERY, QUERY, target, 5)
        .expect("context should select");
    let records = approved.into_iter().chain(candidates);
    let mut ids = records.map(|record| record.id).collect::<Vec<_>>();
    ids.extend(items.into_iter().map(|item| item.id));
    ids.extend(gaps.into_iter().map(|gap| gap.id));
    ids.extend(cases.iter().map(|case| case.id().to_string()));
    ids
}

fn is_in_prompt(store: &mut TwinStore, id: &str) -> bool {
    ids_in_prompt(store, PromptTarget::default()).contains(&id.to_string())
}

/// All files of the export in one text.
fn exported(store: &mut TwinStore) -> String {
    let bundle = store
        .export_bundle(TwinExportRequest::default())
        .expect("export should succeed");
    std::fs::read_dir(&bundle.output_dir)
        .expect("bundle should list")
        .map(|entry| std::fs::read_to_string(entry.expect("entry").path()).expect("text"))
        .collect()
}

#[test]
fn only_an_approved_case_reaches_a_prompt() {
    let (mut store, _dir) = new_store();
    ask(&mut store, "chat-1", "tile-1", &[]);
    let case = case_with(&mut store, "chat-1", "I never use it.");
    assert_eq!(case.state, PromotionState::Candidate);
    assert_eq!(case.reviewed_at, None);
    assert!(!is_in_prompt(&mut store, &case.id));

    for (state, is_used) in [
        (PromotionState::Endorsed, true),
        (PromotionState::Rejected, false),
        (PromotionState::Private, false),
        (PromotionState::NoTrain, false),
        (PromotionState::Candidate, false),
    ] {
        let reviewed = store.review_case(&case.id, state.clone()).expect("review");
        assert_eq!(
            reviewed.reviewed_at.is_some(),
            state != PromotionState::Candidate
        );
        assert_eq!(is_in_prompt(&mut store, &case.id), is_used, "{state:?}");
    }
}

#[test]
fn a_decision_gets_no_case_from_its_own_chat_and_a_cloud_prompt_none_from_a_local_one() {
    let (mut store, _dir) = new_store();
    ask(&mut store, "chat-1", "tile-1", &[]);
    let case = approved_case(&mut store, "chat-1", "I never use it.");
    let has_case = |store: &mut TwinStore, session_id, runs_locally| {
        let target = PromptTarget {
            episode_id: None,
            session_id,
            runs_locally,
        };
        ids_in_prompt(store, target).contains(&case.id)
    };
    assert!(!has_case(&mut store, Some("chat-1"), false));
    assert!(has_case(&mut store, Some("chat-2"), false));

    let mut local = case.clone();
    local.local_only = true;
    store.write_case_file(&local).expect("case should save");
    assert!(!has_case(&mut store, None, false));
    assert!(has_case(&mut store, None, true));
}

#[test]
fn a_case_with_the_words_of_a_private_statement_is_left_out_until_the_mark_is_lifted() {
    for (private, reason) in [
        ("I left because of my boss.", "I left because of my boss."),
        ("I left because of my boss", "i left  because of my boss!"),
        (
            "Interview finding: I left because of my boss.",
            "I left because of my boss.",
        ),
        (
            "I left because of my boss. Nobody at work knows it.",
            "Nobody at work knows it.",
        ),
        ("我讨厌出差。", "我讨厌出差，所以选了远程的工作。"),
    ] {
        let (mut store, _dir) = new_store();
        ask(&mut store, "chat-1", "tile-1", &[]);
        let case = approved_case(&mut store, "chat-1", reason);
        let other = approved_case(&mut store, "chat-1", "I never use it.");
        let record_id = record(&mut store, private);
        for state in [PromotionState::Private, PromotionState::NoTrain] {
            mark(&mut store, &record_id, state);
            assert!(!is_in_prompt(&mut store, &case.id), "{reason}");
            assert!(is_in_prompt(&mut store, &other.id), "{reason}");
            let export = exported(&mut store);
            // Neither the case nor the click behind it, which has the same words.
            assert!(!export.contains(reason), "{reason}");
            assert!(!export.contains(&case.event_id), "{reason}");
            assert!(export.contains(&other.id) && export.contains(&other.event_id));
        }

        mark(&mut store, &record_id, PromotionState::Endorsed);
        assert!(is_in_prompt(&mut store, &case.id), "{reason}");
        assert!(exported(&mut store).contains(&case.event_id), "{reason}");
    }
}

#[test]
fn a_private_case_hides_what_holds_its_words_until_the_mark_is_lifted() {
    let (mut store, _dir) = new_store();
    ask(&mut store, "chat-1", "tile-1", &[]);
    let secret = "I sell the van because of my debts";
    let case = approved_case(&mut store, "chat-1", &format!("{secret}. It hurts."));
    let twin = approved_case(&mut store, "chat-2", secret);
    let gap = store
        .create_action_gap(ActionGapCreate {
            stated_value: "I would repair the van myself.".to_string(),
            revealed_behavior: format!("{secret}!"),
            driver_hypothesis: None,
            somatic_taste_signal: None,
            decision_risk: "Sells the van too fast".to_string(),
            evidence_refs: Vec::new(),
            linked_record_ids: Vec::new(),
            confidence: 0.9,
            status: crate::models::twin::ConstitutionStatus::Active,
        })
        .expect("gap should save");
    let item = store
        .create_constitution_item(ConstitutionItemCreate {
            claim: format!("Interview finding: {secret}"),
            dimension: "values".to_string(),
            scope: Vec::new(),
            priority: 0.9,
            confidence: 0.9,
            status: crate::models::twin::ConstitutionStatus::Active,
            evidence_refs: Vec::new(),
            tensions: Vec::new(),
            linked_record_ids: Vec::new(),
            source: None,
        })
        .expect("item should save");
    let copies = [record(&mut store, secret), item.id, gap.id, twin.id];
    let is_in_all = |store: &mut TwinStore, expected: bool| {
        let ids = ids_in_prompt(store, PromptTarget::default());
        let export = exported(store);
        for id in copies.iter().chain([&case.id]) {
            assert_eq!(ids.contains(id), expected, "{id} in the prompt");
            assert_eq!(export.contains(id.as_str()), expected, "{id} in the export");
        }
        assert_eq!(export.contains("because of my debts"), expected);
    };

    is_in_all(&mut store, true);
    store
        .review_case(&case.id, PromotionState::Private)
        .expect("case should be marked");
    is_in_all(&mut store, false);
    store
        .review_case(&case.id, PromotionState::Endorsed)
        .expect("the mark should lift");
    is_in_all(&mut store, true);
}

#[test]
fn a_private_item_hides_a_case_with_its_words() {
    let (mut store, _dir) = new_store();
    ask(&mut store, "chat-1", "tile-1", &[]);
    let case = approved_case(&mut store, "chat-1", "I left because of my boss. So what.");
    let item = store
        .create_constitution_item(ConstitutionItemCreate {
            claim: "I left because of my boss.".to_string(),
            dimension: "values".to_string(),
            scope: Vec::new(),
            priority: 0.9,
            confidence: 0.9,
            status: crate::models::twin::ConstitutionStatus::Active,
            evidence_refs: Vec::new(),
            tensions: Vec::new(),
            linked_record_ids: Vec::new(),
            source: None,
        })
        .expect("item should save");
    assert!(is_in_prompt(&mut store, &case.id));
    store
        .review_constitution_item(
            &item.id,
            ConstitutionReviewRequest {
                action: MemoryDigestAction::Private,
                rationale: None,
            },
        )
        .expect("item should be marked");
    assert!(!is_in_prompt(&mut store, &case.id));
}

#[test]
fn a_case_about_an_answer_that_may_repeat_something_private_is_left_out() {
    let (mut store, _dir) = new_store();
    let secret_id = record(&mut store, "I have debts at two banks.");
    ask(&mut store, "chat-1", "tile-1", &[&secret_id]);
    let first = approved_case(&mut store, "chat-1", "I never use it.");
    // This answer came from a prompt with the first case.
    ask(&mut store, "chat-2", "tile-1", &[&first.id]);
    let second = approved_case(&mut store, "chat-2", "It takes up the drive.");
    // No event says what this answer was made from.
    let unknown = approved_case(&mut store, "chat-3", "My brother wants it.");
    ask(&mut store, "chat-4", "tile-1", &[]);
    let clean = approved_case(&mut store, "chat-4", "The insurance went up.");
    assert_eq!(unknown.context_refs, None);

    let mut used = |state| {
        mark(&mut store, &secret_id, state);
        [&first, &second, &unknown, &clean].map(|case| is_in_prompt(&mut store, &case.id))
    };
    assert_eq!(used(PromotionState::Private), [false, false, false, true]);
    assert_eq!(used(PromotionState::Endorsed), [true; 4]);
}

#[test]
fn a_damaged_case_keeps_its_click_out_of_the_export() {
    let (mut store, _dir) = new_store();
    ask(&mut store, "chat-1", "tile-1", &[]);
    let case = case_with(&mut store, "chat-1", "I never use it.");
    assert!(exported(&mut store).contains(&case.event_id));
    std::fs::write(store.case_file_path(&case.id), "{").expect("file should be damaged");
    // The first read sets the file aside; the second finds only the copy.
    for _ in 0..2 {
        assert!(!exported(&mut store).contains(&case.event_id));
    }
}

#[test]
fn the_export_tells_cases_apart_and_leaves_out_the_click_of_a_rejected_one() {
    let (mut store, _dir) = new_store();
    ask(&mut store, "chat-1", "tile-1", &[]);
    let open = case_with(&mut store, "chat-1", "I never use it.");
    let rejected = case_with(&mut store, "chat-1", "It takes up the drive.");
    let mut private = case_with(&mut store, "chat-1", "I have debts at two banks.");
    // The others have the same question and answer, and would be hidden with it.
    private.situation.clear();
    private.picked.clear();
    store.write_case_file(&private).expect("case should save");
    for (case, state) in [
        (&rejected, PromotionState::Rejected),
        (&private, PromotionState::Private),
    ] {
        store.review_case(&case.id, state).expect("review");
    }
    let bundle = store
        .export_bundle(TwinExportRequest::default())
        .expect("export should succeed");
    let read = |path: &str| std::fs::read_to_string(path).expect("file should read");

    let lines = read(&bundle.learned_cases.path)
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("line should parse"))
        .collect::<Vec<_>>();
    assert_eq!(bundle.learned_cases.count, 2);
    let states = |id: &str| {
        lines
            .iter()
            .find(|line| line["id"] == id)
            .map(|line| line["state"].clone())
    };
    assert_eq!(states(&open.id), Some(json!("candidate")));
    assert_eq!(states(&rejected.id), Some(json!("rejected")));
    assert_eq!(states(&private.id), None);
    assert!(lines
        .iter()
        .all(|line| line["found_by"] == "recorded-choice-v1"));

    let events = read(&bundle.feedback_events.path);
    assert!(events.contains(&open.event_id));
    assert!(!events.contains(&rejected.event_id));
    assert!(!events.contains(&private.event_id));
    let manifest: serde_json::Value =
        serde_json::from_str(&read(&bundle.manifest_path)).expect("manifest should parse");
    assert_eq!(manifest["bundle_schema_version"], 8);
    assert_eq!(manifest["excluded_counts"]["learned_cases"], 1);
}

#[test]
fn deleting_a_chat_removes_its_unreviewed_cases_and_their_clicks_from_the_export() {
    let (mut store, _dir) = new_store();
    ask(&mut store, "chat-1", "tile-1", &[]);
    ask(&mut store, "chat-2", "tile-1", &[]);
    let open = case_with(&mut store, "chat-1", "I never use it.");
    let approved = approved_case(&mut store, "chat-1", "It takes up the drive.");
    let other_chat = case_with(&mut store, "chat-2", "The insurance went up.");
    assert!(exported(&mut store).contains(&open.event_id));

    store
        .drop_unreviewed_cases("chat-1")
        .expect("cases should go");
    let left = store.list_cases();
    let left = left.iter().map(|case| &case.id).collect::<HashSet<_>>();
    assert_eq!(left, HashSet::from([&approved.id, &other_chat.id]));
    // Nothing is left that the user could mark, so the reason must not leave the machine.
    let export = exported(&mut store);
    assert!(!export.contains(&open.event_id) && !export.contains("I never use it."));
    assert!(export.contains(&approved.event_id) && export.contains(&other_chat.event_id));
}

/// A record of a click or an insight, with what its event and its metadata hold.
fn record_with(store: &mut TwinStore, content: &str, saved: serde_json::Value) -> UserRecord {
    let event = store
        .append_trace_event("chat-9", TraceEventType::FeedbackRecorded, saved.clone())
        .expect("event should append");
    let evidence = json!({"trace_id": "chat-9", "event_id": event.id, "session_id": "chat-9"});
    let create = json!({
        "kind": "fact",
        "content": content,
        "origin": "user",
        "promotion_state": "endorsed",
        "evidence_refs": [evidence],
        "metadata": saved,
    });
    let create = serde_json::from_value(create).expect("record should parse");
    store.create_user_record(create).expect("record")
}

#[test]
fn notes_prompts_and_reasons_of_changes_count_as_words_too() {
    let (mut store, _dir) = new_store();
    ask(&mut store, "chat-1", "tile-1", &[]);
    let reason = "My knees hurt when I drive it.";
    let case = approved_case(&mut store, "chat-1", reason);
    let noted = record_with(&mut store, "The van is loud.", json!({"rationale": reason}));
    let ranking = json!({
        "feedback_type": "ranking",
        "ranked_responses": [{"prompt": "Do I repair or sell the van?"}],
    });
    let ranking = record_with(&mut store, "Preferred A over B", ranking);
    let old_id = record(&mut store, "The van suits me.");
    store
        .change_statement(
            &old_id,
            serde_json::from_value(json!({"kind": "no_longer_true", "why": reason})).unwrap(),
        )
        .expect("record should close");
    // Only the event of this one has the prompt.
    let insight = store
        .append_trace_event(
            "chat-9",
            TraceEventType::InsightCaptured,
            json!({"content": "Vans rust", "evidence": {"prompt": "Do I repair or sell the van?"}}),
        )
        .expect("event should append");
    let has_all = |store: &mut TwinStore, expected: bool| {
        let export = exported(store);
        for id in [&case.id, &noted.id, &ranking.id, &insight.id] {
            assert_eq!(export.contains(id.as_str()), expected, "{id}");
        }
        for text in [reason, "Do I repair or sell the van?"] {
            assert_eq!(export.contains(text), expected, "{text}");
        }
        let changes = store
            .select_twin_context("van", "van", PromptTarget::default(), 5)
            .expect("context should select")
            .5;
        assert_eq!(!changes.is_empty(), expected);
    };

    has_all(&mut store, true);
    store
        .review_case(&case.id, PromotionState::Private)
        .expect("case should be marked");
    has_all(&mut store, false);
    store
        .review_case(&case.id, PromotionState::Endorsed)
        .expect("the mark should lift");
    has_all(&mut store, true);

    // The other way round: the note of a private record, and why a private one ended.
    for id in [&noted.id, &old_id] {
        mark(&mut store, id, PromotionState::Private);
        assert!(!is_in_prompt(&mut store, &case.id), "{id}");
        mark(&mut store, id, PromotionState::Endorsed);
        assert!(is_in_prompt(&mut store, &case.id), "{id}");
    }
}

#[test]
fn a_review_that_cannot_be_saved_is_an_error_and_can_be_repeated() {
    let (mut store, dir) = new_store();
    let case = approved_case(&mut store, "chat-1", "My knees hurt when I drive it.");
    let path = dir.path().join("cases").join(format!("{}.json", case.id));
    // The name fits a file but not its temporary copy, so it can be read and not written.
    let id = "c".repeat(240);
    let long = path.with_file_name(format!("{id}.json"));
    let mut saved = serde_json::to_value(&case).unwrap();
    saved["id"] = json!(id);
    std::fs::write(&long, saved.to_string()).unwrap();
    std::fs::remove_file(&path).unwrap();
    for state in [
        PromotionState::Private,
        PromotionState::NoTrain,
        PromotionState::Rejected,
    ] {
        assert!(store.review_case(&id, state.clone()).is_err(), "{state:?}");
        let cases = store.list_cases();
        assert_eq!(cases.len(), 1);
        assert_eq!(cases[0].state, PromotionState::Endorsed, "{state:?}");
    }

    std::fs::remove_file(&long).unwrap();
    std::fs::write(&path, serde_json::to_string(&case).unwrap()).unwrap();
    let marked = store.review_case(&case.id, PromotionState::Private);
    assert_eq!(marked.unwrap().state, PromotionState::Private);
    assert!(!is_in_prompt(&mut store, &case.id));
}
