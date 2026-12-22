//! Contradiction hints: similar notes whose status or tags disagree with the
//! note being viewed. Built on the same keyword index as retrieval.

use crate::services::canvas_block;
use crate::services::knowledge_store::KnowledgeStore;
use crate::services::search::SearchService;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// A potential contradiction between notes
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Contradiction {
    pub note_id: String,
    pub title: String,
    pub snippet: String,
    pub similarity_score: f32,
    pub conflict_type: String,
    pub details: String,
}

/// Find potential contradictions for a note
pub fn find_contradictions(
    search: &SearchService,
    store: &KnowledgeStore,
    note_id: &str,
) -> Result<Vec<Contradiction>, String> {
    let note = store.get_note(note_id).map_err(|e| e.to_string())?;

    // Find similar notes
    let similar = search
        .find_similar(note_id, &canvas_block::without_markers(&note.content), 10)
        .map_err(|e| e.to_string())?;

    // BM25 scores aren't 0-1: judge similarity relative to the best match.
    let max_score = similar.iter().map(|r| r.score).fold(0.0_f32, f32::max);
    let mut contradictions = Vec::new();
    let note_status = note.status.to_string();
    let note_tags: HashSet<String> = note.tags.iter().cloned().collect();

    for result in similar {
        if result.note.id == note_id {
            continue;
        }

        let similarity = if max_score > 0.0 {
            result.score / max_score
        } else {
            0.0
        };

        // Status mismatch on similar content. The best match is always ratio 1.0, so an
        // absolute BM25 floor keeps sparse vaults from flagging weak top hits.
        if similarity > 0.7 && result.score > 0.7 && result.note.status.to_string() != note_status {
            contradictions.push(Contradiction {
                note_id: result.note.id.clone(),
                title: result.note.title.clone(),
                snippet: result.snippet.clone().unwrap_or_default(),
                similarity_score: similarity,
                conflict_type: "status_mismatch".to_string(),
                details: format!(
                    "Status '{}' vs '{}' on similar content",
                    note_status, result.note.status
                ),
            });
        }

        // Tag mismatch on highly similar content (same absolute floor as above)
        if similarity > 0.8 && result.score > 0.8 {
            let similar_tags: HashSet<String> = result.note.tags.iter().cloned().collect();
            if !note_tags.is_empty()
                && !similar_tags.is_empty()
                && note_tags.is_disjoint(&similar_tags)
            {
                contradictions.push(Contradiction {
                    note_id: result.note.id.clone(),
                    title: result.note.title.clone(),
                    snippet: result.snippet.unwrap_or_default(),
                    similarity_score: similarity,
                    conflict_type: "tag_mismatch".to_string(),
                    details: format!(
                        "Tags {:?} vs {:?} on similar content",
                        note_tags.iter().collect::<Vec<_>>(),
                        similar_tags.iter().collect::<Vec<_>>()
                    ),
                });
            }
        }
    }

    Ok(contradictions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::note::{NoteCreate, NoteStatus};
    use tempfile::TempDir;

    fn create(
        store: &mut KnowledgeStore,
        search: &mut SearchService,
        title: &str,
        content: &str,
        status: NoteStatus,
    ) -> String {
        let note = store
            .create_note(NoteCreate {
                title: title.into(),
                content: content.into(),
                relative_path: None,
                aliases: Vec::new(),
                status,
                tags: Vec::new(),
                schema_version: crate::models::note::CURRENT_NOTE_SCHEMA_VERSION,
                migration_source: None,
                properties: Default::default(),
            })
            .unwrap();
        search.index_note(&note).unwrap();
        note.id
    }

    #[test]
    fn contradictions_use_relative_similarity() {
        let tmp = TempDir::new().unwrap();
        let mut store = KnowledgeStore::new(tmp.path().join("vault"), tmp.path().join("data"));
        let mut search = SearchService::new(tmp.path().join("data")).unwrap();
        let words = "alpha bravo charlie delta echoes foxtrot golfer hotel indigo juliet";
        let src = create(&mut store, &mut search, "Source", words, NoteStatus::Draft);
        let close = create(
            &mut store,
            &mut search,
            "Close",
            words,
            NoteStatus::Canonical,
        );
        let weak = create(
            &mut store,
            &mut search,
            "Weak",
            "alpha plus unrelated filler words entirely",
            NoteStatus::Canonical,
        );
        search.commit().unwrap();

        let found = find_contradictions(&search, &store, &src).unwrap();
        assert!(found.iter().any(|c| c.note_id == close));
        assert!(!found.iter().any(|c| c.note_id == weak), "{found:?}");
        assert!(found.iter().all(|c| c.similarity_score <= 1.0));
    }
}
