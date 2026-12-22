use crate::commands::commit_note_writes;
use crate::models::import::{
    ConversationMetadata, ImportPreview, ImportResult, ParsedConversation,
};
use crate::services::import::{
    document,
    plan::{self, ParsedImport},
};
use crate::AppState;
use chrono::Utc;
use tauri::State;

/// Preview content in an import file (auto-detects format).
#[tauri::command]
pub async fn preview_import(
    file_path: String,
    _state: State<'_, AppState>,
) -> Result<ImportPreview, String> {
    Ok(preview(plan::parse_import_file(&file_path).await?))
}

/// Lists the items without their text, which can be hundreds of megabytes.
fn preview(parsed: ParsedImport) -> ImportPreview {
    let platform = parsed.platform().to_string();
    let items: Vec<_> = match parsed {
        ParsedImport::Conversations { conversations, .. } => conversations
            .into_iter()
            .map(|conv| ParsedConversation {
                messages: Vec::new(),
                ..conv
            })
            .collect(),
        ParsedImport::Document(batch) => batch.items.iter().map(document_item_to_preview).collect(),
    };
    ImportPreview {
        platform,
        total_items: items.len(),
        items,
    }
}

/// Import selected content as evidence notes.
#[tauri::command]
pub async fn apply_import(
    file_path: String,
    conversation_ids: Vec<String>,
    state: State<'_, AppState>,
) -> Result<ImportResult, String> {
    import_file(state.inner(), &file_path, &conversation_ids).await
}

async fn import_file(
    state: &AppState,
    file_path: &str,
    conversation_ids: &[String],
) -> Result<ImportResult, String> {
    let parsed = plan::parse_import_file(file_path).await?;
    let is_document = matches!(parsed, ParsedImport::Document(_));
    let drafts = parsed.into_notes(conversation_ids, None);
    let (drafts, already_imported) =
        plan::skip_already_imported(&mut *state.knowledge_store.write().await, drafts);

    let mut note_ids = Vec::new();
    let mut errors = Vec::new();
    let mut sections = 0;

    for draft in drafts {
        let title = draft.title.clone();
        let created = state.knowledge_store.write().await.create_note(draft);
        match created {
            Ok(note) => {
                if note
                    .properties
                    .get("content_kind")
                    .is_some_and(|kind| kind == "document_section")
                {
                    sections += 1;
                }
                note_ids.push(note.id);
            }
            Err(e) => errors.push(format!("Failed to create '{}': {}", title, e)),
        }
    }
    let skipped = already_imported + errors.len();

    commit_note_writes(state, &note_ids, "import").await;

    let imported = note_ids.len();
    let plural = |count: usize| if count == 1 { "" } else { "s" };
    let mut message = if is_document {
        format!(
            "Imported {} content item{} as evidence notes ({} section note{})",
            imported,
            plural(imported),
            sections,
            plural(sections)
        )
    } else {
        format!(
            "Imported {} conversation{} as evidence notes",
            imported,
            plural(imported)
        )
    };
    if already_imported > 0 {
        message = format!("{}; {}", message, plan::skipped_message(already_imported));
    }

    Ok(ImportResult {
        imported,
        skipped,
        note_ids,
        errors,
        message,
    })
}

fn document_item_to_preview(item: &document::DocumentImportItem) -> ParsedConversation {
    ParsedConversation {
        id: item.id.clone(),
        title: item.title.clone(),
        platform: "document".to_string(),
        messages: Vec::new(),
        metadata: ConversationMetadata {
            platform: "document".to_string(),
            created_at: Some(Utc::now()),
            updated_at: None,
            message_count: 1,
            model_info: vec![item.content_kind.clone()],
        },
        suggested_tags: item.suggested_tags.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::commit_note_write_tests::build_test_state;

    #[tokio::test]
    async fn importing_a_file_twice_writes_its_notes_once() {
        let (state, _vault, _data) = build_test_state();
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("guide.md");
        std::fs::write(&path, "# Dock\n\nThe dock is wooden.\n").expect("import file");
        let path = path.to_str().unwrap();

        let first = import_file(&state, path, &[]).await.unwrap();
        assert_eq!((first.imported, first.skipped), (2, 0), "{}", first.message);
        let second = import_file(&state, path, &[]).await.unwrap();
        assert_eq!((second.imported, second.skipped), (0, 2));
        assert!(second.message.contains("2 already imported"));
    }

    #[tokio::test]
    async fn preview_carries_counts_but_no_message_text() {
        let dir = tempfile::tempdir().expect("tempdir");
        for (name, content, count) in [
            (
                "claude.json",
                r#"[{"uuid":"a","name":"Dock","chat_messages":[
                    {"sender":"human","text":"secret question"},
                    {"sender":"assistant","text":"secret answer"}]}]"#,
                2,
            ),
            ("guide.md", "# Dock\n\nsecret body\n", 1),
        ] {
            let path = dir.path().join(name);
            std::fs::write(&path, content).expect("import file");
            let parsed = plan::parse_import_file(path.to_str().unwrap())
                .await
                .expect("file should parse");

            let payload = serde_json::to_value(preview(parsed)).unwrap();
            assert!(!payload.to_string().contains("secret"), "{payload}");
            assert_eq!(payload["items"][0]["metadata"]["message_count"], count);
        }
    }
}
