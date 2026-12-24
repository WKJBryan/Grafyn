use super::*;
use crate::models::twin::{
    ActionGapCreate, ConstitutionItemCreate, ConstitutionReviewRequest, DecisionEpisodeCreate,
    DecisionOutcomeUpdate, MemoryDigestAction, PrimitiveDecisionAssessment, PromptTarget,
    RecordOrigin, RecordedPick, TraceEventType, TwinExportRequest, UserRecord, UserRecordCreate,
    UserRecordKind,
};
use serde_json::{json, Value};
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
        ..Default::default()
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
                ..Default::default()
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
fn approved_cases_take_only_the_places_that_past_decisions_leave() {
    let (mut store, _dir) = new_store();
    store
        .record_decision_episode(DecisionEpisodeCreate {
            id: "bike".to_string(),
            session_id: "chat-0".to_string(),
            tile_id: "tile-0".to_string(),
            decision: "Sell the bike?".to_string(),
            options: Vec::new(),
            stakes: None,
            initial_leaning: None,
            review_date: None,
            primitive_assessment: PrimitiveDecisionAssessment::default(),
            context_version: None,
            repeat_of: None,
        })
        .expect("decision should save");
    let chosen = DecisionOutcomeUpdate {
        chosen_option: Some("No".to_string()),
        ..Default::default()
    };
    store
        .update_decision_outcome("bike", chosen)
        .expect("choice should save");
    ask(&mut store, "chat-1", "tile-1", &[]);
    for reason in ["One", "Two", "Three", "Four", "Five"] {
        let case = case_with(&mut store, "chat-1", reason);
        store
            .review_case(&case.id, PromotionState::Endorsed)
            .expect("review");
    }

    // Each case shares three words with the question, the decision only one.
    let ids = ids_in_prompt(&mut store, PromptTarget::default());
    assert_eq!(ids.len(), 5);
    assert_eq!(ids[0], "bike");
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
    // The others are about the same answer, and would be hidden with it.
    private.situation.clear();
    private.tile_ids = vec!["tile-2".to_string()];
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

/// An approved "Matches Me" on the answer of this tile, which says "Ask Peter."
fn case_on(store: &mut TwinStore, tile_id: &str, question: &str, reason: &str) -> LearnedCase {
    let answer = json!({"tile_id": tile_id, "response_content": "Ask Peter."});
    let event = store
        .append_trace_event(
            "chat-1",
            TraceEventType::FeedbackRecorded,
            json!({"feedback_type": "accept", "response": answer, "rationale": reason}),
        )
        .expect("event should append");
    let case = store
        .record_choice(RecordedChoice {
            pick: RecordedPick::MatchesMe,
            situation: vec![mine(question)],
            options: Vec::new(),
            picked: vec![CaseQuote {
                text: "Ask Peter.".to_string(),
                speaker: Some("Model A".to_string()),
                ..Default::default()
            }],
            reason: reason.to_string(),
            session_id: "chat-1".to_string(),
            tile_ids: vec![tile_id.to_string()],
            event,
            local_only: false,
        })
        .expect("case should save");
    store
        .review_case(&case.id, PromotionState::Endorsed)
        .expect("case should be approved")
}

#[test]
fn what_follows_a_private_choice_is_hidden_with_it() {
    let prompt = |tile_id: &str, tile: Option<&str>, debate: Option<&str>| {
        let payload = json!({
            "tile_id": tile_id,
            "parent_tile_id": tile,
            "parent_debate_id": debate,
            "action_gap_ids": [],
        });
        (TraceEventType::PromptSubmitted, payload)
    };
    for has_reason in [true, false] {
        let (mut store, _dir) = new_store();
        for (event_type, payload) in [
            prompt("tile-1", None, None),
            prompt("tile-2", Some("tile-1"), None),
            (
                TraceEventType::DebateStarted,
                json!({"debate_id": "debate-1", "source_tile_ids": ["tile-2"]}),
            ),
            prompt("tile-3", None, Some("debate-1")),
            prompt("tile-4", None, None),
        ] {
            store
                .append_trace_event("chat-1", event_type, payload)
                .expect("event should append");
        }
        // A click without a reason is a record.
        let first = if has_reason {
            case_on(&mut store, "tile-1", "Do I sell the van?", "It was a gift.").id
        } else {
            let saved = json!({"feedback_type": "accept"});
            let mut click = record_with(&mut store, "Accepted an answer", saved);
            click.evidence_refs[0].tile_id = Some("tile-1".to_string());
            let id = click.id.clone();
            store.save_record(click).expect("record should save");
            id
        };
        let later = case_on(
            &mut store,
            "tile-2",
            "Who would buy the van?",
            "He asked me.",
        );
        let reply = case_on(
            &mut store,
            "tile-3",
            "What does the van cost?",
            "I saw the adverts.",
        );
        let other = case_on(&mut store, "tile-4", "Is the van too old?", "It has rust.");
        let mark_first = |store: &mut TwinStore, state| {
            if has_reason {
                store.review_case(&first, state).expect("review");
            } else {
                mark(store, &first, state);
            }
        };
        let visible = |store: &mut TwinStore| {
            let ids = ids_in_prompt(store, PromptTarget::default());
            let bundle = store
                .export_bundle(TwinExportRequest::default())
                .expect("export should succeed");
            let read = |path: &str| std::fs::read_to_string(path).expect("file should read");
            let cases = read(&bundle.learned_cases.path);
            let answers = read(&bundle.feedback_events.path);
            let answers = answers.matches("Ask Peter.").count();
            let in_both = [&later, &reply, &other].map(|case| {
                let is_in = ids.contains(&case.id);
                assert_eq!(cases.contains(&case.id), is_in, "{:?}", case.situation);
                is_in
            });
            (in_both, answers)
        };

        let all = 3 + usize::from(has_reason);
        assert_eq!(visible(&mut store), ([true, true, true], all));
        mark_first(&mut store, PromotionState::Private);
        assert_eq!(visible(&mut store), ([false, false, true], 1));
        mark_first(&mut store, PromotionState::Endorsed);
        assert_eq!(visible(&mut store), ([true, true, true], all));
    }
}

#[test]
fn new_answers_on_a_tile_bring_their_own_sources() {
    for event_type in [
        TraceEventType::ModelsAdded,
        TraceEventType::ResponseRegenerated,
    ] {
        // In an older event the sources are missing: outside Twin mode there were none.
        for (mode, names_sources, with_unrelated, with_source) in [
            ("twin", true, true, false),
            ("twin", false, false, false),
            ("knowledge_search", false, true, true),
        ] {
            let (mut store, _dir) = new_store();
            let source = record(&mut store, "My knees hurt.");
            let unrelated = record(&mut store, "I am afraid of dogs.");
            let mut payload = json!({"tile_id": "tile-1", "context_mode": mode});
            payload["action_gap_ids"] = json!([]);
            store
                .append_trace_event("chat-1", TraceEventType::PromptSubmitted, payload)
                .expect("prompt should append");
            let mut payload = json!({"tile_id": "tile-1"});
            if names_sources {
                payload["action_gap_ids"] = json!([]);
                payload["approved_twin_record_ids"] = json!([source]);
            }
            store
                .append_trace_event("chat-1", event_type.clone(), payload)
                .expect("event should append");
            let case = case_on(&mut store, "tile-1", "Do I sell the van?", "It was a gift.");
            for (id, expected) in [(&unrelated, with_unrelated), (&source, with_source)] {
                mark(&mut store, id, PromotionState::Private);
                let is_in = is_in_prompt(&mut store, &case.id);
                assert_eq!(is_in, expected, "{mode}, {event_type:?}");
                mark(&mut store, id, PromotionState::Endorsed);
            }
        }
    }
}

#[test]
fn a_private_choice_hides_nothing_that_only_shares_the_apps_or_a_models_words() {
    let (mut store, _dir) = new_store();
    let answer = "It depends on what you value.";
    let accepted = json!({
        "feedback_type": "accept",
        "model_name": "Claude 3.5 Haiku",
        "status": "completed",
        "response_excerpt": answer,
    });
    let click = record_with(&mut store, "The van is loud.", accepted);
    let mut private = Vec::new();
    for reason in ["Claude 3.5 Haiku understood my divorce best.", "Completed"] {
        let mut case = case_with(&mut store, "chat-1", reason);
        case.picked[0].text = answer.to_string();
        case.options = case.picked.clone();
        store.write_case_file(&case).expect("case should save");
        store
            .review_case(&case.id, PromotionState::Private)
            .expect("case should be marked");
        private.push(case);
    }
    assert!(is_in_prompt(&mut store, &click.id));
    let export = exported(&mut store);
    assert!(export.contains(&click.id));
    assert!(export.contains(&click.evidence_refs[0].event_id));
    for case in private {
        assert!(!export.contains(&case.event_id));
    }

    // Without a reason, only the app's sentence about the click quotes the question.
    let question = "I am moving. Do I sell the van before that?";
    let text = format!("Accepted response from A for prompt: {question}");
    let silent = record_with(&mut store, &text, json!({"feedback_type": "accept"}));
    let asked = json!({"feedback_type": "accept", "prompt": question});
    let asked = record_with(&mut store, "The van is red.", asked);
    mark(&mut store, &silent.id, PromotionState::Private);
    let export = exported(&mut store);
    assert!(!export.contains(&silent.id));
    assert!(export.contains(&asked.id) && export.contains(question));
}

#[test]
fn the_export_has_no_private_sentence_that_was_said_again() {
    let (mut store, _dir) = new_store();
    ask(&mut store, "chat-1", "tile-1", &[]);
    let secret = "I left because of my boss.";
    let id = record(&mut store, secret);
    // Late in an answer, where the record's excerpt does not reach.
    let answer = format!("{} {secret} So it was.", "Many words. ".repeat(40));
    let long_answer = json!({
        "feedback_type": "accept",
        "response": {"tile_id": "tile-1", "response_content": answer},
    });
    let answered = record_with(&mut store, "Accepted a long answer", long_answer);
    let noted = json!({"feedback_type": "correction", "rationale": secret});
    let noted = record_with(&mut store, "The van is loud.", noted);
    let side = format!("In a debate, was convinced by the side: \"{secret} I regret it.\"");
    let verdict = record_with(&mut store, &side, json!({"debate_id": "debate-1"}));
    let question = format!("Accepted response from A for prompt: What now? {secret}");
    let question = record_with(&mut store, &question, json!({"feedback_type": "accept"}));
    let mut item = store
        .create_constitution_item(ConstitutionItemCreate {
            claim: "I like quiet mornings.".to_string(),
            dimension: "values".to_string(),
            scope: Vec::new(),
            priority: 0.9,
            confidence: 0.9,
            status: crate::models::twin::ConstitutionStatus::Active,
            evidence_refs: noted.evidence_refs.clone(),
            tensions: Vec::new(),
            linked_record_ids: Vec::new(),
            source: None,
        })
        .expect("item should save");
    // An interview note has no event.
    item.evidence_refs[0].event_id = "note-1".to_string();
    item.evidence_refs[0].excerpt = Some(format!("Interviewer: {secret} Why do you like it?"));
    store
        .write_constitution_file(&item)
        .expect("item should save");

    assert!(exported(&mut store).contains("because of my boss"));
    mark(&mut store, &id, PromotionState::Private);
    let export = exported(&mut store);
    let leaks = export
        .lines()
        .filter(|line| line.contains("because of my boss"));
    assert_eq!(leaks.collect::<Vec<_>>(), Vec::<&str>::new());
    for id in [&answered.id, &noted.id, &verdict.id, &question.id, &item.id] {
        assert!(export.contains(id.as_str()), "the rest stays");
    }
}

fn log(store: &mut TwinStore, session_id: &str, event_type: TraceEventType, payload: Value) {
    store
        .append_trace_event(session_id, event_type, payload)
        .expect("event should append");
}

/// Logs a prompt that follows this tile or debate.
fn follow(store: &mut TwinStore, tile_id: &str, parent: Value, prompt: &str) {
    let mut payload = json!({"tile_id": tile_id, "prompt": prompt, "action_gap_ids": []});
    payload["parent_tile_id"] = parent["tile"].clone();
    payload["parent_debate_id"] = parent["debate"].clone();
    log(store, "chat-1", TraceEventType::PromptSubmitted, payload);
}

fn start_debate(store: &mut TwinStore, debate_id: &str, tile_ids: &[&str]) {
    let payload = json!({"debate_id": debate_id, "source_tile_ids": tile_ids});
    log(store, "chat-1", TraceEventType::DebateStarted, payload);
}

/// A pick without a reason, as `save_verdict` saves it.
fn verdict_record(store: &mut TwinStore, debate_id: &str, side: &str) -> UserRecord {
    let payload = json!({"debate_id": debate_id, "winner_stance": side});
    let mut record = record_with(store, side, payload.clone());
    let event = store
        .append_trace_event("chat-1", TraceEventType::DebateVerdictRecorded, payload)
        .expect("event should append");
    record.kind = UserRecordKind::ReasoningPattern;
    record.evidence_refs[0].event_id = event.id;
    record.evidence_refs[0].session_id = "chat-1".to_string();
    record.evidence_refs[0].tile_id = Some("tile-1".to_string());
    store.save_record(record.clone()).expect("record");
    record
}

fn is_exported(store: &mut TwinStore, id: &str) -> bool {
    exported(store).contains(id)
}

#[test]
fn a_private_pick_without_a_reason_hides_what_follows_each_of_its_answers() {
    for is_ranking in [true, false] {
        let (mut store, _dir) = new_store();
        for tile_id in ["tile-1", "tile-2", "tile-3"] {
            follow(&mut store, tile_id, json!({}), "Do I sell the van?");
        }
        start_debate(&mut store, "debate-1", &["tile-1", "tile-2"]);
        follow(&mut store, "tile-4", json!({"tile": "tile-2"}), "And then?");
        follow(&mut store, "tile-5", json!({"tile": "tile-3"}), "And then?");
        let pick = if is_ranking {
            let ranked = json!([{"tile_id": "tile-1"}, {"tile_id": "tile-2"}]);
            let saved = json!({"feedback_type": "ranking", "ranked_responses": ranked});
            record_with(&mut store, "Ranked A over B", saved)
        } else {
            verdict_record(&mut store, "debate-1", "Sell it.")
        };
        let after = case_on(&mut store, "tile-4", "Who buys the van?", "He asked me.");
        let other = case_on(&mut store, "tile-5", "What does the van cost?", "I looked.");
        mark(&mut store, &pick.id, PromotionState::Private);
        assert!(!is_in_prompt(&mut store, &after.id));
        assert!(!is_exported(&mut store, &after.id));
        assert!(is_in_prompt(&mut store, &other.id));
        mark(&mut store, &pick.id, PromotionState::Endorsed);
        assert!(is_in_prompt(&mut store, &after.id));
    }
}

#[test]
fn a_continued_debate_repeats_the_answers_of_that_moment() {
    for is_continued in [false, true] {
        let (mut store, _dir) = new_store();
        let source = record(&mut store, "My knees hurt.");
        follow(&mut store, "tile-1", json!({}), "Do I sell the van?");
        start_debate(&mut store, "debate-1", &["tile-1"]);
        let new_answer = json!({
            "tile_id": "tile-1",
            "action_gap_ids": [],
            "approved_twin_record_ids": [source],
        });
        log(
            &mut store,
            "chat-1",
            TraceEventType::ResponseRegenerated,
            new_answer,
        );
        if is_continued {
            let payload = json!({"debate_id": "debate-1", "prompt": "Go on."});
            log(
                &mut store,
                "chat-1",
                TraceEventType::DebateContinued,
                payload,
            );
        }
        follow(
            &mut store,
            "tile-2",
            json!({"debate": "debate-1"}),
            "And then?",
        );
        let reply = case_on(&mut store, "tile-2", "Who buys the van?", "He asked me.");
        mark(&mut store, &source, PromotionState::Private);
        assert_eq!(is_in_prompt(&mut store, &reply.id), !is_continued);
        assert_eq!(is_exported(&mut store, &reply.id), !is_continued);
    }
}

#[test]
fn what_follows_a_private_question_asked_again_is_hidden() {
    let question = "Do I leave Peter and sell the van?";
    for is_case in [true, false] {
        let (mut store, _dir) = new_store();
        follow(&mut store, "tile-1", json!({}), question);
        follow(&mut store, "tile-2", json!({}), question);
        follow(&mut store, "tile-3", json!({"tile": "tile-2"}), "And then?");
        follow(&mut store, "tile-4", json!({}), "Is the van too old?");
        start_debate(&mut store, "debate-1", &["tile-4"]);
        let payload = json!({"debate_id": "debate-1", "prompt": question});
        log(
            &mut store,
            "chat-1",
            TraceEventType::DebateContinued,
            payload,
        );
        follow(
            &mut store,
            "tile-5",
            json!({"debate": "debate-1"}),
            "And then?",
        );
        let private = if is_case {
            case_on(&mut store, "tile-1", question, "It was a gift.").id
        } else {
            record(&mut store, question)
        };
        let after = case_on(&mut store, "tile-3", "Who buys the van?", "He asked me.");
        let reply = case_on(&mut store, "tile-5", "What does the van cost?", "I looked.");
        let other = case_on(&mut store, "tile-4", "Is the van too old?", "It has rust.");
        let mark_it = |store: &mut TwinStore, state| {
            if is_case {
                store.review_case(&private, state).expect("review");
            } else {
                mark(store, &private, state);
            }
        };
        mark_it(&mut store, PromotionState::Private);
        for case in [&after, &reply] {
            assert!(!is_in_prompt(&mut store, &case.id), "{:?}", case.situation);
            assert!(!is_exported(&mut store, &case.id), "{:?}", case.situation);
        }
        assert!(is_in_prompt(&mut store, &other.id));
        mark_it(&mut store, PromotionState::Endorsed);
        for case in [&after, &reply, &other] {
            assert!(is_in_prompt(&mut store, &case.id), "{:?}", case.situation);
        }
    }
}

#[test]
fn a_short_private_text_hides_nothing_unrelated() {
    for (question, reason, prompt) in [
        ("What do you think?", "It was a gift.", "What do you think?"),
        (
            "Do I quit? What do you think?",
            "Yes.",
            "What do you think?",
        ),
        ("Do I quit?", "No.", "No. Tell me about winter tyres."),
    ] {
        let (mut store, _dir) = new_store();
        follow(&mut store, "tile-1", json!({}), question);
        follow(&mut store, "tile-2", json!({}), prompt);
        follow(&mut store, "tile-3", json!({"tile": "tile-2"}), "And then?");
        start_debate(&mut store, "debate-1", &["tile-3"]);
        let verdict = verdict_record(&mut store, "debate-1", "The van is worth it.");
        let case = case_on(&mut store, "tile-3", "Who buys the van?", "He asked me.");
        decide(&mut store, "bike", "Yes", "Sell the bike?", "Money");
        let money = record(&mut store, "Money");
        let private = case_on(&mut store, "tile-1", question, reason);
        store
            .review_case(&private.id, PromotionState::Private)
            .expect("case should be marked");
        mark(&mut store, &money, PromotionState::NoTrain);
        for id in [&verdict.id, &case.id, "bike"] {
            assert!(is_in_prompt(&mut store, id), "{prompt}: {id}");
        }
        assert!(is_exported(&mut store, "bike"));
        // Short, but the user's own sentence.
        decide(&mut store, "car", "Yes", "Sell the car?", "I was fired.");
        assert!(is_in_prompt(&mut store, "car"));
        let fired = record(&mut store, "I was fired.");
        mark(&mut store, &fired, PromotionState::Private);
        assert!(!is_in_prompt(&mut store, "car"));
    }
}

#[test]
fn a_common_reason_of_a_private_change_hides_no_other_change() {
    let (mut store, _dir) = new_store();
    let [ann, van, job] = ["I trust Ann.", "The van suits me.", "I work at the bank."]
        .map(|text| record(&mut store, text));
    let why = "I changed my mind.";
    for (id, why) in [(&ann, why), (&van, why), (&job, "I quit.")] {
        let change = json!({"kind": "no_longer_true", "why": why});
        let change = serde_json::from_value(change).expect("change should parse");
        store
            .change_statement(id, change)
            .expect("record should close");
    }
    let quit = record(&mut store, "I quit.");
    let mut changes = |marked: &[&String]| {
        for id in marked {
            mark(&mut store, id, PromotionState::Private);
        }
        let context = store.select_twin_context("van", "van", PromptTarget::default(), 5);
        let changes = context.expect("context should select").5;
        changes.into_iter().map(|c| c.old_id).collect::<Vec<_>>()
    };
    assert!(changes(&[&ann]).contains(&van));
    assert!(!changes(&[&quit]).contains(&job));
}

/// A decision with the options "No" and this one.
fn decide(store: &mut TwinStore, id: &str, option: &str, decision: &str, reason: &str) {
    store
        .record_decision_episode(DecisionEpisodeCreate {
            id: id.to_string(),
            session_id: "chat-0".to_string(),
            tile_id: format!("tile-{id}"),
            decision: decision.to_string(),
            options: vec![option.to_string(), "No".to_string()],
            stakes: None,
            initial_leaning: Some(option.to_string()),
            review_date: None,
            primitive_assessment: PrimitiveDecisionAssessment::default(),
            context_version: None,
            repeat_of: None,
        })
        .expect("decision should save");
    let chosen = DecisionOutcomeUpdate {
        chosen_option: Some("No".to_string()),
        choice_reason: Some(reason.to_string()),
        ..Default::default()
    };
    store
        .update_decision_outcome(id, chosen)
        .expect("choice should save");
}

#[test]
fn a_private_case_hides_a_decision_with_its_question_or_reason() {
    let (mut store, _dir) = new_store();
    let question = "Do I repair or sell the van?";
    ask(&mut store, "chat-1", "tile-1", &[]);
    let long = case_with(&mut store, "chat-1", "I owe my brother money.");
    decide(&mut store, "question", "Yes", question, "It is old.");
    let reason = "I owe my brother money.";
    decide(&mut store, "reason", "Yes", "Sell the bike?", reason);
    decide(&mut store, "option", reason, "Sell the car?", "It rains.");
    // Many decisions have the option "No".
    let mut short = case_with(&mut store, "chat-1", "No.");
    short.situation = vec![mine("Quit?")];
    store.write_case_file(&short).expect("case should save");
    decide(&mut store, "other", "Yes", "Repair the bike?", "It is red.");
    let visible = |store: &mut TwinStore| {
        let ids = ids_in_prompt(store, PromptTarget::default());
        let export = exported(store);
        ["question", "reason", "option", "other"].map(|id| {
            let is_in = ids.contains(&id.to_string());
            assert_eq!(export.contains(&format!("\"id\":\"{id}\"")), is_in, "{id}");
            is_in
        })
    };
    assert_eq!(visible(&mut store), [true; 4]);
    for case in [&long, &short] {
        store
            .review_case(&case.id, PromotionState::Private)
            .expect("case should be marked");
    }
    assert_eq!(visible(&mut store), [false, false, false, true]);
    store
        .review_case(&long.id, PromotionState::Candidate)
        .expect("the mark should lift");
    assert_eq!(visible(&mut store), [true; 4]);
}

#[test]
fn a_verdict_without_a_reason_is_hidden_when_its_debate_follows_something_private() {
    // The "but" makes it a gap too.
    let side = "Sell the van because Peter wants it but ask him first.";
    for has_sources in [true, false] {
        let (mut store, _dir) = new_store();
        follow(&mut store, "tile-1", json!({}), "Do I sell the van?");
        follow(&mut store, "tile-2", json!({"tile": "tile-1"}), "And then?");
        let tile_id = if has_sources { "tile-2" } else { "tile-lost" };
        start_debate(&mut store, "debate-1", &[tile_id]);
        let verdict = verdict_record(&mut store, "debate-1", side);
        store.run_constitution_inference().expect("inference");
        let case = case_on(&mut store, "tile-1", "Do I sell the van?", "It was a gift.");
        let items = |store: &TwinStore| {
            let mut items = store.list_constitution_items().expect("items");
            items.retain(|item| item.claim == side);
            items.into_iter().map(|item| item.id).collect::<Vec<_>>()
        };
        let made = items(&store);
        assert_eq!(made.len(), 1);
        // Each card of a decision has the text of what it cites.
        decide(&mut store, "bike", "Yes", "Sell the bike?", "It is old.");
        for cited in ["cited_user_record_ids", "cited_constitution_item_ids"] {
            let mut card = json!({"decision_episode_id": "bike", "session_id": "chat-0"});
            card["tile_id"] = json!("tile-bike");
            card["model_id"] = json!("model/a");
            card["content"] = json!("Keep it.");
            card[cited] = if cited.contains("item") {
                json!(made)
            } else {
                json!([verdict.id])
            };
            let card = serde_json::from_value(card).unwrap();
            store.record_reflection_card(card).expect("card");
        }
        for (state, is_private) in [
            (PromotionState::Private, true),
            (PromotionState::Endorsed, false),
        ] {
            store.review_case(&case.id, state).expect("review");
            store.run_constitution_inference().expect("inference");
            assert_eq!(items(&store), made, "nothing is made twice");
            let ids = ids_in_prompt(&mut store, PromptTarget::default());
            for id in [&verdict.id, &made[0]] {
                // Unknown sources only take the text out of the files.
                assert_eq!(ids.contains(id), !(is_private && has_sources));
            }
            assert_eq!(is_exported(&mut store, "because Peter wants"), !is_private);
        }
        // An ended one is in the changes too.
        store
            .change_statement(
                &verdict.id,
                serde_json::from_value(json!({"kind": "no_longer_true", "why": "It is sold."}))
                    .unwrap(),
            )
            .expect("record should close");
        assert!(is_exported(&mut store, "because Peter wants"));
        store
            .review_case(&case.id, PromotionState::Private)
            .expect("review");
        assert!(!is_exported(&mut store, "because Peter wants"));
    }
}

#[test]
fn a_verdict_in_an_older_chat_is_hidden_when_its_own_answers_are_private() {
    let (mut store, _dir) = new_store();
    // Older events do not name the sources of their prompt.
    for tile_id in ["tile-1", "tile-2"] {
        let payload = json!({"tile_id": tile_id, "prompt": "Do I sell the van?"});
        log(
            &mut store,
            "chat-1",
            TraceEventType::PromptSubmitted,
            payload,
        );
    }
    start_debate(&mut store, "debate-1", &["tile-1"]);
    start_debate(&mut store, "debate-2", &["tile-2"]);
    let own = verdict_record(&mut store, "debate-1", "Sell it.");
    let other = verdict_record(&mut store, "debate-2", "Keep it.");
    let saved = json!({"feedback_type": "accept"});
    let mut click = record_with(&mut store, "Accepted response from A", saved);
    click.evidence_refs[0].tile_id = Some("tile-1".to_string());
    store.save_record(click.clone()).expect("record");
    mark(&mut store, &click.id, PromotionState::Private);
    assert!(!is_in_prompt(&mut store, &own.id));
    assert!(is_in_prompt(&mut store, &other.id));
}

#[test]
fn the_export_leaves_out_statements_and_reasons_with_a_private_sentence() {
    let (mut store, _dir) = new_store();
    let secret = "I left because of my boss.";
    let id = record(&mut store, secret);
    let longer = record(&mut store, &format!("{secret} I took the remote job."));
    let ended = record(&mut store, "I like offices.");
    let change = json!({"kind": "no_longer_true", "why": format!("{secret} It hurt.")});
    store
        .change_statement(&ended, serde_json::from_value(change).unwrap())
        .expect("record should close");
    decide(
        &mut store,
        "job",
        "Yes",
        &format!("{secret} Do I sell the van?"),
        "It is.",
    );
    let mut titled = record_with(&mut store, "I like trains.", json!({}));
    titled.evidence_refs[0].event_id = "note-1".to_string();
    titled.evidence_refs[0].note = Some(secret.to_string());
    store.save_record(titled.clone()).expect("record");
    assert!(is_exported(&mut store, "because of my boss"));

    mark(&mut store, &id, PromotionState::Private);
    let export = exported(&mut store);
    assert!(!export.contains("because of my boss"));
    assert!(!export.contains(&longer));
    assert!(export.contains(&ended) && export.contains(&titled.id));
    // In prompts, only an equal text is a copy of a private record.
    assert!(is_in_prompt(&mut store, &longer));
    assert!(is_in_prompt(&mut store, "job"));
}

#[test]
fn a_private_click_hides_no_other_click_that_shares_only_the_apps_words() {
    // A button of the Decision Mirror sends its own reason.
    let app_reason = "Decision Mirror reflection marked useful";
    let buttons = include_str!("../../../../../src/components/canvas/CanvasContainer.vue");
    assert!(buttons.contains(app_reason));
    // The app wrote the prompt of "Think harder" too.
    let question = "Think harder and improve your previous answer.";
    let text = format!("Accepted response from A for prompt: {question}");
    for private_item in [false, true] {
        let (mut store, _dir) = new_store();
        follow(&mut store, "tile-1", json!({}), question);
        follow(&mut store, "tile-2", json!({"tile": "tile-1"}), "And then?");
        follow(&mut store, "tile-3", json!({}), question);
        follow(&mut store, "tile-4", json!({"tile": "tile-3"}), "And then?");
        let saved = json!({"feedback_type": "accept", "rationale": app_reason});
        let mut click = record_with(&mut store, &text, saved.clone());
        click.kind = UserRecordKind::ReasoningPattern;
        click.evidence_refs[0].tile_id = Some("tile-1".to_string());
        store.save_record(click.clone()).expect("record");
        let mut asked = saved;
        asked["response"] = json!({"tile_id": "tile-4", "response_content": "Ask Mary."});
        record_with(&mut store, "The van is red.", asked);
        let own = case_on(&mut store, "tile-2", "Who buys the van?", "He asked me.");
        store.run_constitution_inference().expect("inference");
        if private_item {
            let items = store.list_constitution_items().expect("items");
            let item = items.iter().find(|item| item.claim == text);
            let request = ConstitutionReviewRequest {
                action: MemoryDigestAction::Private,
                rationale: None,
            };
            store
                .review_constitution_item(&item.expect("item").id, request)
                .expect("item should be marked");
        } else {
            mark(&mut store, &click.id, PromotionState::Private);
        }
        let export = exported(&mut store);
        assert!(!export.contains(&click.id));
        assert!(export.contains("Ask Mary.") && export.contains(app_reason));
        // What follows the private click itself is hidden either way.
        assert!(!is_in_prompt(&mut store, &own.id));
    }
}

fn gap_ids(store: &TwinStore) -> Vec<String> {
    let gaps = store.list_action_gaps().expect("gaps").into_iter();
    gaps.map(|gap| gap.id).collect()
}

#[test]
fn a_hidden_decision_takes_its_gap_with_it() {
    let secret = "Peter lent me the money for the van.";
    for by_case in [true, false] {
        let (mut store, _dir) = new_store();
        follow(&mut store, "tile-1", json!({}), "Who buys the van?");
        // Only a case hides a longer text in prompts too.
        let reason = if by_case { " It is old." } else { "" };
        let reason = format!("{secret}{reason}");
        decide(&mut store, "van", "Sell the van", "And now?", &reason);
        decide(
            &mut store,
            "bike",
            "Sell the bike",
            "Sell it?",
            "It is red.",
        );
        store.run_constitution_inference().expect("inference");
        let made = gap_ids(&store);
        assert_eq!(made.len(), 2);
        if by_case {
            // The hidden gap stands for this one too, and comes back with the mark.
            decide(
                &mut store,
                "car",
                "Sell the van",
                "And the car?",
                "It is red.",
            );
        }
        let case = by_case.then(|| case_on(&mut store, "tile-1", "Who buys the van?", secret));
        let id = (!by_case).then(|| record(&mut store, secret));
        for state in [PromotionState::Private, PromotionState::Endorsed] {
            let is_private = state == PromotionState::Private;
            match (&case, &id) {
                (Some(case), _) => drop(store.review_case(&case.id, state).expect("review")),
                (_, id) => mark(&mut store, id.as_ref().unwrap(), state),
            }
            store.run_constitution_inference().expect("inference");
            assert_eq!(gap_ids(&store), made, "nothing is made twice");
            let gaps = store.list_action_gaps().expect("gaps");
            for gap in &gaps {
                let is_shown = !(is_private && gap.stated_value.contains("van"));
                assert_eq!(is_in_prompt(&mut store, &gap.id), is_shown, "{by_case}");
                assert_eq!(is_exported(&mut store, &gap.id), is_shown, "{by_case}");
            }
            assert_eq!(is_in_prompt(&mut store, "van"), !is_private);
        }
    }
}

#[test]
fn the_export_leaves_out_what_was_made_from_a_longer_statement() {
    let (mut store, _dir) = new_store();
    let secret = "I trust my boss Peter with my van.";
    let id = record(&mut store, secret);
    let longer = record(
        &mut store,
        "I trust my boss Peter with my van but I keep a log.",
    );
    let mut saved = store.get_user_record(&longer).expect("record");
    saved.kind = UserRecordKind::Preference;
    store.save_record(saved).expect("record");
    let item = json!({"claim": format!("{secret} Mostly."), "dimension": "values"});
    let item = serde_json::from_value(item).expect("item should parse");
    store.create_constitution_item(item).expect("item");
    let text = format!("Accepted response from A for prompt: {secret} Is he right?");
    let mut click = record_with(&mut store, &text, json!({"feedback_type": "accept"}));
    click.kind = UserRecordKind::ReasoningPattern;
    store.save_record(click.clone()).expect("record");
    store.run_constitution_inference().expect("inference");
    assert_eq!(gap_ids(&store).len(), 1);
    mark(&mut store, &id, PromotionState::Private);
    let export = exported(&mut store);
    assert!(!export.contains("trust my boss Peter"));
    // A click stays with other words, and so does its event.
    assert!(export.contains(&click.id));
    let events = export.lines().filter(|line| line.contains("text_withheld"));
    assert!(events
        .into_iter()
        .any(|line| line.contains(&click.evidence_refs[0].event_id)));
    mark(&mut store, &id, PromotionState::Endorsed);
    let made = gap_ids(&store);
    assert!(is_exported(&mut store, &made[0]));
}

#[test]
fn a_reply_repeats_every_answer_above_it_as_it_is_then() {
    let (mut store, _dir) = new_store();
    let source = record(&mut store, "My knees hurt.");
    follow(&mut store, "tile-1", json!({}), "Do I sell the van?");
    start_debate(&mut store, "debate-1", &["tile-1"]);
    follow(&mut store, "tile-2", json!({"tile": "tile-1"}), "And then?");
    follow(
        &mut store,
        "tile-3",
        json!({"debate": "debate-1"}),
        "And then?",
    );
    follow(
        &mut store,
        "tile-old",
        json!({"tile": "tile-2"}),
        "Who buys it?",
    );
    let answer = json!({"tile_id": "tile-1", "action_gap_ids": [],
        "approved_twin_record_ids": [source]});
    log(
        &mut store,
        "chat-1",
        TraceEventType::ResponseRegenerated,
        answer,
    );
    follow(
        &mut store,
        "tile-4",
        json!({"tile": "tile-2"}),
        "Who buys it?",
    );
    follow(
        &mut store,
        "tile-recap",
        json!({"tile": "tile-3"}),
        "Who buys it?",
    );
    let go_on = json!({"debate_id": "debate-1"});
    log(&mut store, "chat-1", TraceEventType::DebateContinued, go_on);
    follow(
        &mut store,
        "tile-5",
        json!({"tile": "tile-3"}),
        "Who buys it?",
    );
    let cases = ["tile-old", "tile-recap", "tile-4", "tile-5"]
        .map(|tile_id| case_on(&mut store, tile_id, "Who buys the van?", tile_id).id);
    for (state, shown) in [
        (PromotionState::Private, [true, true, false, false]),
        (PromotionState::Endorsed, [true; 4]),
    ] {
        mark(&mut store, &source, state);
        assert_eq!(
            cases.each_ref().map(|id| is_in_prompt(&mut store, id)),
            shown
        );
        assert_eq!(
            cases.each_ref().map(|id| is_exported(&mut store, id)),
            shown
        );
    }
}

#[test]
fn an_answer_with_private_words_from_a_note_is_left_out_of_the_export() {
    let (mut store, _dir) = new_store();
    let secret = "I left because of my boss.";
    let id = record(&mut store, secret);
    follow(&mut store, "tile-bike", json!({}), "Sell the bike?");
    let decision = json!({"id": "bike", "session_id": "chat-0", "tile_id": "tile-bike",
        "decision": "Sell the bike?", "options": ["Yes", "No"]});
    let decision = serde_json::from_value(decision).expect("decision should parse");
    store.record_decision_episode(decision).expect("decision");
    for content in [&format!("Your note says: {secret}"), "Keep the bike."] {
        let card = json!({"decision_episode_id": "bike", "session_id": "chat-0",
            "tile_id": "tile-bike", "model_id": "model/a", "cited_note_ids": ["note-1"],
            "content": content});
        let card = serde_json::from_value(card).expect("card should parse");
        store.record_reflection_card(card).expect("card");
    }
    let raw = json!({"predicted_option": "Yes", "option_index": 1, "rationale": secret});
    let options = ["Yes".to_string(), "No".to_string()];
    let draft = crate::services::twin::parse_twin_prediction(&raw.to_string(), &options);
    let sources = ["note-1".to_string()];
    store
        .attach_prediction(
            "bike", None, draft, "model/a", "v1", None, None, None, &sources,
        )
        .expect("prediction");
    let chosen = serde_json::from_value(json!({"chosen_option": "No"})).expect("choice");
    store
        .update_decision_outcome("bike", chosen)
        .expect("choice");
    mark(&mut store, &id, PromotionState::Private);
    let export = exported(&mut store);
    assert!(!export.contains("because of my boss"));
    assert!(export.contains("Keep the bike.") && export.contains("\"predicted_option\":\"Yes\""));
}

#[test]
fn what_follows_a_private_question_is_withheld_in_a_chat_without_cases() {
    let (mut store, _dir) = new_store();
    let secret = "I left because of my boss.";
    let id = record(&mut store, secret);
    follow(
        &mut store,
        "tile-1",
        json!({}),
        &format!("{secret} What now?"),
    );
    follow(&mut store, "tile-2", json!({"tile": "tile-1"}), "And then?");
    let answer = json!({"tile_id": "tile-2", "response_content": "Ask Mary."});
    let click = json!({"feedback_type": "accept", "response": answer});
    record_with(&mut store, "The van is red.", click);
    assert!(is_exported(&mut store, "Ask Mary."));
    mark(&mut store, &id, PromotionState::Private);
    assert!(!is_exported(&mut store, "Ask Mary."));
}

#[test]
fn a_verdict_that_only_a_private_case_hides_gets_no_second_record() {
    let (mut store, _dir) = new_store();
    let side = "Sell the van because Peter wants it.";
    follow(&mut store, "tile-1", json!({}), "Do I sell the van?");
    start_debate(&mut store, "debate-1", &["tile-1"]);
    let verdict = verdict_record(&mut store, "debate-1", side);
    let old = record(&mut store, "I keep it.");
    let case = case_on(&mut store, "tile-1", "Do I sell the van?", "It was a gift.");
    let review = store.review_case(&case.id, PromotionState::Private);
    review.expect("review");
    assert!(!is_in_prompt(&mut store, &verdict.id));
    let change = json!({"kind": "replaced", "new_text": side});
    store
        .change_statement(&old, serde_json::from_value(change).expect("change"))
        .expect("record should close");
    let old = store.get_user_record(&old).expect("record");
    let change = old.validity.validity_history.last().expect("change");
    assert_eq!(change.replaced_by.as_ref(), Some(&verdict.id));
}

fn mark_item(store: &mut TwinStore, claim: &str, action: MemoryDigestAction) {
    let items = store.list_constitution_items().expect("items");
    let item = items.iter().find(|item| item.claim == claim).expect("item");
    let request = ConstitutionReviewRequest {
        action,
        rationale: None,
    };
    store
        .review_constitution_item(&item.id, request)
        .expect("review");
}

#[test]
fn a_gap_is_hidden_with_the_private_sentence_in_it() {
    let gaps_in_prompt = |store: &mut TwinStore| {
        let query = "quit job leave Peter boss husband";
        let context = store.select_twin_context(query, query, PromptTarget::default(), 5);
        context.expect("context").3.len()
    };
    let infer = |store: &mut TwinStore| {
        store.run_constitution_inference().expect("inference");
        store.list_action_gaps().expect("gaps").len()
    };

    let (mut store, _dir) = new_store();
    let private = record(&mut store, "Quit my job and leave Peter");
    decide(&mut store, "job", "Yes", "What now?", "It is.");
    let mut decision = store.list_decision_episodes().expect("decisions").remove(0);
    decision.initial_leaning = Some("Quit my job and leave Peter".to_string());
    let path = store.decisions_path.join("job.json");
    store.write_pretty_json(&path, &decision).expect("decision");
    assert_eq!(infer(&mut store), 1);
    assert_eq!(gaps_in_prompt(&mut store), 1);
    mark(&mut store, &private, PromotionState::Private);
    assert_eq!(gaps_in_prompt(&mut store), 0);
    assert!(!exported(&mut store).contains("leave Peter"));
    assert_eq!(infer(&mut store), 1);
    mark(&mut store, &private, PromotionState::Endorsed);
    assert_eq!(gaps_in_prompt(&mut store), 1);
    assert!(exported(&mut store).contains("Initial leaning: Quit my job and leave Peter"));

    // Made from a longer record. The second one is split inside the private sentence.
    for (secret, longer) in [
        (
            "I left because of my boss",
            "I left because of my boss but I say it was the pay.",
        ),
        (
            "I love my husband but I must leave him",
            "I love my husband but I must leave him. So I pack my bags.",
        ),
    ] {
        let (mut store, _dir) = new_store();
        let private = record(&mut store, secret);
        let mut longer = record_with(&mut store, longer, json!({}));
        longer.kind = UserRecordKind::ReasoningPattern;
        store.save_record(longer).expect("record");
        assert_eq!(infer(&mut store), 1);
        mark(&mut store, &private, PromotionState::Private);
        let export = exported(&mut store);
        assert!(!export.contains("my boss") && !export.contains("must leave him"));
        assert_eq!(infer(&mut store), 1);
        assert_eq!(infer(&mut store), 1);
    }
}

#[test]
fn a_private_item_hides_the_note_of_its_click() {
    let reason = "I owe my brother a lot of money.";
    for (text, saved) in [
        (
            crate::services::debate::verdict_record_content(None, None, Some(reason)),
            json!({"debate_id": "debate-1", "rationale": reason}),
        ),
        (
            "Accepted response from A for prompt: Sell the van?".to_string(),
            json!({"feedback_type": "accept", "rationale": reason}),
        ),
    ] {
        let (mut store, _dir) = new_store();
        let mut click = record_with(&mut store, &text, saved);
        click.kind = UserRecordKind::ReasoningPattern;
        store.save_record(click).expect("record");
        store.run_constitution_inference().expect("inference");
        let note = json!({"feedback_type": "insight", "rationale": format!("{reason} It rains.")});
        record_with(&mut store, "The van is red.", note);
        follow(&mut store, "tile-1", json!({}), "Do I buy a boat?");
        let case = case_on(
            &mut store,
            "tile-1",
            "Who buys the van?",
            &format!("{reason} He asked."),
        );
        assert!(is_in_prompt(&mut store, &case.id));
        mark_item(&mut store, &text, MemoryDigestAction::Private);
        assert!(!is_in_prompt(&mut store, &case.id));
        assert!(!exported(&mut store).contains("owe my brother"));
        mark_item(&mut store, &text, MemoryDigestAction::Keep);
        assert!(is_in_prompt(&mut store, &case.id));
        assert!(exported(&mut store).contains("owe my brother"));
    }
}

#[test]
fn the_export_withholds_answers_that_follow_a_click_with_private_words() {
    let (mut store, _dir) = new_store();
    let secret = "Do I leave Peter and sell the van?";
    let private = record(&mut store, secret);
    let text = format!("Accepted response from A for prompt: {secret}");
    let click = record_with(&mut store, &text, json!({"feedback_type": "accept"})).id;
    follow(&mut store, "tile-1", json!({}), "Do I buy a boat?");
    log(
        &mut store,
        "chat-1",
        TraceEventType::ResponseRegenerated,
        json!({"tile_id": "tile-1", "action_gap_ids": [], "approved_twin_record_ids": [click]}),
    );
    let case = case_on(&mut store, "tile-1", "Do I buy a boat?", "I like water.");
    decide(&mut store, "boat", "Yes", "Buy a boat?", "It is.");
    let mut decision = store.list_decision_episodes().expect("decisions").remove(0);
    let prediction = json!({
        "predicted_option": "Yes", "matched_option_index": 0, "parse_mode": "json",
        "model_id": "m", "context_version": "c", "sealed_at": "2026-12-01T00:00:00Z",
        "rationale": "Wants to go away from him.", "context_refs": [click],
    });
    decision.twin_prediction = Some(serde_json::from_value(prediction).expect("prediction"));
    let path = store.decisions_path.join("boat.json");
    store.write_pretty_json(&path, &decision).expect("decision");
    for (state, is_shown) in [
        (PromotionState::Endorsed, true),
        (PromotionState::Private, false),
        (PromotionState::Endorsed, true),
    ] {
        mark(&mut store, &private, state);
        let export = exported(&mut store);
        assert_eq!(export.contains("go away from him"), is_shown);
        assert_eq!(export.contains("Ask Peter."), is_shown);
        assert_eq!(is_exported(&mut store, &case.id), is_shown);
        // The click itself stays, with other words.
        assert!(export.contains(&click));
    }
}

#[test]
fn a_chat_log_that_cannot_be_read_hides_only_its_own_chat() {
    let (mut store, dir) = new_store();
    let private = record(&mut store, "My knees hurt.");
    ask(&mut store, "chat-old", "tile-1", &[]);
    ask(&mut store, "chat-1", "tile-1", &[]);
    let old = approved_case(&mut store, "chat-old", "It was a gift.");
    let other = case_on(&mut store, "tile-1", "What of the van?", "It is red.");
    let mut verdict = verdict_record(&mut store, "debate-1", "Sell it soon");
    verdict.evidence_refs[0].session_id = "chat-old".to_string();
    store.save_record(verdict.clone()).expect("record");
    mark(&mut store, &private, PromotionState::Private);
    let path = store.trace_file_path("chat-old");
    let away = path.with_extension("away");
    std::fs::rename(&path, &away).expect("rename");
    // A directory in place of the file gives a real read error.
    std::fs::create_dir(&path).expect("directory");
    let mut store = TwinStore::new(dir.path().to_path_buf());
    for id in [&old.id, &verdict.id] {
        assert!(!is_in_prompt(&mut store, id));
        assert!(!is_exported(&mut store, id));
    }
    assert!(is_in_prompt(&mut store, &other.id));
    std::fs::remove_dir(&path).expect("remove");
    std::fs::rename(&away, &path).expect("rename");
    for id in [&old.id, &verdict.id, &other.id] {
        assert!(is_in_prompt(&mut store, id));
    }
}

#[test]
fn a_private_case_about_a_common_prompt_hides_no_other_branch() {
    for prompt in ["Go on.", "Why?", "What do you think?", "为什么？"] {
        let (mut store, _dir) = new_store();
        follow(&mut store, "tile-1", json!({}), prompt);
        follow(&mut store, "tile-2", json!({"tile": "tile-1"}), "And then?");
        follow(&mut store, "tile-8", json!({}), prompt);
        follow(
            &mut store,
            "tile-9",
            json!({"tile": "tile-8"}),
            "Which boat?",
        );
        let private = case_on(&mut store, "tile-1", prompt, "It was a gift.");
        let after = case_on(&mut store, "tile-2", "Who buys the van?", "He asked me.");
        let other = case_on(&mut store, "tile-9", "And the van?", "It is red.");
        store
            .review_case(&private.id, PromotionState::Private)
            .expect("review");
        assert!(!is_in_prompt(&mut store, &after.id), "{prompt}");
        assert!(is_in_prompt(&mut store, &other.id), "{prompt}");
    }
}
