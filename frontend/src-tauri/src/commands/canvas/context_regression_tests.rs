use super::*;
use crate::models::note::Note;
use crate::services::{
    graph_index::GraphIndex, priority::PriorityScoringService, retrieval::RetrievalService,
    search::SearchService,
};

fn search_fixture(query: &str) -> Vec<RetrievalResult> {
    let dir = tempfile::tempdir().unwrap();
    let mut search = SearchService::new(dir.path().to_path_buf()).unwrap();
    let note = Note {
        id: "target".into(),
        title: "Kestrel Budget".into(),
        content: "The opal staircase constraint limits the design to twelve modules.".into(),
        ..Default::default()
    };
    search.index_note(&note).unwrap();
    search.commit().unwrap();
    let mut graph = GraphIndex::new();
    graph.build_from_notes(&[note]);
    let priority = PriorityScoringService::new(dir.path().to_path_buf());
    RetrievalService::new(dir.path().to_path_buf())
        .retrieve(&search, &graph, &priority, query, 5, &[])
        .unwrap()
}

#[test]
fn exact_title_survives_canvas_quality_gate_in_small_vault() {
    let results = search_fixture("Kestrel Budget");
    assert_eq!(results[0].note.id, "target");
    assert_eq!(
        should_use_retrieved_notes("Kestrel Budget", &results),
        RetrievalDecisionReason::UseRetrievedNotes,
        "actual results: {results:?}"
    );
}

#[test]
fn unique_phrase_survives_canvas_quality_gate_in_small_vault() {
    let results = search_fixture("opal staircase constraint");
    assert_eq!(results[0].note.id, "target");
    assert_eq!(
        should_use_retrieved_notes("opal staircase constraint", &results),
        RetrievalDecisionReason::UseRetrievedNotes,
        "actual results: {results:?}"
    );
}

#[test]
fn low_score_loose_overlap_and_short_common_phrase_remain_filtered() {
    let mut results = search_fixture("opal staircase constraint");
    results[0].snippet =
        "The constraint appears first, then unrelated material, then a staircase.".into();
    assert_eq!(
        should_use_retrieved_notes("opal staircase constraint", &results),
        RetrievalDecisionReason::WeakTopScore
    );
    results[0].snippet = "A red fox appears here.".into();
    assert_eq!(
        should_use_retrieved_notes("red fox", &results),
        RetrievalDecisionReason::WeakTopScore
    );
    results[0].note.title = "opal staircase constraint".into();
    results[0].relevance_reasons = vec!["graph neighbor (1 hop)".into()];
    assert_eq!(
        should_use_retrieved_notes("opal staircase constraint", &results),
        RetrievalDecisionReason::NoKeywordMatch
    );
}

#[test]
fn note_excerpt_reports_exact_unicode_truncation_and_full_content() {
    let original = "界".repeat(1600);
    let mut note = TileContextNote {
        id: "note".into(),
        title: "Long note".into(),
        snippet: truncate_note_context_content(&original, 1500),
        score: 1.0,
        pinned: true,
    };
    let excerpt = note_excerpt(&note, Some(&original));
    assert_eq!(excerpt.original_chars, Some(1600));
    assert_eq!(excerpt.included_chars, 1503);
    assert_eq!(excerpt.text, note.snippet);
    assert!(excerpt.truncated);
    assert_eq!(excerpt.selection, "truncated_note");
    note.snippet = original.clone();
    let full = note_excerpt(&note, Some(&original));
    assert!(!full.truncated);
    assert_eq!(full.selection, "whole_note");
}

#[test]
fn budgeted_note_receipt_has_only_selected_notes_and_all_selected_passages() {
    let candidates = vec![
        TileContextNote {
            id: "kept".into(),
            title: "Kept".into(),
            snippet: "old short snippet".into(),
            score: 7.0,
            pinned: true,
        },
        TileContextNote {
            id: "dropped".into(),
            title: "Dropped".into(),
            snippet: "Not selected".into(),
            score: 5.0,
            pinned: false,
        },
    ];
    let selected = vec![
        ("kept".into(), "Kept".into(), "First exact passage".into()),
        ("kept".into(), "Kept".into(), "Second exact passage".into()),
    ];
    let notes = selected_context_notes(&selected, &candidates);
    assert_eq!(notes.len(), 1);
    assert_eq!(
        notes[0].snippet,
        "First exact passage\n\nSecond exact passage"
    );
    assert!(notes[0].pinned);
}

#[test]
fn included_memory_matches_actual_composed_branch_memory() {
    let mut session = CanvasSession::default();
    let mut request: PromptRequest = serde_json::from_value(serde_json::json!({"prompt":"Continue", "models":["local"], "parent_tile_id":"parent", "parent_model_id":"local", "context_mode":"compact"})).unwrap();
    assert!(included_working_memory(&session, &request).is_none());
    session.branch_memories.insert(
        "parent::local".into(),
        crate::models::canvas::CanvasWorkingMemory {
            question: "Preserve the dimensional constraint".into(),
            ..Default::default()
        },
    );
    let memory = included_working_memory(&session, &request).unwrap();
    assert!(compose_system_prompt(&session, &request, None)
        .unwrap()
        .contains(&memory));
    request.context_mode = ContextMode::None;
    assert!(included_working_memory(&session, &request).is_none());
}
