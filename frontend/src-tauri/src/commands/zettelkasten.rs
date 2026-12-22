use crate::commands::commit_note_writes;
use crate::models::link_discovery::{
    DismissLinkSuggestionResponse, LinkDiscoveryStatus, LinkSuggestionQueueEntry,
};
use crate::models::note::{
    ApplyLinksRequest, ApplyLinksResponse, NoteUpdate, RelationType, ZettelLinkCandidate,
};
use crate::AppState;
use std::collections::{HashMap, HashSet};
use tauri::State;

/// Get the reverse link type for bidirectional linking
fn reverse_link_type(link_type: &str) -> String {
    RelationType::from_str_lossy(link_type)
        .reverse()
        .to_string()
}

// ── Wikilink insertion ───────────────────────────────────────────────────

/// Add a wikilink to a note's content in the appropriate section.
/// Returns the new content if a link was added, or None if it already exists.
fn add_wikilink_to_content(content: &str, target: &str, link_type: &str) -> Option<String> {
    // Check if link already exists
    let link_marker = format!("[[{}]]", target);
    if content.contains(&link_marker) {
        return None;
    }

    let link_line = format!("- [[{}]] ({})", target, link_type);

    // Strategy: find existing section, or insert before ## Sources, or append
    let lines: Vec<&str> = content.lines().collect();
    let mut result_lines: Vec<String> = Vec::new();
    let mut inserted = false;

    // Look for "## Related Concepts" or "## See Also"
    let related_idx = lines.iter().position(|l| l.trim() == "## Related Concepts");
    let see_also_idx = lines.iter().position(|l| l.trim() == "## See Also");
    let sources_idx = lines.iter().position(|l| l.trim() == "## Sources");

    if let Some(idx) = related_idx.or(see_also_idx) {
        // Insert after the section header and any existing list items
        let mut insert_after = idx;
        for (j, line) in lines.iter().enumerate().skip(idx + 1) {
            if line.starts_with("- ") || line.trim().is_empty() {
                insert_after = j;
            } else {
                break;
            }
        }
        for (i, line) in lines.iter().enumerate() {
            result_lines.push(line.to_string());
            if i == insert_after && !inserted {
                result_lines.push(link_line.clone());
                inserted = true;
            }
        }
    } else if let Some(idx) = sources_idx {
        // Insert before ## Sources with a new Related Concepts section
        for (i, line) in lines.iter().enumerate() {
            if i == idx && !inserted {
                result_lines.push("## Related Concepts".to_string());
                result_lines.push(link_line.clone());
                result_lines.push(String::new());
                inserted = true;
            }
            result_lines.push(line.to_string());
        }
    }

    if !inserted {
        // Append to end with a new section
        result_lines = lines.iter().map(|l| l.to_string()).collect();
        result_lines.push(String::new());
        result_lines.push("## Related Concepts".to_string());
        result_lines.push(link_line);
    }

    Some(result_lines.join("\n"))
}

/// Deduplicate candidates, keeping the highest confidence for each target
fn deduplicate_links(links: Vec<ZettelLinkCandidate>) -> Vec<ZettelLinkCandidate> {
    let mut seen: HashMap<String, ZettelLinkCandidate> = HashMap::new();

    for link in links {
        let entry = seen.entry(link.target_id.clone()).or_insert(link.clone());
        if link.confidence > entry.confidence {
            *entry = link;
        }
    }

    seen.into_values().collect()
}

// ── Tauri commands ───────────────────────────────────────────────────────

/// Apply discovered links to a note (creates bidirectional wikilinks)
#[tauri::command]
pub async fn apply_links(
    state: State<'_, AppState>,
    #[allow(non_snake_case)] noteId: String,
    request: ApplyLinksRequest,
) -> Result<ApplyLinksResponse, String> {
    apply(state.inner(), noteId, request).await
}

async fn apply(
    state: &AppState,
    note_id: String,
    request: ApplyLinksRequest,
) -> Result<ApplyLinksResponse, String> {
    let requested_candidates = deduplicate_links(request.candidates);
    let links_attempted = requested_candidates.len();

    let mut links_created = 0;
    let mut dirty_note_ids: HashSet<String> = HashSet::new();
    let notes = state.knowledge_store.read().await.cached_full_notes();

    for candidate in &requested_candidates {
        let (target_link, target_content) = {
            let store = state.knowledge_store.read().await;
            let target = match store.get_note(&candidate.target_id) {
                Ok(t) => t,
                Err(_) => continue,
            };
            (target.link_target(&notes).to_string(), target.content)
        };
        let mut target_updated = false;

        // Add forward link (source → target)
        let source_updated = {
            let store = state.knowledge_store.read().await;
            let source = store.get_note(&note_id).map_err(|e| e.to_string())?;

            if let Some(new_content) =
                add_wikilink_to_content(&source.content, &target_link, &candidate.link_type)
            {
                drop(store);
                let mut store = state.knowledge_store.write().await;
                store
                    .update_note(
                        &note_id,
                        NoteUpdate {
                            content: Some(new_content),
                            ..Default::default()
                        },
                    )
                    .map_err(|e| e.to_string())?;
                true
            } else {
                false
            }
        };

        // Add reverse link (target → source)
        let reverse_type = reverse_link_type(&candidate.link_type);
        let source_link = {
            let store = state.knowledge_store.read().await;
            store
                .get_note(&note_id)
                .map(|n| n.link_target(&notes).to_string())
                .unwrap_or_default()
        };

        {
            if let Some(new_content) =
                add_wikilink_to_content(&target_content, &source_link, &reverse_type)
            {
                let mut store = state.knowledge_store.write().await;
                target_updated = store
                    .update_note(
                        &candidate.target_id,
                        NoteUpdate {
                            content: Some(new_content),
                            ..Default::default()
                        },
                    )
                    .is_ok();
            }
        }

        if source_updated {
            links_created += 1;
            dirty_note_ids.insert(note_id.clone());
        }
        if target_updated {
            dirty_note_ids.insert(candidate.target_id.clone());
        }
    }

    if !dirty_note_ids.is_empty() {
        let dirty_ids: Vec<String> = dirty_note_ids.iter().cloned().collect();
        commit_note_writes(state, &dirty_ids, "links_applied").await;
    }

    Ok(ApplyLinksResponse {
        note_id,
        links_created,
        links_attempted,
    })
}

/// List cached link suggestions for the global inbox.
#[tauri::command]
pub async fn list_link_suggestion_queue(
    state: State<'_, AppState>,
    status: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<LinkSuggestionQueueEntry>, String> {
    let discovery = state.link_discovery.read().await;
    Ok(discovery.list_queue_entries(status.as_deref(), limit.unwrap_or(25)))
}

/// Dismiss a cached suggestion so it is never suggested for this note again.
#[tauri::command]
pub async fn dismiss_link_suggestion(
    state: State<'_, AppState>,
    #[allow(non_snake_case)] noteId: String,
    #[allow(non_snake_case)] targetId: String,
) -> Result<DismissLinkSuggestionResponse, String> {
    let mut discovery = state.link_discovery.write().await;
    Ok(discovery.dismiss_suggestion(&noteId, &targetId))
}

/// Get background discovery worker status and queue metrics.
#[tauri::command]
pub async fn get_link_discovery_status(
    state: State<'_, AppState>,
) -> Result<LinkDiscoveryStatus, String> {
    let settings = state.settings_service.read().await;
    let discovery = state.link_discovery.read().await;
    Ok(discovery.status(settings.get()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::commit_note_write_tests::build_test_state;
    use crate::models::note::NoteCreate;

    #[tokio::test]
    async fn accepted_links_reach_notes_whose_title_a_wikilink_cannot_hold() {
        let (state, vault, _data) = build_test_state();
        // An outside file, whose id is not its path: `outside-md`.
        std::fs::write(vault.path().join("Outside.md"), "# Log [draft]\n\nBody").unwrap();
        let mut ids = Vec::new();
        {
            let mut store = state.knowledge_store.write().await;
            store.refresh_cache();
            ids.extend(store.cached_full_notes().into_iter().map(|note| note.id));
            for title in ["Plan [draft]", "A | B", "A", "Twin", "Twin", "Source [x]"] {
                let create: NoteCreate =
                    serde_json::from_value(serde_json::json!({"title": title, "content": "Body"}))
                        .unwrap();
                ids.push(store.create_note(create).unwrap().id);
            }
        }
        let source = ids.pop().unwrap();
        for target_id in &ids {
            let link = serde_json::json!({
                "target_id": target_id, "target_title": "", "link_type": "supports",
                "confidence": 1.0, "reason": ""
            });
            let request = || {
                serde_json::from_value(serde_json::json!({"candidates": [link.clone()]})).unwrap()
            };
            let first = apply(&state, source.clone(), request()).await.unwrap();
            assert_eq!(first.links_created, 1, "{target_id}");
            let second = apply(&state, source.clone(), request()).await.unwrap();
            assert_eq!(second.links_created, 0, "{target_id}");

            let graph = state.graph_index.read().await;
            let reaches =
                |from: &str, to: &str| graph.get_outgoing(from).iter().any(|n| n.id == to);
            assert!(reaches(&source, target_id), "to {target_id}");
            assert!(reaches(target_id, &source), "from {target_id}");
        }
    }
}
