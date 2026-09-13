use super::*;
use crate::services::atomic_io::assert_no_tmp_siblings;
use tempfile::TempDir;

fn fixture() -> (TempDir, KnowledgeStore, CanvasSession) {
    let dir = tempfile::tempdir().unwrap();
    let store = KnowledgeStore::new(dir.path().join("vault"), dir.path().join("data"));
    let session = CanvasSession {
        id: "session-1".into(),
        title: "Exploration".into(),
        description: Some("Original question".into()),
        ..Default::default()
    };
    (dir, store, session)
}

#[test]
fn repeat_export_updates_same_note_and_preserves_authored_content() {
    let (_dir, mut store, mut session) = fixture();
    let first = write_working_note(&mut store, &mut session, &Default::default()).unwrap();
    let authored = store
        .update_note(
            &first.note.id,
            NoteUpdate {
                content: Some(format!(
                    "{}\n\nMy conclusion: keep the disagreement.",
                    first.note.content
                )),
                ..Default::default()
            },
        )
        .unwrap();
    session.description = Some("Revised question".into());
    let updated = write_working_note(
        &mut store,
        &mut session,
        &WorkingNoteOptions {
            expected_revision: Some(note_revision(&authored)),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(updated.note.id, first.note.id);
    assert!(updated.updated);
    assert!(updated
        .note
        .content
        .ends_with("My conclusion: keep the disagreement."));
    assert!(updated.note.content.contains("Revised question"));
    assert!(!updated.note.content.contains("Original question"));
    assert_eq!(store.list_notes().unwrap().len(), 1);
    assert_no_tmp_siblings(store.vault_path());
}

#[test]
fn stale_revision_rejects_concurrent_authored_edits_without_writing() {
    let (_dir, mut store, mut session) = fixture();
    let first = write_working_note(&mut store, &mut session, &Default::default()).unwrap();
    let edited = store
        .update_note(
            &first.note.id,
            NoteUpdate {
                content: Some(format!("{}\nExternal addition", first.note.content)),
                ..Default::default()
            },
        )
        .unwrap();
    let result = write_working_note(
        &mut store,
        &mut session,
        &WorkingNoteOptions {
            expected_revision: Some(note_revision(&first.note)),
            ..Default::default()
        },
    );
    assert!(result.err().unwrap().contains("revision_conflict"));
    assert_eq!(store.get_note(&edited.id).unwrap().content, edited.content);
}

#[test]
fn edited_managed_text_and_deleted_markers_are_never_overwritten() {
    let (_dir, mut store, mut session) = fixture();
    let first = write_working_note(&mut store, &mut session, &Default::default()).unwrap();
    for content in [
        first
            .note
            .content
            .replace("Original question", "My changed transcript"),
        "My authored note without markers".into(),
    ] {
        store
            .update_note(
                &first.note.id,
                NoteUpdate {
                    content: Some(content.clone()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(write_working_note(&mut store, &mut session, &Default::default()).is_err());
        assert_eq!(store.get_note(&first.note.id).unwrap().content, content);
        assert!(working_note_metadata(&store, &session).unwrap()["managed_conflict"].is_string());
    }
}

#[test]
fn missing_note_surfaces_missing_and_does_not_silently_recreate() {
    let (_dir, mut store, mut session) = fixture();
    let first = write_working_note(&mut store, &mut session, &Default::default()).unwrap();
    store.delete_note(&first.note.id).unwrap();
    assert_eq!(
        working_note_metadata(&store, &session).unwrap()["missing"],
        true
    );
    assert!(
        write_working_note(&mut store, &mut session, &Default::default())
            .err()
            .unwrap()
            .contains("working_note_missing")
    );
    assert!(store.list_notes().unwrap().is_empty());
    let copy = write_working_note(
        &mut store,
        &mut session,
        &WorkingNoteOptions {
            mode: WorkingNoteMode::SaveCopy,
            ..Default::default()
        },
    )
    .unwrap();
    assert_ne!(copy.note.id, first.note.id);
    assert_eq!(
        session.working_note_links[&first.vault_key].note_id,
        first.note.id
    );
}

#[test]
fn retry_after_note_write_before_session_save_recovers_after_restart() {
    let (dir, mut store, mut session) = fixture();
    let first = write_working_note(&mut store, &mut session, &Default::default()).unwrap();
    session.working_note_links.clear(); // The session write never committed.
    let mut restarted_store =
        KnowledgeStore::new(dir.path().join("vault"), dir.path().join("data"));
    let recovered =
        write_working_note(&mut restarted_store, &mut session, &Default::default()).unwrap();
    assert_eq!(recovered.note.id, first.note.id);
    assert_eq!(restarted_store.list_notes().unwrap().len(), 1);
    assert_eq!(
        session.working_note_links[&first.vault_key].note_id,
        first.note.id
    );
}

#[test]
fn note_provenance_recovers_transcript_revision_after_partial_update() {
    let (_dir, mut store, mut session) = fixture();
    write_working_note(&mut store, &mut session, &Default::default()).unwrap();
    let old_links = session.working_note_links.clone();
    session.description = Some("New question".into());
    let updated = write_working_note(&mut store, &mut session, &Default::default()).unwrap();
    session.working_note_links = old_links;
    let recovered = write_working_note(&mut store, &mut session, &Default::default()).unwrap();
    assert_eq!(recovered.note.id, updated.note.id);
    assert_eq!(recovered.note.content, updated.note.content);
    assert_eq!(store.list_notes().unwrap().len(), 1);
}

#[test]
fn vault_switch_creates_distinct_link_and_rejects_stale_vault_request() {
    let (dir, mut store, mut session) = fixture();
    let first = write_working_note(&mut store, &mut session, &Default::default()).unwrap();
    store.set_vault_path(dir.path().join("other-vault"));
    assert!(write_working_note(
        &mut store,
        &mut session,
        &WorkingNoteOptions {
            expected_vault: Some(first.vault_key.clone()),
            ..Default::default()
        }
    )
    .err()
    .unwrap()
    .contains("vault_changed"));
    assert!(store.list_notes().unwrap().is_empty());
    let second = write_working_note(&mut store, &mut session, &Default::default()).unwrap();
    assert_ne!(first.vault_key, second.vault_key);
    assert_eq!(session.working_note_links.len(), 2);
    store.set_vault_path(dir.path().join("vault"));
    assert_eq!(
        store.get_note(&first.note.id).unwrap().content,
        first.note.content
    );
    assert_eq!(
        write_working_note(&mut store, &mut session, &Default::default())
            .unwrap()
            .note
            .id,
        first.note.id
    );
}

#[test]
fn legacy_export_with_same_title_is_untouched() {
    let (_dir, mut store, mut session) = fixture();
    let legacy = store
        .create_note(NoteCreate {
            title: session.title.clone(),
            content: "Legacy notes".into(),
            relative_path: None,
            aliases: Vec::new(),
            status: NoteStatus::Evidence,
            tags: Vec::new(),
            schema_version: CURRENT_NOTE_SCHEMA_VERSION,
            migration_source: None,
            optimizer_managed: false,
            properties: HashMap::new(),
        })
        .unwrap();
    let working = write_working_note(&mut store, &mut session, &Default::default()).unwrap();
    assert_ne!(working.note.id, legacy.id);
    assert_eq!(store.get_note(&legacy.id).unwrap().content, "Legacy notes");
}

#[test]
fn explicit_copy_preserves_edited_text_keeps_link_and_recovers_retry() {
    let (_dir, mut store, mut session) = fixture();
    let first = write_working_note(&mut store, &mut session, &Default::default()).unwrap();
    store
        .update_note(
            &first.note.id,
            NoteUpdate {
                content: Some("Authored replacement without markers".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let options = WorkingNoteOptions {
        mode: WorkingNoteMode::SaveCopy,
        request_id: Some("request-1".into()),
        ..Default::default()
    };
    let copy = write_working_note(&mut store, &mut session, &options).unwrap();
    assert_ne!(copy.note.id, first.note.id);
    assert!(copy
        .note
        .content
        .starts_with("Authored replacement without markers"));
    assert!(copy.note.content.contains("Original question"));
    assert_eq!(
        session.working_note_links[&first.vault_key].note_id,
        first.note.id
    );
    let retry = write_working_note(&mut store, &mut session, &options).unwrap();
    assert_eq!(copy.note.id, retry.note.id);
    assert_eq!(store.list_notes().unwrap().len(), 2);
}

#[test]
fn authored_save_roundtrip_preserves_managed_baseline_and_rejects_stale_save() {
    let (_dir, mut store, mut session) = fixture();
    let first = write_working_note(&mut store, &mut session, &Default::default()).unwrap();
    let draft = format!("{}\nMy authored conclusion", first.note.content);
    let saved = save_working_note_content(
        &mut store,
        &mut session,
        draft.clone(),
        &note_revision(&first.note),
        &first.vault_key,
    )
    .unwrap();
    assert_eq!(saved.note.content, draft);
    assert!(working_note_metadata(&store, &session).unwrap()["managed_conflict"].is_null());
    let stale = save_working_note_content(
        &mut store,
        &mut session,
        "stale draft".into(),
        &note_revision(&first.note),
        &first.vault_key,
    );
    assert!(stale.err().unwrap().contains("revision_conflict"));
    assert_eq!(store.get_note(&first.note.id).unwrap().content, draft);
    let wrong_vault = save_working_note_content(
        &mut store,
        &mut session,
        "wrong vault".into(),
        &note_revision(&saved.note),
        "another-vault",
    );
    assert!(wrong_vault.err().unwrap().contains("vault_changed"));
    session.description = Some("Fresh transcript".into());
    let refreshed = write_working_note(
        &mut store,
        &mut session,
        &WorkingNoteOptions {
            expected_revision: Some(note_revision(&saved.note)),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(refreshed.note.content.ends_with("My authored conclusion"));
    assert!(refreshed.note.content.contains("Fresh transcript"));
}

#[test]
fn authored_save_of_managed_edits_is_allowed_but_refresh_protects_them() {
    let (_dir, mut store, mut session) = fixture();
    let first = write_working_note(&mut store, &mut session, &Default::default()).unwrap();
    let draft = first
        .note
        .content
        .replace("Original question", "Manual transcript correction");
    save_working_note_content(
        &mut store,
        &mut session,
        draft.clone(),
        &note_revision(&first.note),
        &first.vault_key,
    )
    .unwrap();
    assert!(working_note_metadata(&store, &session).unwrap()["managed_conflict"].is_string());
    assert!(
        write_working_note(&mut store, &mut session, &Default::default())
            .err()
            .unwrap()
            .contains("managed_region_changed")
    );
    assert_eq!(store.get_note(&first.note.id).unwrap().content, draft);
}

#[test]
fn revision_ignores_nested_frontmatter_map_insertion_order_and_disk_reads() {
    let (_dir, mut store, mut session) = fixture();
    let first = write_working_note(&mut store, &mut session, &Default::default()).unwrap();
    let expected = note_revision(&first.note);
    for _ in 0..20 {
        assert_eq!(
            note_revision(&store.get_note(&first.note.id).unwrap()),
            expected
        );
    }
    let mut first_note = first.note.clone();
    first_note.properties.insert(
        "nested".into(),
        serde_json::from_str(r#"{"z":{"b":1,"a":2},"a":3}"#).unwrap(),
    );
    let mut second_note = first.note;
    second_note.properties.insert(
        "nested".into(),
        serde_json::from_str(r#"{"a":3,"z":{"a":2,"b":1}}"#).unwrap(),
    );
    assert_eq!(note_revision(&first_note), note_revision(&second_note));
}
