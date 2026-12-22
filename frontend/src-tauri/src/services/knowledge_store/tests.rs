use super::*;
use crate::models::note::NoteStatus;
use crate::services::atomic_io::assert_no_tmp_siblings;
use tempfile::tempdir;

fn write_overlay(data: &Path, note_id: &str, overlay: serde_json::Value) {
    let dir = data.join("vault_migration/overlay/notes");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{note_id}.json")), overlay.to_string()).unwrap();
}

fn write_raw(vault: &Path, file: &str, id: &str, title: &str, body: &str) {
    std::fs::write(
        vault.join(file),
        format!("---\nnote_id: {id}\ntitle: {title}\n---\n\n{body}"),
    )
    .expect("raw note write");
}

#[test]
fn duplicate_titles_resolve_to_lowest_id_regardless_of_walk_order() {
    let vault_dir = tempdir().expect("vault tempdir");
    let data_dir = tempdir().expect("data tempdir");
    // Walk order is by file name here, so the first file walked holds the highest id.
    write_raw(vault_dir.path(), "a.md", "zeta", "Meeting Notes", "one");
    write_raw(vault_dir.path(), "b.md", "alpha", "Meeting Notes", "two");
    write_raw(vault_dir.path(), "c.md", "mid", "Meeting Notes", "three");
    let store = KnowledgeStore::new(
        vault_dir.path().to_path_buf(),
        data_dir.path().to_path_buf(),
    );
    let found = store
        .find_note_by_title_case_insensitive("meeting notes")
        .expect("lookup")
        .expect("a match");
    assert_eq!(found.id, "alpha");
}

#[test]
fn refresh_rereads_only_changed_notes_and_sees_external_and_overlay_edits() {
    let vault_dir = tempdir().expect("vault tempdir");
    let data_dir = tempdir().expect("data tempdir");
    for index in 0..50 {
        write_raw(
            vault_dir.path(),
            &format!("n{index}.md"),
            &format!("n{index}"),
            &format!("Note {index}"),
            "body",
        );
    }
    let mut store = KnowledgeStore::new(
        vault_dir.path().to_path_buf(),
        data_dir.path().to_path_buf(),
    );

    NOTE_READS.with(|reads| reads.set(0));
    store
        .update_note(
            "n3",
            NoteUpdate {
                content: Some("saved".into()),
                ..Default::default()
            },
        )
        .expect("update");
    // get_note before the write, the evicted re-parse, and get_note after it.
    assert!(NOTE_READS.with(|reads| reads.get()) <= 3);

    // External edit (different length, so the stamp moves) and an overlay tag.
    write_raw(
        vault_dir.path(),
        "n7.md",
        "n7",
        "Note 7",
        "edited elsewhere",
    );
    write_overlay(
        data_dir.path(),
        "n9",
        serde_json::json!({ "tags": ["from-overlay"] }),
    );
    store.refresh_cache();
    let notes = store.cached_full_notes();
    let by_id = |id: &str| notes.iter().find(|note| note.id == id).expect("note");
    assert_eq!(by_id("n3").content.trim(), "saved");
    assert_eq!(by_id("n7").content.trim(), "edited elsewhere");
    assert!(by_id("n9").tags.contains(&"from-overlay".to_string()));
    assert_eq!(notes.len(), 50);
}

#[test]
fn note_writes_are_atomic_with_no_tmp_litter() {
    let vault_dir = tempdir().expect("vault tempdir");
    let data_dir = tempdir().expect("data tempdir");
    let mut store = KnowledgeStore::new(
        vault_dir.path().to_path_buf(),
        data_dir.path().to_path_buf(),
    );

    let note = store
        .create_note(NoteCreate {
            title: "Atomic Adoption".to_string(),
            content: "Body content survives the temp+rename write.".to_string(),
            relative_path: None,
            aliases: Vec::new(),
            status: Default::default(),
            tags: vec!["adoption".to_string()],
            schema_version: CURRENT_NOTE_SCHEMA_VERSION,
            migration_source: None,
            properties: HashMap::new(),
        })
        .expect("note should be created");

    let note_path = vault_dir.path().join(&note.relative_path);
    let persisted = std::fs::read_to_string(&note_path).expect("note file should exist");
    assert!(persisted.contains("Atomic Adoption"));
    assert!(persisted.contains("Body content survives the temp+rename write."));
    assert_no_tmp_siblings(vault_dir.path());
}

#[test]
fn validate_note_id_rejects_colon_variants() {
    assert!(
        KnowledgeStore::validate_note_id("C:foo").is_err(),
        "drive-relative id must be rejected"
    );
    assert!(
        KnowledgeStore::validate_note_id("foo:bar").is_err(),
        "alternate-data-stream id must be rejected"
    );
}

#[test]
fn validate_note_id_rejects_reserved_device_stems_case_insensitively() {
    for candidate in [
        "con",
        "CON",
        "con.md",
        "CON.backup",
        "prn",
        "PRN.md",
        "aux",
        "AUX",
        "nul",
        "NUL.md",
        "com1",
        "COM1.md",
        "com9",
        "COM9",
        "lpt1",
        "LPT1.md",
        "lpt9",
        "LPT9",
        // Windows strips trailing spaces and dots before device-name
        // resolution, so these variants still reach the device.
        "con ",
        "con .md",
        "CON. .md",
        "nul.",
        "aux . .md",
    ] {
        assert!(
            KnowledgeStore::validate_note_id(candidate).is_err(),
            "expected '{}' to be rejected as a reserved device name",
            candidate
        );
    }
}

#[test]
fn validate_note_id_accepts_normal_unicode_titles() {
    for candidate in [
        "my-note",
        "笔记-notes",
        "my.note.v2",
        "project-plan-2026",
        "console-notes",
        "company",
        // Trailing space on a non-reserved stem must stay accepted:
        // trimmed stem is "console", which is not a device name.
        "console ",
    ] {
        assert!(
            KnowledgeStore::validate_note_id(candidate).is_ok(),
            "expected '{}' to be accepted",
            candidate
        );
    }
}

#[test]
fn normalize_note_relative_path_rejects_colon_variants() {
    assert!(
        normalize_note_relative_path("C:foo").is_err(),
        "drive-relative path must be rejected"
    );
    assert!(
        normalize_note_relative_path("foo:bar.md").is_err(),
        "alternate-data-stream path must be rejected"
    );
    assert!(
        normalize_note_relative_path("sub/c:d.md").is_err(),
        "colon in a nested component must be rejected"
    );
}

#[test]
fn normalize_note_relative_path_rejects_reserved_device_components() {
    for candidate in [
        "con",
        "CON.md",
        "prn.md",
        "aux",
        "nul.md",
        "com1.md",
        "lpt9",
        "con.backup.md",
        "sub/CON/note.md",
        "sub/prn.md/note.md",
        // Trailing spaces/dots are stripped by Windows before device-name
        // resolution, so these still reach the device.
        "con .md",
        "sub/CON. .md",
        "sub/nul ./note.md",
    ] {
        assert!(
            normalize_note_relative_path(candidate).is_err(),
            "expected '{}' to be rejected",
            candidate
        );
    }
}

#[test]
fn normalize_note_relative_path_accepts_normal_unicode_paths() {
    for candidate in [
        "笔记-notes.md",
        "folder/my.note.v2.md",
        "notes/2026/plan.md",
        "console-notes.md",
        "folder/console .md",
    ] {
        assert!(
            normalize_note_relative_path(candidate).is_ok(),
            "expected '{}' to be accepted",
            candidate
        );
    }
}

#[test]
fn ensure_path_within_vault_rejects_parent_dir_escape() {
    let vault_dir = tempdir().expect("vault tempdir");
    let vault_path = vault_dir.path();
    let joined = vault_path.join(Path::new("../../outside.md"));
    assert!(
        ensure_path_within_vault(vault_path, &joined).is_err(),
        "parent-dir escape must be rejected"
    );
}

#[cfg(windows)]
#[test]
fn ensure_path_within_vault_rejects_drive_relative_escape_on_windows() {
    let vault_dir = tempdir().expect("vault tempdir");
    let vault_path = vault_dir.path();
    // On Windows, PathBuf::join replaces the base entirely when the
    // argument carries its own drive prefix (drive-relative path).
    let joined = vault_path.join("C:secret.md");
    assert!(
        ensure_path_within_vault(vault_path, &joined).is_err(),
        "drive-relative escape must be rejected"
    );
}

#[test]
fn store_rejects_hostile_note_ids_and_paths_end_to_end() {
    let vault_dir = tempdir().expect("vault tempdir");
    let data_dir = tempdir().expect("data tempdir");
    let mut store = KnowledgeStore::new(
        vault_dir.path().to_path_buf(),
        data_dir.path().to_path_buf(),
    );

    assert!(store.get_note("C:secret").is_err());
    assert!(store.get_note("con").is_err());
    assert!(store.delete_note("con").is_err());
    assert!(store
        .create_note(NoteCreate {
            title: "Hostile".to_string(),
            content: "x".to_string(),
            relative_path: Some("C:evil.md".to_string()),
            aliases: Vec::new(),
            status: Default::default(),
            tags: Vec::new(),
            schema_version: CURRENT_NOTE_SCHEMA_VERSION,
            migration_source: None,
            properties: HashMap::new(),
        })
        .is_err());
}

/// Frontmatter block with a tab character used as block-sequence indentation,
/// which yaml-rust2 rejects ("tab cannot be used as indentation"). This is not
/// well-formed YAML, so `YamlLoader::load_from_str` errors and the gray_matter
/// engine falls back to `Pod::Null`, which then fails to deserialize into
/// `NoteFrontmatter` (a non-map `Pod` is an invalid type for the struct,
/// regardless of field defaults).
const MALFORMED_FRONTMATTER_NOTE: &str = "---\ntitle: Original Title\ntags:\n\t- alpha\nstatus: canonical\n---\n\nOriginal body content.";

#[test]
fn read_note_with_malformed_yaml_frontmatter_survives_without_error() {
    let vault_dir = tempdir().expect("vault tempdir");
    let data_dir = tempdir().expect("data tempdir");

    let note_path = vault_dir.path().join("broken.md");
    std::fs::write(&note_path, MALFORMED_FRONTMATTER_NOTE).expect("note file should be written");

    let store = KnowledgeStore::new(
        vault_dir.path().to_path_buf(),
        data_dir.path().to_path_buf(),
    );

    let note = store
        .find_note_by_relative_path("broken.md")
        .expect("lookup should not error")
        .expect("malformed note should still be readable");
    assert!(
        note.content.contains("Original body content."),
        "body content should be preserved even though frontmatter failed to parse"
    );
    assert!(note.has_broken_frontmatter);
}

#[test]
fn content_only_update_preserves_original_raw_frontmatter_verbatim() {
    let vault_dir = tempdir().expect("vault tempdir");
    let data_dir = tempdir().expect("data tempdir");

    let note_path = vault_dir.path().join("broken.md");
    std::fs::write(&note_path, MALFORMED_FRONTMATTER_NOTE).expect("note file should be written");

    let mut store = KnowledgeStore::new(
        vault_dir.path().to_path_buf(),
        data_dir.path().to_path_buf(),
    );
    let note_id = store
        .find_note_by_relative_path("broken.md")
        .expect("lookup should not error")
        .expect("malformed note should still be readable")
        .id;

    store
        .update_note(
            &note_id,
            NoteUpdate {
                content: Some("Updated body content.".to_string()),
                ..Default::default()
            },
        )
        .expect("content-only update should succeed on a malformed-frontmatter note");

    let persisted = std::fs::read_to_string(&note_path).expect("note file should still exist");
    assert!(
        persisted.contains("title: Original Title\ntags:\n\t- alpha\nstatus: canonical"),
        "original raw frontmatter block should be preserved byte-for-byte:\n{persisted}"
    );
    assert!(
        persisted.contains("Updated body content."),
        "new content should be written:\n{persisted}"
    );
    assert!(
        !persisted.contains("Original body content."),
        "old content should be replaced, not appended:\n{persisted}"
    );
}

#[test]
fn a_metadata_edit_replaces_only_its_own_line_in_malformed_frontmatter() {
    let vault_dir = tempdir().expect("vault tempdir");
    let data_dir = tempdir().expect("data tempdir");

    let note_path = vault_dir.path().join("broken.md");
    std::fs::write(&note_path, MALFORMED_FRONTMATTER_NOTE).expect("note file should be written");

    let mut store = KnowledgeStore::new(
        vault_dir.path().to_path_buf(),
        data_dir.path().to_path_buf(),
    );
    let note_id = store
        .find_note_by_relative_path("broken.md")
        .expect("lookup should not error")
        .expect("malformed note should still be readable")
        .id;

    let updated = store
        .update_note(
            &note_id,
            NoteUpdate {
                status: Some(NoteStatus::Evidence),
                ..Default::default()
            },
        )
        .expect("explicit frontmatter update should succeed");

    assert_eq!(updated.status, NoteStatus::Evidence);
    assert_eq!(
        std::fs::read_to_string(&note_path).expect("note file should still exist"),
        MALFORMED_FRONTMATTER_NOTE.replace("status: canonical", "status: evidence")
    );
}

#[test]
fn well_formed_frontmatter_has_no_raw_fallback() {
    let vault_dir = tempdir().expect("vault tempdir");
    let data_dir = tempdir().expect("data tempdir");
    let mut store = KnowledgeStore::new(
        vault_dir.path().to_path_buf(),
        data_dir.path().to_path_buf(),
    );

    let note = store
        .create_note(NoteCreate {
            title: "Well Formed".to_string(),
            content: "Body.".to_string(),
            relative_path: None,
            aliases: Vec::new(),
            status: Default::default(),
            tags: Vec::new(),
            schema_version: CURRENT_NOTE_SCHEMA_VERSION,
            migration_source: None,
            properties: HashMap::new(),
        })
        .expect("note should be created");

    assert!(
        !note.has_broken_frontmatter,
        "a freshly created, well-formed note must not carry a raw fallback"
    );

    let fetched = store.get_note(&note.id).expect("note should be readable");
    assert!(
        !fetched.has_broken_frontmatter,
        "re-reading a well-formed note must not carry a raw fallback"
    );
}

/// Valid YAML frontmatter that simply omits `title:` — the norm for
/// Obsidian-style and imported vaults. This must NOT be treated as a parse
/// failure: title falls back to the H1 heading downstream, and custom fields
/// must flow into `properties` and round-trip through writes.
const TITLE_LESS_VALID_FRONTMATTER_NOTE: &str = "---\nstatus: evidence\ntags:\n  - alpha\ncustom_field: keep-me\n---\n\n# Heading Title\n\nBody text.";

#[test]
fn title_less_valid_frontmatter_parses_without_fallback_and_round_trips() {
    let vault_dir = tempdir().expect("vault tempdir");
    let data_dir = tempdir().expect("data tempdir");

    let note_path = vault_dir.path().join("no-title.md");
    std::fs::write(&note_path, TITLE_LESS_VALID_FRONTMATTER_NOTE)
        .expect("note file should be written");

    let mut store = KnowledgeStore::new(
        vault_dir.path().to_path_buf(),
        data_dir.path().to_path_buf(),
    );

    let note = store
        .find_note_by_relative_path("no-title.md")
        .expect("lookup should not error")
        .expect("title-less note should be readable");
    assert!(
        !note.has_broken_frontmatter,
        "valid frontmatter without a title must NOT be treated as a parse failure"
    );
    assert_eq!(
        note.title, "Heading Title",
        "title should fall back to the H1 heading"
    );
    assert_eq!(note.status, NoteStatus::Evidence);
    assert!(note.tags.contains(&"alpha".to_string()));
    assert_eq!(
        note.properties.get("custom_field").and_then(|v| v.as_str()),
        Some("keep-me"),
        "custom frontmatter fields should flow into properties"
    );

    // Content-only edit: custom field must survive on disk.
    store
        .update_note(
            &note.id,
            NoteUpdate {
                content: Some("# Heading Title\n\nEdited body.".to_string()),
                ..Default::default()
            },
        )
        .expect("content-only update should succeed");
    let persisted = std::fs::read_to_string(&note_path).expect("note file should still exist");
    assert!(
        persisted.contains("custom_field: keep-me"),
        "custom field should round-trip through a content edit:\n{persisted}"
    );
    assert!(persisted.contains("Edited body."));

    // Explicit frontmatter edit: custom field must STILL survive, because the
    // frontmatter deserialized successfully and custom fields live in properties.
    store
        .update_note(
            &note.id,
            NoteUpdate {
                status: Some(NoteStatus::Canonical),
                ..Default::default()
            },
        )
        .expect("explicit status update should succeed");
    let persisted = std::fs::read_to_string(&note_path).expect("note file should still exist");
    assert!(
        persisted.contains("custom_field: keep-me"),
        "custom field should round-trip through an explicit status edit:\n{persisted}"
    );
    assert!(
        persisted.contains("status: canonical"),
        "status edit should be reflected:\n{persisted}"
    );
}

fn simple_create(title: &str, content: &str) -> NoteCreate {
    NoteCreate {
        title: title.to_string(),
        content: content.to_string(),
        relative_path: None,
        aliases: Vec::new(),
        status: Default::default(),
        tags: Vec::new(),
        schema_version: CURRENT_NOTE_SCHEMA_VERSION,
        migration_source: None,
        properties: HashMap::new(),
    }
}

#[test]
fn update_relative_path_onto_another_notes_file_errors_and_leaves_it_untouched() {
    let vault_dir = tempdir().expect("vault tempdir");
    let data_dir = tempdir().expect("data tempdir");
    let mut store = KnowledgeStore::new(
        vault_dir.path().to_path_buf(),
        data_dir.path().to_path_buf(),
    );
    let a = store
        .create_note(simple_create("Alpha", "alpha body"))
        .unwrap();
    let b = store
        .create_note(simple_create("Beta", "beta body"))
        .unwrap();
    let b_path = vault_dir.path().join(&b.relative_path);
    let b_before = std::fs::read_to_string(&b_path).unwrap();

    let result = store.update_note(
        &a.id,
        NoteUpdate {
            relative_path: Some(b.relative_path.clone()),
            ..Default::default()
        },
    );

    assert!(
        result.is_err(),
        "rename onto another note's file must error"
    );
    assert_eq!(std::fs::read_to_string(&b_path).unwrap(), b_before);
    assert!(vault_dir.path().join(&a.relative_path).exists());
}

#[test]
fn update_relative_path_to_free_location_still_moves_note() {
    let vault_dir = tempdir().expect("vault tempdir");
    let data_dir = tempdir().expect("data tempdir");
    let mut store = KnowledgeStore::new(
        vault_dir.path().to_path_buf(),
        data_dir.path().to_path_buf(),
    );
    let a = store
        .create_note(simple_create("Alpha", "alpha body"))
        .unwrap();
    let moved = store
        .update_note(
            &a.id,
            NoteUpdate {
                relative_path: Some("sub/alpha-moved.md".to_string()),
                ..Default::default()
            },
        )
        .expect("move to a free path should succeed");
    assert_eq!(moved.relative_path, "sub/alpha-moved.md");
    assert!(!vault_dir.path().join(&a.relative_path).exists());
}

#[test]
fn generate_note_id_skips_ids_whose_file_exists_on_disk_but_not_in_cache() {
    let vault_dir = tempdir().expect("vault tempdir");
    let data_dir = tempdir().expect("data tempdir");
    let mut store = KnowledgeStore::new(
        vault_dir.path().to_path_buf(),
        data_dir.path().to_path_buf(),
    );
    // Simulates a note written by another process after this store's last refresh.
    std::fs::write(
        vault_dir.path().join("shared-title.md"),
        "---\nnote_id: shared-title\ntitle: Shared Title\n---\n\nother process",
    )
    .unwrap();

    let created = store
        .create_note(simple_create("Shared Title", "this process"))
        .unwrap();
    assert_ne!(created.id, "shared-title");
}

#[test]
fn wikilinks_inside_code_create_no_links() {
    let vault_dir = tempdir().expect("vault tempdir");
    let data_dir = tempdir().expect("data tempdir");
    let store = KnowledgeStore::new(
        vault_dir.path().to_path_buf(),
        data_dir.path().to_path_buf(),
    );
    let content = "See [[Real]] (supports).\n\n```md\n[[Phantom]] (supports)\n[x](ghost.md)\n```\n\nInline `[[AlsoPhantom]]` too.";

    let links = store.extract_links(content, "note.md");
    assert_eq!(
        links.len(),
        1,
        "only the prose link should parse: {links:?}"
    );
    assert_eq!(links[0].target_title, "Real");
    assert_eq!(links[0].relation, RelationType::Supports);
}

type LookupSnapshot = (
    Vec<String>,
    Vec<(String, PathBuf)>,
    Vec<(String, String)>,
    Vec<(String, String)>,
    Vec<(String, String)>,
);

/// Snapshot of every lookup, for comparing the incremental path to a full rebuild.
fn lookup_snapshot(store: &KnowledgeStore) -> LookupSnapshot {
    let sorted = |index: &HashMap<String, String>| {
        let mut entries = index.clone().into_iter().collect::<Vec<_>>();
        entries.sort();
        entries
    };
    let mut paths = store.path_index.clone().into_iter().collect::<Vec<_>>();
    paths.sort();
    (
        store
            .meta_cache
            .iter()
            .map(|meta| meta.id.clone())
            .collect(),
        paths,
        sorted(&store.title_index),
        sorted(&store.alias_index),
        sorted(&store.relative_path_index),
    )
}

#[test]
fn incremental_writes_keep_lookups_identical_to_a_full_rebuild() {
    let vault_dir = tempdir().expect("vault tempdir");
    let data_dir = tempdir().expect("data tempdir");
    let mut store = KnowledgeStore::new(
        vault_dir.path().to_path_buf(),
        data_dir.path().to_path_buf(),
    );

    let mut ids = Vec::new();
    for index in 0..12 {
        let mut create = simple_create(&format!("Shared {}", index % 4), "body");
        create.aliases = vec![format!("alias {}", index % 3)];
        ids.push(store.create_note(create).unwrap().id);
    }
    store
        .update_note(
            &ids[0],
            NoteUpdate {
                title: Some("Renamed".to_string()),
                aliases: Some(vec!["alias 9".to_string()]),
                ..Default::default()
            },
        )
        .unwrap();
    store
        .update_note(
            &ids[1],
            NoteUpdate {
                relative_path: Some("moved/elsewhere.md".to_string()),
                content: Some("changed".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
    store.delete_note(&ids[4]).unwrap();
    store.delete_note(&ids[5]).unwrap();

    let incremental = lookup_snapshot(&store);
    store.rebuild_lookups();
    assert_eq!(incremental, lookup_snapshot(&store));

    let mut fresh = KnowledgeStore::new(
        vault_dir.path().to_path_buf(),
        data_dir.path().to_path_buf(),
    );
    fresh.refresh_cache();
    assert_eq!(incremental.1.len(), lookup_snapshot(&fresh).1.len());
}

#[test]
fn a_write_does_not_reparse_other_notes() {
    let vault_dir = tempdir().expect("vault tempdir");
    let data_dir = tempdir().expect("data tempdir");
    let mut store = KnowledgeStore::new(
        vault_dir.path().to_path_buf(),
        data_dir.path().to_path_buf(),
    );
    for index in 0..20 {
        store
            .create_note(simple_create(&format!("Note {}", index), "body"))
            .unwrap();
    }
    NOTE_READS.with(|reads| reads.set(0));
    store
        .create_note(simple_create("One more", "body"))
        .unwrap();
    // One read to cache the new file, one for `get_note`'s return value.
    assert!(NOTE_READS.with(|reads| reads.get()) <= 2);
}

fn open_store(vault: &tempfile::TempDir, data: &tempfile::TempDir) -> KnowledgeStore {
    KnowledgeStore::new(vault.path().to_path_buf(), data.path().to_path_buf())
}

#[test]
fn unedited_fields_sent_by_the_editor_keep_unparsable_frontmatter() {
    let (vault, data) = (tempdir().unwrap(), tempdir().unwrap());
    let path = vault.path().join("broken.md");
    std::fs::write(&path, MALFORMED_FRONTMATTER_NOTE).unwrap();
    let mut store = open_store(&vault, &data);
    let note = store
        .find_note_by_relative_path("broken.md")
        .unwrap()
        .unwrap();

    store
        .update_note(
            &note.id,
            NoteUpdate {
                title: Some(note.title),
                status: Some(note.status),
                tags: Some(note.tags),
                content: Some("typo fixed".to_string()),
                ..Default::default()
            },
        )
        .unwrap();

    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(saved.contains("\t- alpha"), "{saved}");
    assert!(saved.contains("typo fixed"), "{saved}");
}

#[test]
fn obsidian_frontmatter_shapes_parse_and_survive_a_save() {
    let (vault, data) = (tempdir().unwrap(), tempdir().unwrap());
    let cases = [
        (
            "empty.md",
            "title: Kept Title\ntags:\naliases:\nstatus:\ncreated_at: 2020-01-05\ncustom: keep",
            "Kept Title",
            vec![],
        ),
        (
            "scalar.md",
            "title: 2024\ntags: machine learning, work\naliases: Smith, John\ncreated_at: 2020-01-05T10:30\ncustom: keep",
            "2024",
            vec!["machine", "learning", "work"],
        ),
        (
            "list.md",
            "title:\ntags:\n  - 2024\n  -\n  - work\ncreated_at: 2020-01-05 10:30:15\ncustom: keep",
            "list",
            vec!["2024", "work"],
        ),
    ];
    for (file, frontmatter, _, _) in &cases {
        std::fs::write(
            vault.path().join(file),
            format!("---\n{frontmatter}\n---\n\nbody"),
        )
        .unwrap();
    }
    let mut store = open_store(&vault, &data);
    for (file, frontmatter, title, tags) in cases {
        let note = store.find_note_by_relative_path(file).unwrap().unwrap();
        assert!(!note.has_broken_frontmatter, "{file}");
        assert_eq!(note.title, title);
        assert_eq!(note.tags, tags);
        assert!(note.created_at.to_rfc3339().starts_with("2020-01-05T"));
        assert_eq!(
            note.aliases.starts_with(&["Smith".into(), "John".into()]),
            file == "scalar.md"
        );

        store
            .update_note(
                &note.id,
                NoteUpdate {
                    title: Some(note.title),
                    status: Some(note.status),
                    tags: Some(note.tags),
                    content: Some("new body".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
        let saved = std::fs::read_to_string(vault.path().join(file)).unwrap();
        assert!(saved.contains(frontmatter), "{saved}");
    }
}

#[test]
fn an_unreadable_value_costs_only_its_own_field() {
    let (vault, data) = (tempdir().unwrap(), tempdir().unwrap());
    let cases = [
        ("version.md", "title: 2.10", true),
        ("date.md", "created_at: 01/02/2024", true),
        ("colon.md", "title: Dune: Part Two", false),
    ];
    let rest = "# mine\nrating: 5\nauthor: Bob\nstatus: evidence";
    for (file, unreadable, _) in cases {
        std::fs::write(
            vault.path().join(file),
            format!("---\n{unreadable}\n{rest}\n---\n\nbody"),
        )
        .unwrap();
    }
    let mut store = open_store(&vault, &data);
    for (file, unreadable, valid_yaml) in cases {
        let note = store.find_note_by_relative_path(file).unwrap().unwrap();
        assert_eq!(note.has_broken_frontmatter, !valid_yaml);
        assert_eq!(note.title, file.trim_end_matches(".md"));
        assert_eq!(note.status, NoteStatus::Evidence);
        assert_eq!(note.properties["author"], "Bob");

        let edited = store
            .update_note(
                &note.id,
                NoteUpdate {
                    tags: Some(vec!["film".to_string()]),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(edited.tags, ["film"]);
        let saved = std::fs::read_to_string(vault.path().join(file)).unwrap();
        assert!(
            saved.starts_with(&format!("---\n{unreadable}\n{rest}\n")),
            "{saved}"
        );
        if !valid_yaml {
            let added = saved.split_once(rest).unwrap().1;
            assert_eq!(added, "\ntags:\n- film\n---\n\nbody");
        }

        // Editing the unreadable field itself replaces it.
        let title = Some("Dune".to_string());
        let update = NoteUpdate {
            title,
            ..Default::default()
        };
        let edited = store.update_note(&note.id, update).unwrap();
        assert_eq!((edited.title.as_str(), edited.tags.len()), ("Dune", 1));
    }
}

#[test]
fn files_that_share_a_slug_are_separate_notes() {
    let (vault, data) = (tempdir().unwrap(), tempdir().unwrap());
    let files = [
        ("C.md", "about c"),
        ("C++.md", "about cpp"),
        ("\u{65e5}\u{8a18}.md", "diary"),
        ("\u{8a08}\u{756b}.md", "plan"),
    ];
    for (file, body) in files {
        std::fs::write(vault.path().join(file), body).unwrap();
    }
    let mut store = open_store(&vault, &data);
    let ids = store
        .list_notes()
        .unwrap()
        .into_iter()
        .map(|note| note.id)
        .collect::<HashSet<_>>();
    assert_eq!(ids.len(), files.len());

    let mut by_file = HashMap::new();
    for (file, body) in files {
        let note = store.find_note_by_relative_path(file).unwrap().unwrap();
        assert_eq!(note.content, body);
        assert_eq!(store.get_note(&note.id).unwrap().content, body);
        assert!(ids.contains(&note.id));
        by_file.insert(file, note.id);
    }
    assert_eq!(
        open_store(&vault, &data)
            .list_notes()
            .unwrap()
            .into_iter()
            .map(|note| note.id)
            .collect::<HashSet<_>>(),
        ids,
        "ids must not change between runs"
    );

    // The base id owns no overlay of its sibling, and each id finds its own overlay.
    for (file, id) in &by_file {
        write_overlay(data.path(), id, serde_json::json!({ "tags": [file] }));
    }
    store.refresh_cache();
    for note in store.cached_full_notes() {
        assert_eq!(note.tags, vec![note.relative_path.clone()]);
        assert_eq!(store.get_note(&note.id).unwrap().tags, note.tags);
    }

    store
        .update_note(
            &by_file["C++.md"],
            NoteUpdate {
                content: Some("edited cpp".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
    let read = |file: &str| std::fs::read_to_string(vault.path().join(file)).unwrap();
    assert!(read("C++.md").contains("edited cpp"));
    assert!(read("C++.md").contains(&format!("note_id: {}", by_file["C++.md"])));
    assert_eq!(read("C.md"), "about c");

    store.delete_note(&by_file["C.md"]).unwrap();
    assert!(!vault.path().join("C.md").exists());
    for file in ["C++.md", "\u{65e5}\u{8a18}.md", "\u{8a08}\u{756b}.md"] {
        assert!(store.get_note(&by_file[file]).is_ok(), "{file}");
    }
}

#[test]
fn links_to_the_old_title_or_the_file_stem_still_resolve() {
    let (vault, data) = (tempdir().unwrap(), tempdir().unwrap());
    write_raw(vault.path(), "2024-01-05.md", "daily", "Friday", "log");
    let mut store = open_store(&vault, &data);
    let plan = store
        .create_note(simple_create("Q3 plan: budget", "plan"))
        .unwrap();
    let source = store
        .create_note(simple_create(
            "Source",
            "[[Q3 plan: budget]] and [[2024-01-05]]",
        ))
        .unwrap();
    store
        .update_note(
            &plan.id,
            NoteUpdate {
                title: Some("Q4 forecast".to_string()),
                ..Default::default()
            },
        )
        .unwrap();

    let mut graph = crate::services::graph_index::GraphIndex::new();
    graph.build_from_notes(&store.cached_full_notes());
    for target in [plan.id.as_str(), "daily"] {
        let backlinks = graph.get_backlinks(target);
        assert_eq!(backlinks.len(), 1, "{target}");
        assert_eq!(backlinks[0].id, source.id);
    }
}

#[test]
fn a_file_deleted_behind_the_open_store_leaves_the_rest_readable() {
    let (vault, data) = (tempdir().unwrap(), tempdir().unwrap());
    write_raw(vault.path(), "a.md", "a", "A", "one");
    write_raw(vault.path(), "b.md", "b", "B", "two");
    let mut store = open_store(&vault, &data);
    std::fs::remove_file(vault.path().join("a.md")).unwrap();
    store.refresh_cache();
    assert_eq!(store.cached_full_notes().len(), 1);
}

#[test]
fn only_real_inline_tags_become_note_tags() {
    let (vault, data) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::write(
        vault.path().join("note.md"),
        "```c\n#include <stdio.h>\n```\n`#ffcc00` [Intro](#introduction) [[#Heading]] it&#x27;s #rust",
    )
    .unwrap();

    let store = open_store(&vault, &data);

    assert_eq!(store.get_note("note").unwrap().tags, vec!["rust"]);
}

#[test]
fn hub_pages_do_not_claim_the_name_index() {
    let (vault, data) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let hub_dir = vault.path().join("_grafyn/hubs/rust");
    std::fs::create_dir_all(&hub_dir).unwrap();
    let hub = "---\nnote_id: hub--rust\ntitle: 'Hub: Rust'\naliases: [Rust]\n---\n\nBody";
    std::fs::write(hub_dir.join("index.md"), hub).unwrap();
    std::fs::write(vault.path().join("index.md"), "# Start\n\nBody").unwrap();

    let store = open_store(&vault, &data);

    assert_eq!(store.get_note("hub--rust").unwrap().aliases, vec!["Rust"]);
    assert_eq!(store.get_note("index").unwrap().aliases, vec!["index"]);
}

#[test]
fn only_outside_changes_are_reported_with_the_old_and_the_new_id() {
    let vault = tempdir().unwrap();
    let data = tempdir().unwrap();
    write_raw(vault.path(), "seen.md", "seen", "Seen", "Body");
    let mut store = open_store(&vault, &data);
    store.create_note(simple_create("Own", "Body")).unwrap();
    store.refresh_cache();
    assert!(store.take_externally_changed().is_empty());

    write_raw(vault.path(), "seen.md", "renumbered", "Seen", "Body");
    store.refresh_cache();
    assert_eq!(
        store.take_externally_changed(),
        HashSet::from(["seen".to_string(), "renumbered".to_string()])
    );

    // Sorts first, but the id stays with the file that has it and the new file gets its own.
    write_raw(vault.path(), "a.md", "renumbered", "Copy", "Body");
    store.refresh_cache();
    let changed = store.take_externally_changed();
    let id_of = |path: &str| store.find_note_by_relative_path(path).unwrap().unwrap().id;
    assert_eq!(id_of("seen.md"), "renumbered");
    assert_ne!(id_of("a.md"), "renumbered");
    assert_eq!(
        changed,
        HashSet::from(["renumbered".to_string(), id_of("a.md")])
    );
}

#[test]
fn a_copied_or_added_file_does_not_take_the_id_of_an_existing_note() {
    let (vault, data) = (tempdir().unwrap(), tempdir().unwrap());
    std::fs::create_dir(vault.path().join("sub")).unwrap();
    write_raw(vault.path(), "plan.md", "plan", "Plan", "original");
    write_raw(vault.path(), "sub/harbor.md", "harbor", "Harbor", "old");
    let mut store = open_store(&vault, &data);

    std::fs::copy(
        vault.path().join("plan.md"),
        vault.path().join("plan - Copy.md"),
    )
    .unwrap();
    write_raw(vault.path(), "harbor.md", "harbor", "Harbor", "new");
    store.refresh_cache();

    let path_of = |store: &KnowledgeStore, id: &str| store.get_note(id).unwrap().relative_path;
    assert_eq!(path_of(&store, "plan"), "plan.md");
    assert_eq!(path_of(&store, "harbor"), "sub/harbor.md");
    assert_eq!(store.list_notes().unwrap().len(), 4);
    assert_eq!(path_of(&open_store(&vault, &data), "plan"), "plan.md");
}

#[test]
fn a_save_leaves_the_frontmatter_lines_it_does_not_change_as_they_are() {
    let (vault, data) = (tempdir().unwrap(), tempdir().unwrap());
    let path = vault.path().join("specs.md");
    let kept = [
        "# a comment",
        "version: 2.10 # mine",
        "zip: 01234",
        "hex: 0x1F",
        "big: 123456789012345678901",
        "dc:title: 'Quoted'",
        "tags: [rust]",
        "nested:",
        "    deep: 1.50",
    ];
    std::fs::write(
        &path,
        format!(
            "---\r\n{}\r\ntopic_hub_ids:\r\n- old-one\r\n# below a changed key\r\n- old-two\r\ngone: 1\r\n---\r\n\r\nline one\r\nline two",
            kept.join("\r\n")
        ),
    )
    .unwrap();
    let mut store = open_store(&vault, &data);
    let note = store
        .find_note_by_relative_path("specs.md")
        .unwrap()
        .unwrap();
    let mut properties = note.properties.clone();
    properties.remove("gone");
    properties.insert("topic_hub_ids".into(), serde_json::json!(["new-one"]));
    properties.insert("topic_key".into(), "rust".into());

    let saved = store
        .update_note(
            &note.id,
            NoteUpdate {
                properties: Some(properties.clone()),
                ..Default::default()
            },
        )
        .unwrap();

    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains(&kept.join("\r\n")), "{text}");
    assert!(text.ends_with("\r\n\r\nline one\r\nline two"), "{text}");
    assert_eq!(text.matches('\n').count(), text.matches("\r\n").count());
    assert!(!text.contains("gone") && !text.contains("old-"), "{text}");
    assert!(text.contains("\r\n# below a changed key\r\n"), "{text}");
    assert_eq!(saved.properties, properties);
    assert_eq!(saved.tags, ["rust"]);

    // Editing a key replaces that key only.
    let edited = store
        .update_note(
            &note.id,
            NoteUpdate {
                tags: Some(vec!["go".to_string()]),
                ..Default::default()
            },
        )
        .unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("version: 2.10 # mine\r\n"), "{text}");
    assert!(!text.contains("tags: [rust]"), "{text}");
    assert_eq!(edited.tags, ["go"]);
    assert_eq!(edited.properties, properties);
}

#[test]
fn frontmatter_that_cannot_be_edited_by_line_is_still_saved_whole() {
    let (vault, data) = (tempdir().unwrap(), tempdir().unwrap());
    // Replacing `tags` drops the anchor that `related` needs.
    std::fs::write(
        vault.path().join("anchor.md"),
        "---\ntags: &t [rust]\nrelated: *t\n---\n\nbody",
    )
    .unwrap();
    let mut store = open_store(&vault, &data);
    let note = store
        .find_note_by_relative_path("anchor.md")
        .unwrap()
        .unwrap();

    let saved = store
        .update_note(
            &note.id,
            NoteUpdate {
                tags: Some(vec!["go".to_string()]),
                ..Default::default()
            },
        )
        .unwrap();

    assert_eq!(saved.tags, ["go"]);
    assert_eq!(saved.properties["related"], serde_json::json!(["rust"]));
    assert!(!saved.has_broken_frontmatter);
}

#[test]
fn a_note_id_the_store_would_reject_is_replaced_by_the_file_name() {
    let (vault, data) = (tempdir().unwrap(), tempdir().unwrap());
    write_raw(vault.path(), "a.md", "work/a", "A", "body");
    let store = open_store(&vault, &data);
    let id = store.list_notes().unwrap().remove(0).id;
    assert_eq!(id, "a-md");
    assert_eq!(store.get_note(&id).unwrap().title, "A");
}

#[test]
fn overlays_apply_only_to_the_vault_first_opened_with_them() {
    let (first, second, data) = (tempdir().unwrap(), tempdir().unwrap(), tempdir().unwrap());
    for vault in [&first, &second] {
        std::fs::write(vault.path().join("README.md"), "body").unwrap();
    }
    write_overlay(
        data.path(),
        "readme-md",
        serde_json::json!({ "tags": ["secret-client"], "aliases": ["First"] }),
    );
    let overlay_tags = |store: &KnowledgeStore| store.get_note("readme-md").unwrap().tags;

    let mut store = open_store(&first, &data);
    assert_eq!(overlay_tags(&store), ["secret-client"]);
    store.set_vault_path(second.path().to_path_buf());
    assert!(overlay_tags(&store).is_empty());
    assert!(overlay_tags(&open_store(&second, &data)).is_empty());
    store.delete_note("readme-md").unwrap();
    store.set_vault_path(first.path().to_path_buf());
    assert_eq!(overlay_tags(&store), ["secret-client"]);
}

#[test]
fn a_save_keeps_the_bytes_of_every_field_the_update_did_not_change() {
    let (vault, data) = (tempdir().unwrap(), tempdir().unwrap());
    let path = vault.path().join("list.md");
    let before = "title: 0042\naliases: [007]\ntags: [gardening, 0815]\ncreated_at: 2024-01-02";
    let file = |frontmatter: &str| format!("---\n{frontmatter}\n---\n\nbody #inline");
    std::fs::write(&path, file(before)).unwrap();
    let mut store = open_store(&vault, &data);

    crate::services::topic_hub::sync_topic_hubs(&mut store);
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(saved.starts_with(&format!("---\n{before}\n")), "{saved}");
    assert!(saved.contains("topic_hub_ids:"), "{saved}");

    let note = store
        .find_note_by_relative_path("list.md")
        .unwrap()
        .unwrap();
    store
        .update_note(
            &note.id,
            NoteUpdate {
                title: Some(note.title),
                status: Some(note.status),
                tags: Some(note.tags),
                content: Some("edited".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(saved.starts_with(&format!("---\n{before}\n")), "{saved}");
    assert!(saved.ends_with("---\n\nedited"), "{saved}");
}

#[test]
fn links_to_the_old_file_name_resolve_after_a_move() {
    let (vault, data) = (tempdir().unwrap(), tempdir().unwrap());
    std::fs::write(
        vault.path().join("old-name.md"),
        "---\ntitle: Harbor\naliases: []\n---\n\nbody",
    )
    .unwrap();
    let mut store = open_store(&vault, &data);
    let moved = store
        .update_note(
            "old-name-md",
            NoteUpdate {
                relative_path: Some("new.md".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(
        moved.aliases.contains(&"old-name".to_string()),
        "{:?}",
        moved.aliases
    );
}

// Linux cannot keep a creation time over a save, so there the shorter path decides.
#[cfg(not(target_os = "linux"))]
#[test]
fn after_a_restart_a_shared_id_belongs_to_the_file_created_first() {
    let (vault, data) = (tempdir().unwrap(), tempdir().unwrap());
    std::fs::create_dir(vault.path().join("Projects")).unwrap();
    let original = vault.path().join("Projects/Plan.md");
    write_raw(vault.path(), "Projects/Plan.md", "plan", "Plan", "original");
    let mut store = open_store(&vault, &data);
    std::thread::sleep(std::time::Duration::from_millis(50));
    std::fs::copy(&original, vault.path().join("Plan.md")).unwrap();
    let copied = std::fs::read(vault.path().join("Plan.md")).unwrap();
    store.refresh_cache();

    let owner = |store: &KnowledgeStore| store.get_note("plan").unwrap().relative_path;
    assert_eq!(owner(&store), "Projects/Plan.md");
    assert_eq!(owner(&open_store(&vault, &data)), "Projects/Plan.md");

    // A save replaces the file on disk; that must not make it the younger one.
    store
        .update_note(
            "plan",
            NoteUpdate {
                content: Some("edited".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(owner(&open_store(&vault, &data)), "Projects/Plan.md");
    assert_eq!(std::fs::read(vault.path().join("Plan.md")).unwrap(), copied);

    // Once the user saves the copy, its own id is in the file and no longer depends on the original.
    let own_id = store
        .find_note_by_relative_path("Plan.md")
        .unwrap()
        .unwrap()
        .id;
    let edit = NoteUpdate {
        content: Some("my copy".to_string()),
        ..Default::default()
    };
    store.update_note(&own_id, edit).unwrap();
    std::fs::remove_file(&original).unwrap();
    let reopened = open_store(&vault, &data);
    assert_eq!(reopened.get_note(&own_id).unwrap().relative_path, "Plan.md");
}

#[test]
fn a_save_keeps_the_line_endings_most_lines_have() {
    let (vault, data) = (tempdir().unwrap(), tempdir().unwrap());
    let path = vault.path().join("mixed.md");
    for (lines, crlf) in [
        ("one\r\ntwo\nthree\n", false),
        ("one\ntwo\r\nthree\r\nfour\r\n", true),
    ] {
        let head = "---\ntags: [a]\nrating: 5\n---\n\n";
        let head = if crlf {
            head.replace('\n', "\r\n")
        } else {
            head.to_string()
        };
        std::fs::write(&path, head + lines).unwrap();
        let mut store = open_store(&vault, &data);
        store
            .update_note(
                "mixed-md",
                NoteUpdate {
                    properties: Some(HashMap::new()),
                    ..Default::default()
                },
            )
            .unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(
            saved.contains(if crlf { "tags: [a]\r\n" } else { "tags: [a]\n" }),
            "{saved:?}"
        );
        assert_eq!(saved.contains("three\r\n"), crlf, "{saved:?}");
    }
}

#[test]
fn a_byte_order_mark_is_ignored_when_reading_and_kept_when_writing() {
    let (vault, data) = (tempdir().unwrap(), tempdir().unwrap());
    let path = vault.path().join("bom.md");
    std::fs::write(
        &path,
        "\u{feff}---\ntitle: My Note\ntags: [one]\n---\n\nBody",
    )
    .unwrap();
    let mut store = open_store(&vault, &data);
    let note = store.get_note("bom-md").unwrap();
    assert_eq!(
        (note.title.as_str(), note.content.as_str()),
        ("My Note", "Body")
    );
    assert_eq!(note.tags, ["one"]);

    store
        .update_note(
            "bom-md",
            NoteUpdate {
                content: Some("Edited".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(
        saved.starts_with("\u{feff}---\ntitle: My Note\ntags: [one]\n"),
        "{saved:?}"
    );
    assert_eq!(saved.matches("---").count(), 2, "{saved:?}");
    assert_eq!(saved.matches('\u{feff}').count(), 1, "{saved:?}");
}

#[test]
fn a_save_loses_nothing_from_unusual_but_valid_frontmatter() {
    let body = "My text.\n\n---\n\nAfter the rule.\n";
    for (block, expected_tags) in [
        // YAML may close a document with `...`; the next `---` is then a rule in the text.
        ("---\ntitle: T\ntags: [a]\nzip: 0012\n...\n\n", vec!["a"]),
        (
            "---\n  title: T\n  tags: [a]\n  zip: 0012\n---\n\n",
            vec!["a"],
        ),
        // Written without quotes, this text would be read back as a number that is none.
        (
            "---\n# mine\ntitle: T\ntags: [\"NaN\"]\nzip: 0012\n---\n\n",
            vec!["NaN"],
        ),
    ] {
        for edit in [
            NoteUpdate {
                tags: Some(vec!["NaN".to_string(), "b".to_string()]),
                ..Default::default()
            },
            NoteUpdate {
                title: Some("New".to_string()),
                ..Default::default()
            },
            NoteUpdate {
                properties: Some(HashMap::from([("topic_key".to_string(), json!("a"))])),
                ..Default::default()
            },
        ] {
            let (vault, data) = (tempdir().unwrap(), tempdir().unwrap());
            let path = vault.path().join("T.md");
            std::fs::write(&path, format!("{block}{body}")).unwrap();
            let mut store = open_store(&vault, &data);
            let id = store.list_notes().unwrap()[0].id.clone();
            let note = store.get_note(&id).unwrap();
            assert_eq!(note.tags, expected_tags, "{block}");
            assert_eq!(note.content.trim_end(), body.trim_end(), "{block}");

            store.update_note(&id, edit.clone()).unwrap();

            let saved = std::fs::read_to_string(&path).unwrap();
            for part in ["My text.", "After the rule."] {
                assert!(saved.contains(part), "{part} is gone:\n{saved}");
            }
            if edit.properties.is_none() {
                assert!(saved.contains("zip: 0012"), "{saved}");
            }
            assert_eq!(
                saved.contains("# mine"),
                block.contains("# mine"),
                "{saved}"
            );
            let expected = edit.tags.clone().unwrap_or_else(|| note.tags.clone());
            let reread = open_store(&vault, &data).get_note(&id).unwrap();
            assert_eq!(reread.tags, expected, "{saved}");
            assert_eq!(reread.content.trim_end(), body.trim_end());
        }
    }
}

#[test]
fn only_a_usable_id_of_another_note_is_replaced_in_a_file() {
    let (vault, data) = (tempdir().unwrap(), tempdir().unwrap());
    let edit = |content: &str| NoteUpdate {
        content: Some(content.to_string()),
        ..Default::default()
    };
    // Another tool's id: Grafyn cannot use it and leaves it alone.
    let foreign = vault.path().join("Paper.md");
    std::fs::write(&foreign, "---\nnote_id: \"zotero:ABC/12\"\n---\n\ntext\n").unwrap();
    // A number is an id too, so its copy needs an id of its own.
    let original = vault.path().join("Log.md");
    std::fs::write(&original, "---\nnote_id: 42\n---\n\ntext\n").unwrap();
    let mut store = open_store(&vault, &data);
    std::fs::copy(&original, vault.path().join("Copy of log.md")).unwrap();
    store.refresh_cache();
    let mut id_of = |path: &str| {
        let id = store.find_note_by_relative_path(path).unwrap().unwrap().id;
        store.update_note(&id, edit("edited")).unwrap();
        (
            id,
            std::fs::read_to_string(vault.path().join(path)).unwrap(),
        )
    };

    assert!(id_of("Paper.md").1.contains("note_id: \"zotero:ABC/12\""));
    let (id, saved) = id_of("Log.md");
    assert!(id == "42" && saved.contains("note_id: 42\n"), "{saved}");
    let (id, saved) = id_of("Copy of log.md");
    assert!(
        id != "42" && saved.contains(&format!("note_id: {id}\n")),
        "{saved}"
    );
}

#[test]
fn an_edit_removes_no_line_that_cannot_belong_to_the_edited_key() {
    for (file, kept) in [
        // The closing line is missing, so text of the note counts as frontmatter.
        (
            "---\ntitle: T\ntags: [a]\n\nMy text.\n\n...\n\nmore\n",
            &["My text.", "more"][..],
        ),
        (
            "---\ntitle: T\ntags: [a]\n\nMy text.\n\n---\n\nmore\n",
            &["My text.", "more"],
        ),
        (
            "---\ntitle: T\ntags: [a]\n\n- one\n- two\n\n---\n\nmore\n",
            &["- one", "- two", "more"],
        ),
        (
            "---\n  title: T\n  tags: [a]\n  zip: 0012\nMy text.\n\n---\n\nmore\n",
            &["zip: 0012", "My text.", "more"],
        ),
        // YAML allows no tab here, so the whole block is invalid.
        ("---\ntags: [a]\ntv:\tx\n---\n\nmore\n", &["tv:\tx", "more"]),
    ] {
        for edit in ["title", "tags"] {
            let (vault, data) = (tempdir().unwrap(), tempdir().unwrap());
            let path = vault.path().join("T.md");
            std::fs::write(&path, file).unwrap();
            let mut store = open_store(&vault, &data);
            let id = store.list_notes().unwrap()[0].id.clone();
            let update = NoteUpdate {
                title: (edit == "title").then(|| "New".to_string()),
                tags: (edit == "tags").then(|| vec!["new".to_string()]),
                ..Default::default()
            };
            store.update_note(&id, update).unwrap();

            let saved = std::fs::read_to_string(&path).unwrap();
            for part in kept {
                assert!(saved.contains(part), "{edit}: {part} is gone:\n{saved}");
            }
            let note = open_store(&vault, &data).get_note(&id).unwrap();
            assert!(note.title == "New" || note.tags.contains(&"new".to_string()));
        }
    }
}

#[test]
fn text_after_a_leading_rule_is_no_frontmatter() {
    let (vault, data) = (tempdir().unwrap(), tempdir().unwrap());
    let text = "---\nIt was late\n...\nand nobody came.\n";
    std::fs::write(vault.path().join("Poem.md"), text).unwrap();
    let note = open_store(&vault, &data).get_note("poem-md").unwrap();
    assert!(note.content.contains("It was late") && note.content.contains("nobody"));
}

#[test]
fn only_an_indent_that_all_keys_share_is_removed() {
    for (block, kept) in [
        (
            "  # mine\ntitle: T\ntags: [a]\nnest:\n  a: 1\n  b: [x, y]\n",
            &["nest:\n  a: 1\n  b: [x, y]\n"][..],
        ),
        (
            "  title: T\ntags: [a]\ndesc: |\n  one\n  ---\n  key: value\n",
            &["desc: |\n  one\n  ---\n  key: value\n"],
        ),
        (
            "# mine\n  title: T\n  tags: [a]\n  zip: 0012\n",
            &["# mine\n", "zip: 0012\n"],
        ),
    ] {
        let (vault, data) = (tempdir().unwrap(), tempdir().unwrap());
        let path = vault.path().join("T.md");
        std::fs::write(&path, format!("---\n{block}---\n\ntext\n")).unwrap();
        let mut store = open_store(&vault, &data);
        let id = store.list_notes().unwrap()[0].id.clone();
        let mut properties = store.get_note(&id).unwrap().properties;
        properties.insert("topic_key".to_string(), json!("a"));
        for edit in [
            NoteUpdate {
                properties: Some(properties),
                ..Default::default()
            },
            NoteUpdate {
                title: Some("New".to_string()),
                ..Default::default()
            },
        ] {
            store.update_note(&id, edit).unwrap();
            let saved = std::fs::read_to_string(&path).unwrap();
            for part in kept {
                assert!(saved.contains(part), "{part} is gone:\n{saved}");
            }
            assert_eq!(store.get_note(&id).unwrap().tags, ["a"], "{saved}");
        }
    }
}

#[test]
fn an_edit_of_other_fields_keeps_the_line_breaks_at_the_end_of_the_note() {
    let vault = tempdir().unwrap();
    let data = tempdir().unwrap();
    write_raw(vault.path(), "A.md", "a", "A", "Body\n\n");
    let mut store = KnowledgeStore::new(vault.path().to_path_buf(), data.path().to_path_buf());

    for tag in ["one", "two"] {
        let update = NoteUpdate {
            tags: Some(vec![tag.to_string()]),
            ..NoteUpdate::default()
        };
        store.update_note("a", update).unwrap();
        let text = std::fs::read_to_string(vault.path().join("A.md")).unwrap();
        assert!(text.ends_with("---\n\nBody\n\n"), "{text:?}");
    }
}

#[test]
fn the_versions_folder_stays_with_the_note_and_no_other_note_gets_it() {
    let [vault, moved, other, data] = std::array::from_fn(|_| tempdir().unwrap());
    let open = |vault: &Path| KnowledgeStore::new(vault.to_path_buf(), data.path().to_path_buf());
    let dir = |store: &KnowledgeStore, id: &str| store.versions_dir(&store.get_note(id).unwrap());
    let path = vault.path().join("A.md");
    // It has no created_at of its own until the app writes to it.
    write_raw(vault.path(), "A.md", "a", "A", "Body");
    let mut store = open(vault.path());
    let expected = dir(&store, "a");

    let tagged = NoteUpdate {
        tags: Some(vec!["mine".to_string()]),
        ..NoteUpdate::default()
    };
    store.update_note("a", tagged).unwrap();
    assert_eq!(dir(&store, "a"), expected, "after a save in the app");

    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, format!("{text}\nMore\n")).unwrap();
    store.refresh_cache();
    assert_eq!(dir(&store, "a"), expected, "after an edit outside the app");

    std::fs::copy(&path, moved.path().join("A.md")).unwrap();
    assert_eq!(dir(&open(moved.path()), "a"), expected, "in a moved vault");

    std::fs::copy(&path, vault.path().join("A copy.md")).unwrap();
    store.refresh_cache();
    let notes = store.list_notes().unwrap();
    let copy = notes.iter().find(|note| note.id != "a").unwrap();
    assert_eq!(dir(&store, "a"), expected, "after the file was copied");
    assert_ne!(dir(&store, &copy.id), expected, "of the copy");

    let same_id = "---\nnote_id: a\ncreated_at: 2020-01-01T00:00:00Z\n---\n\nBody";
    std::fs::write(other.path().join("A.md"), same_id).unwrap();
    assert_ne!(dir(&open(other.path()), "a"), expected, "in another vault");
}

#[test]
fn a_damaged_note_can_still_be_deleted_with_its_versions() {
    let (vault, data) = (tempdir().unwrap(), tempdir().unwrap());
    write_raw(vault.path(), "A.md", "a", "A", "Body");
    let mut store = open_store(&vault, &data);
    let versions = store.versions_dir(&store.get_note("a").unwrap());
    let version = note_versions::save(&versions, Utc::now(), "secret").unwrap();
    let path = vault.path().join("A.md");
    std::fs::write(&path, [0xff, 0xfe, 0x00]).unwrap();

    store.delete_note("a").unwrap();

    assert!(!path.exists());
    assert!(!version.exists());
}

#[test]
fn a_note_of_one_character_keeps_it_when_a_tag_is_added() {
    let (vault, data) = (tempdir().unwrap(), tempdir().unwrap());
    let path = vault.path().join("Mood.md");
    std::fs::write(&path, "嗨").unwrap();
    let mut store = open_store(&vault, &data);
    let id = store.list_notes().unwrap()[0].id.clone();

    let tagged = NoteUpdate {
        tags: Some(vec!["a".to_string()]),
        ..NoteUpdate::default()
    };
    store.update_note(&id, tagged).unwrap();

    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.ends_with("---\n\n嗨"), "{text}");
}
