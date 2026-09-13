//! Vault-scoped Canvas exports. Provenance on the note repairs a session link when
//! note persistence succeeded but session persistence or index updates failed.

use crate::models::canvas::{CanvasSession, ResponseStatus};
use crate::models::canvas_working_note::{WorkingNoteLink, WorkingNoteMode, WorkingNoteOptions};
use crate::models::note::{Note, NoteCreate, NoteStatus, NoteUpdate, CURRENT_NOTE_SCHEMA_VERSION};
use crate::services::knowledge_store::KnowledgeStore;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;

#[path = "canvas_working_note_content.rs"]
mod content;
use content::{managed_region, refresh_transcript, revision, wrap_transcript};

const PROVENANCE: &str = "grafyn_canvas_working_note";

pub struct WorkingNoteWrite {
    pub note: Note,
    pub updated: bool,
    pub vault_key: String,
}

pub fn vault_key(path: &Path) -> Result<String, String> {
    let canonical = path.canonicalize().map_err(|error| error.to_string())?;
    let key = canonical.to_string_lossy().replace('\\', "/");
    Ok(if cfg!(windows) {
        key.to_lowercase()
    } else {
        key
    })
}

pub fn note_revision(note: &Note) -> String {
    // Desktop dependencies enable serde_json/preserve_order; explicitly sort
    // every object so a fresh HashMap from disk has the same change token.
    let mut value = serde_json::to_value(note).expect("note is serializable");
    value.sort_all_objects();
    revision(&value.to_string())
}

fn provenance<'a>(note: &'a Note, session_id: &str, vault: &str, role: &str) -> Option<&'a Value> {
    note.properties.get(PROVENANCE).filter(|value| {
        value["session_id"].as_str() == Some(session_id)
            && value["vault_key"].as_str() == Some(vault)
            && value["role"].as_str() == Some(role)
    })
}

fn find_working_note(
    store: &KnowledgeStore,
    session: &CanvasSession,
    vault: &str,
) -> Result<Option<Note>, String> {
    if let Some(link) = session.working_note_links.get(vault) {
        let note = store.get_note(&link.note_id).map_err(|_| {
            "working_note_missing: The linked note is unavailable. Restore it or save a copy."
                .to_string()
        })?;
        if provenance(&note, &session.id, vault, "working").is_none() {
            return Err("working_note_identity_changed: The linked note's provenance changed. Open it or save a copy.".into());
        }
        return Ok(Some(note));
    }

    // Never guess from a title or a legacy export. This also works after restart.
    let candidates = store
        .list_full_notes()
        .map_err(|error| error.to_string())?
        .into_iter()
        .filter(|note| provenance(note, &session.id, vault, "working").is_some())
        .collect::<Vec<_>>();
    if candidates.len() > 1 {
        return Err(
            "working_note_ambiguous: Multiple notes claim this session. Open them before updating."
                .into(),
        );
    }
    Ok(candidates.into_iter().next())
}

pub fn working_note_metadata(
    store: &KnowledgeStore,
    session: &CanvasSession,
) -> Result<Value, String> {
    let vault = vault_key(store.vault_path())?;
    match find_working_note(store, session, &vault) {
        Ok(Some(note)) => {
            let conflict = managed_region(&note.content, &session.id)
                .and_then(|(_, _, region)| {
                    let expected = provenance(&note, &session.id, &vault, "working")
                        .and_then(|value| value["managed_revision"].as_str())
                        .unwrap_or("");
                    if revision(region) == expected {
                        Ok(())
                    } else {
                        Err("working_note_managed_region_changed".into())
                    }
                })
                .err();
            Ok(
                json!({ "vault_key": vault, "note_id": note.id, "revision": note_revision(&note), "note": note, "managed_conflict": conflict, "missing": false }),
            )
        }
        Ok(None) => Ok(
            json!({ "vault_key": vault, "note_id": null, "note": null, "revision": null, "missing": false }),
        ),
        Err(error) => Ok(
            json!({ "vault_key": vault, "note_id": session.working_note_links.get(&vault).map(|link| &link.note_id), "note": null, "revision": null, "missing": error.starts_with("working_note_missing"), "managed_conflict": error }),
        ),
    }
}

/// Save an authored editor draft only against the exact note/vault it was read from.
/// The managed baseline is deliberately retained: editing a transcript is allowed,
/// but subsequent transcript refresh must still detect and protect that edit.
pub fn save_working_note_content(
    store: &mut KnowledgeStore,
    session: &mut CanvasSession,
    content: String,
    expected_revision: &str,
    expected_vault: &str,
) -> Result<WorkingNoteWrite, String> {
    let vault = vault_key(store.vault_path())?;
    if expected_vault != vault {
        return Err(
            "working_note_vault_changed: Reload the working note in the current vault.".into(),
        );
    }
    let previous = find_working_note(store, session, &vault)?
        .ok_or("working_note_missing: Create a working note before saving a draft.")?;
    if expected_revision != note_revision(&previous) {
        return Err("working_note_revision_conflict: The note changed since it was opened. Reload it before saving.".into());
    }
    let note = if content == previous.content {
        previous
    } else {
        store
            .update_note(
                &previous.id,
                NoteUpdate {
                    content: Some(content),
                    ..Default::default()
                },
            )
            .map_err(|error| error.to_string())?
    };
    let managed_revision = provenance(&note, &session.id, &vault, "working")
        .and_then(|value| value["managed_revision"].as_str())
        .unwrap_or("")
        .to_owned();
    session.working_note_links.insert(
        vault.clone(),
        WorkingNoteLink {
            note_id: note.id.clone(),
            managed_revision,
        },
    );
    Ok(WorkingNoteWrite {
        note,
        updated: true,
        vault_key: vault,
    })
}

/// Caller holds the KnowledgeStore write lock throughout and persists the returned
/// session before releasing its CanvasStore lock. Both stores use write_atomic.
pub fn write_working_note(
    store: &mut KnowledgeStore,
    session: &mut CanvasSession,
    options: &WorkingNoteOptions,
) -> Result<WorkingNoteWrite, String> {
    let vault = vault_key(store.vault_path())?;
    if options
        .expected_vault
        .as_ref()
        .is_some_and(|expected| expected != &vault)
    {
        return Err(
            "working_note_vault_changed: Reload the working note in the current vault.".into(),
        );
    }
    let transcript = render_transcript(session);
    let copy = options.mode == WorkingNoteMode::SaveCopy;

    if copy {
        if let Some(request_id) = options.request_id.as_deref() {
            for note in store.list_full_notes().map_err(|error| error.to_string())? {
                if provenance(&note, &session.id, &vault, "copy")
                    .is_some_and(|value| value["request_id"].as_str() == Some(request_id))
                {
                    return Ok(WorkingNoteWrite {
                        note,
                        updated: false,
                        vault_key: vault,
                    });
                }
            }
        }
    }

    let previous = if copy {
        // A copy remains available when the working note is missing or conflicted.
        find_working_note(store, session, &vault).ok().flatten()
    } else {
        find_working_note(store, session, &vault)?
    };
    let updated = previous.is_some() && !copy;
    let desired_content = if let Some(note) = previous.as_ref() {
        if copy {
            // Preserve authored and manually edited transcript text in a copy.
            format!(
                "{}\n\n## Latest Canvas transcript\n\n{}",
                note.content, transcript
            )
        } else {
            if options
                .expected_revision
                .as_ref()
                .is_some_and(|expected| expected != &note_revision(note))
            {
                return Err("working_note_revision_conflict: The note changed since it was opened. Reload it before updating.".into());
            }
            let expected = provenance(note, &session.id, &vault, "working")
                .and_then(|value| value["managed_revision"].as_str())
                .unwrap_or("");
            refresh_transcript(&note.content, &session.id, expected, &transcript)?
        }
    } else {
        format!(
            "# {}\n\n## Working notes\n\n\n\n{}",
            session.title,
            wrap_transcript(&session.id, &transcript)
        )
    };

    let managed_revision = if copy {
        String::new()
    } else {
        let (_, _, region) = managed_region(&desired_content, &session.id)?;
        revision(region)
    };
    let mut properties = if updated {
        previous.as_ref().unwrap().properties.clone()
    } else {
        HashMap::new()
    };
    properties.insert(
        PROVENANCE.into(),
        json!({
            "session_id": session.id, "vault_key": vault,
            "role": if copy { "copy" } else { "working" },
            "managed_revision": managed_revision, "request_id": options.request_id,
        }),
    );

    let note = if updated {
        let previous = previous.unwrap();
        if previous.content == desired_content && previous.properties == properties {
            previous
        } else {
            store
                .update_note(
                    &previous.id,
                    NoteUpdate {
                        content: Some(desired_content),
                        properties: Some(properties),
                        ..Default::default()
                    },
                )
                .map_err(|error| error.to_string())?
        }
    } else {
        store
            .create_note(NoteCreate {
                title: if copy {
                    format!("{} (copy)", session.title)
                } else {
                    session.title.clone()
                },
                content: desired_content,
                relative_path: None,
                aliases: Vec::new(),
                status: NoteStatus::Evidence,
                tags: session.tags.clone(),
                schema_version: CURRENT_NOTE_SCHEMA_VERSION,
                migration_source: None,
                optimizer_managed: false,
                properties,
            })
            .map_err(|error| error.to_string())?
    };
    if !copy {
        session.working_note_links.insert(
            vault.clone(),
            WorkingNoteLink {
                note_id: note.id.clone(),
                managed_revision,
            },
        );
    }
    Ok(WorkingNoteWrite {
        note,
        updated,
        vault_key: vault,
    })
}

fn render_transcript(session: &CanvasSession) -> String {
    let mut text = String::new();
    if let Some(description) = &session.description {
        text.push_str(&format!("{description}\n\n"));
    }
    for tile in &session.prompt_tiles {
        text.push_str(&format!("## Prompt\n\n{}\n\n", tile.prompt));
        let mut responses = tile.responses.iter().collect::<Vec<_>>();
        responses.sort_by_key(|(id, _)| *id);
        for (model_id, response) in responses {
            if response.status == ResponseStatus::Completed {
                text.push_str(&format!(
                    "### {} ({model_id})\n\n{}\n\n",
                    response.model_name, response.content
                ));
            }
        }
    }
    for debate in &session.debates {
        text.push_str("## Debate\n\n");
        for round in &debate.rounds {
            text.push_str(&format!(
                "### Round {} - {}\n\n",
                round.round_number, round.topic
            ));
            for response in &round.responses {
                text.push_str(&format!(
                    "**{} ({}):**\n\n{}\n\n",
                    response.model_name, response.model_id, response.content
                ));
            }
        }
    }
    text
}

#[cfg(test)]
#[path = "canvas_working_note_tests.rs"]
mod tests;
