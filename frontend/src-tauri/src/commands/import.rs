use crate::commands::commit_note_writes;
use crate::models::import::{
    ConversationMetadata, ImportLinkSuggestion, ImportPreview, ImportResult, ImportTableMapping,
    ImportTargetMapping, ParsedConversation, ParsedMessage,
};
use crate::models::note::{NoteCreate, NoteStatus};
use crate::services::import::file::{parse_import_file, ParsedImport};
use crate::services::import::{self, document, semantic_links};
use crate::AppState;
use chrono::Utc;
use serde_json::Value;
use tauri::State;

/// Preview content in an import file (auto-detects format).
#[tauri::command]
pub async fn preview_import(
    file_path: String,
    table_mapping: Option<ImportTableMapping>,
    _state: State<'_, AppState>,
) -> Result<ImportPreview, String> {
    let parsed = parse_import_file(&file_path, table_mapping.as_ref()).await?;
    let (platform, conversations) = match parsed {
        ParsedImport::Conversations {
            platform,
            conversations,
        } => (platform, conversations),
        ParsedImport::Document(batch) => (
            "document".to_string(),
            batch
                .items
                .iter()
                .map(document_item_to_preview)
                .collect::<Vec<_>>(),
        ),
    };

    let total = conversations.len();

    Ok(ImportPreview {
        items: conversations.clone(),
        conversations,
        platform,
        total_conversations: total,
        total_items: total,
    })
}

/// Import selected content as evidence notes.
#[tauri::command]
pub async fn apply_import(
    file_path: String,
    conversation_ids: Vec<String>,
    target_mapping: Option<ImportTargetMapping>,
    table_mapping: Option<ImportTableMapping>,
    state: State<'_, AppState>,
) -> Result<ImportResult, String> {
    match parse_import_file(&file_path, table_mapping.as_ref()).await? {
        ParsedImport::Conversations { conversations, .. } => {
            apply_conversation_import(
                conversations,
                conversation_ids,
                target_mapping,
                &file_path,
                state,
            )
            .await
        }
        ParsedImport::Document(batch) => {
            apply_document_import(batch, conversation_ids, target_mapping, &file_path, state).await
        }
    }
}

async fn apply_conversation_import(
    all_conversations: Vec<ParsedConversation>,
    conversation_ids: Vec<String>,
    target_mapping: Option<ImportTargetMapping>,
    source_path: &str,
    state: State<'_, AppState>,
) -> Result<ImportResult, String> {
    let to_import: Vec<_> = if conversation_ids.is_empty() {
        all_conversations
    } else {
        all_conversations
            .into_iter()
            .filter(|c| conversation_ids.contains(&c.id))
            .collect()
    };

    let mut note_ids = Vec::new();
    let mut errors = Vec::new();
    let mut skipped = 0;

    for conv in &to_import {
        // Format conversation as markdown
        let markdown = import::format_as_markdown(conv);

        // Build tags: platform + import + suggested tags
        let mut tags = conv.suggested_tags.clone();
        if !tags.contains(&"import".to_string()) {
            tags.push("import".to_string());
        }
        if conv.platform == "interview" && !tags.contains(&"interview".to_string()) {
            tags.push("interview".to_string());
        }
        tags.truncate(5);

        let note_create = NoteCreate {
            title: conv.title.clone(),
            content: markdown,
            relative_path: None,
            aliases: Vec::new(),
            status: NoteStatus::Evidence,
            tags,
            schema_version: crate::models::note::CURRENT_NOTE_SCHEMA_VERSION,
            migration_source: Some("import".to_string()),
            optimizer_managed: false,
            properties: {
                let mut props = std::collections::HashMap::new();
                props.insert(
                    "source".into(),
                    serde_json::Value::String(conv.platform.clone()),
                );
                props.insert(
                    "source_id".into(),
                    serde_json::Value::String(conv.id.clone()),
                );
                props.insert(
                    "created_via".into(),
                    serde_json::Value::String(if conv.platform == "interview" {
                        "interview_import".into()
                    } else {
                        "import".into()
                    }),
                );
                if conv.platform == "interview" {
                    props.insert(
                        "source_type".into(),
                        serde_json::Value::String("interview".into()),
                    );
                    props.insert(
                        "interview_id".into(),
                        serde_json::Value::String(conv.id.clone()),
                    );
                    props.insert(
                        "speaker_role".into(),
                        serde_json::Value::String("mixed".into()),
                    );
                }
                if let Some(created_at) = conv.metadata.created_at {
                    props.insert(
                        "original_created_at".into(),
                        serde_json::Value::String(created_at.to_rfc3339()),
                    );
                }
                props.insert("import_source_path".into(), serde_json::json!(source_path));
                if let Some(mapping) = &target_mapping {
                    mapping.apply(&mut props);
                }
                props
            },
        };

        // Create the note
        let created = {
            let mut store = state.knowledge_store.write().await;
            match import::create_import_note(&mut store, note_create) {
                Ok((_, false)) => {
                    skipped += 1;
                    continue;
                }
                Ok((note, true)) => note,
                Err(e) => {
                    errors.push(format!("Failed to create '{}': {}", conv.title, e));
                    skipped += 1;
                    continue;
                }
            }
        };

        note_ids.push(created.id.clone());
    }

    commit_note_writes(state.inner(), &note_ids, "import").await?;

    let imported = note_ids.len();
    let message = format!(
        "Imported {} conversation{} as evidence notes",
        imported,
        if imported == 1 { "" } else { "s" }
    );

    Ok(ImportResult {
        imported,
        skipped,
        note_ids,
        errors,
        semantic_link_suggestions: Vec::new(),
        semantic_link_error: None,
        message,
    })
}

async fn apply_document_import(
    batch: document::DocumentImportBatch,
    selected_ids: Vec<String>,
    target_mapping: Option<ImportTargetMapping>,
    source_path: &str,
    state: State<'_, AppState>,
) -> Result<ImportResult, String> {
    let to_import = if selected_ids.is_empty() {
        batch.items
    } else {
        batch
            .items
            .into_iter()
            .filter(|item| selected_ids.contains(&item.id))
            .collect::<Vec<_>>()
    };

    let mut note_ids = Vec::new();
    let mut errors = Vec::new();
    let mut skipped = 0;
    let mut imported_section_titles = Vec::new();
    let mut section_inputs = Vec::new();

    for item in &to_import {
        let mut properties = item.metadata.clone();
        properties.insert("import_source_path".into(), serde_json::json!(source_path));
        properties.insert("source_id".into(), Value::String(item.id.clone()));
        if let Some(mapping) = &target_mapping {
            mapping.apply(&mut properties);
        }

        let note_create = NoteCreate {
            title: item.title.clone(),
            content: item.content.clone(),
            relative_path: None,
            aliases: Vec::new(),
            status: NoteStatus::Evidence,
            tags: item.suggested_tags.clone(),
            schema_version: crate::models::note::CURRENT_NOTE_SCHEMA_VERSION,
            migration_source: Some("content_import".to_string()),
            optimizer_managed: false,
            properties,
        };

        let created = {
            let mut store = state.knowledge_store.write().await;
            match import::create_import_note(&mut store, note_create) {
                Ok((_, false)) => {
                    skipped += 1;
                    continue;
                }
                Ok((note, true)) => note,
                Err(e) => {
                    errors.push(format!("Failed to create '{}': {}", item.title, e));
                    skipped += 1;
                    continue;
                }
            }
        };

        if item.content_kind == "document_section" {
            imported_section_titles.push(item.title.clone());
            section_inputs.push((
                item.title.clone(),
                item.content
                    .split_once("\n## Content\n")
                    .map(|(_, body)| body)
                    .unwrap_or("")
                    .to_string(),
            ));
        }

        note_ids.push(created.id.clone());
    }

    commit_note_writes(state.inner(), &note_ids, "import").await?;

    let (semantic_link_suggestions, semantic_link_error) =
        suggest_import_links_if_available(state.inner(), section_inputs).await;

    let imported = note_ids.len();
    let section_count = imported_section_titles.len();
    let message = format!(
        "Imported {} content item{} as evidence notes ({} section note{})",
        imported,
        if imported == 1 { "" } else { "s" },
        section_count,
        if section_count == 1 { "" } else { "s" }
    );

    Ok(ImportResult {
        imported,
        skipped,
        note_ids,
        errors,
        semantic_link_suggestions,
        semantic_link_error,
        message,
    })
}

async fn suggest_import_links_if_available(
    state: &AppState,
    section_inputs: Vec<(String, String)>,
) -> (Vec<ImportLinkSuggestion>, Option<String>) {
    if section_inputs.len() < 2 {
        return (Vec::new(), None);
    }

    let base_url = {
        let settings = state.settings_service.read().await;
        settings.get().ollama_base_url.clone()
    };

    match semantic_links::suggest_semantic_links(
        &base_url,
        semantic_links::DEFAULT_IMPORT_LINK_MODEL,
        &section_inputs,
    )
    .await
    {
        Ok(response) => (
            response
                .links
                .into_iter()
                .map(|link| ImportLinkSuggestion {
                    from_title: link.from_title,
                    to_title: link.to_title,
                    reason: link.reason,
                })
                .collect(),
            None,
        ),
        Err(e) => (Vec::new(), Some(e.to_string())),
    }
}

/// Get list of supported import formats.
#[tauri::command]
pub async fn get_supported_formats() -> Vec<String> {
    vec![
        "chatgpt".to_string(),
        "claude".to_string(),
        "grok".to_string(),
        "gemini".to_string(),
        "interview_transcript".to_string(),
        "interview_docx".to_string(),
        "markdown".to_string(),
        "txt".to_string(),
        "docx".to_string(),
        "pdf".to_string(),
        "csv".to_string(),
        "xlsx".to_string(),
    ]
}

fn document_item_to_preview(item: &document::DocumentImportItem) -> ParsedConversation {
    ParsedConversation {
        id: item.id.clone(),
        title: item.title.clone(),
        platform: "document".to_string(),
        messages: vec![ParsedMessage {
            index: 0,
            role: if item.content_kind == "document_index" {
                "system".to_string()
            } else {
                "source".to_string()
            },
            content: item.content.clone(),
            timestamp: None,
            model: None,
        }],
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
    use crate::services::import::file::read_import_content;
    use std::fs::File;
    use std::io::Write;
    use zip::write::FileOptions;

    #[tokio::test]
    async fn read_import_content_extracts_docx_transcript_text() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("interview.docx");
        let file = File::create(&path).expect("docx");
        let mut zip = zip::ZipWriter::new(file);
        zip.start_file("word/document.xml", FileOptions::default())
            .expect("document.xml");
        zip.write_all(
            br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>Interviewer: How do you decide what to trust?</w:t></w:r></w:p><w:p><w:r><w:t>Expert: I need a real demo first.</w:t></w:r></w:p></w:body></w:document>"#,
        )
        .expect("xml");
        zip.finish().expect("finish docx");

        let content = read_import_content(path.to_string_lossy().as_ref())
            .await
            .expect("docx content");

        assert!(content.contains("Interviewer: How do you decide what to trust?"));
        assert!(content.contains("Expert: I need a real demo first."));
        assert_eq!(import::detect_platform(&content), Some("interview"));
    }
}
