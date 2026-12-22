//! Reads an import file and maps it to notes, for the desktop app and grafyn-mcp.

use super::document::{self, DocumentImportBatch, DocumentImportItem, SOURCE_HASH};
use crate::models::import::ParsedConversation;
use crate::models::note::{Note, NoteCreate, NoteStatus, CURRENT_NOTE_SCHEMA_VERSION};
use crate::services::knowledge_store::KnowledgeStore;
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read};
use std::path::Path;
use zip::ZipArchive;

pub enum ParsedImport {
    Conversations {
        platform: &'static str,
        conversations: Vec<ParsedConversation>,
    },
    Document(DocumentImportBatch),
}

impl ParsedImport {
    pub fn platform(&self) -> &'static str {
        match self {
            Self::Conversations { platform, .. } => platform,
            Self::Document(_) => "document",
        }
    }

    /// Maps the selected items (all of them when `selected_ids` is empty) to
    /// evidence notes. `origin` replaces the desktop app's provenance markers.
    pub fn into_notes(self, selected_ids: &[String], origin: Option<&str>) -> Vec<NoteCreate> {
        let selected = |id: &String| selected_ids.is_empty() || selected_ids.contains(id);
        match self {
            Self::Conversations { conversations, .. } => conversations
                .iter()
                .filter(|conv| selected(&conv.id))
                .map(|conv| conversation_note(conv, origin))
                .collect(),
            Self::Document(batch) => batch
                .items
                .into_iter()
                .filter(|item| selected(&item.id))
                .map(|item| document_note(item, origin))
                .collect(),
        }
    }
}

pub async fn parse_import_file(file_path: &str) -> Result<ParsedImport, String> {
    let path = Path::new(file_path);
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let bytes = tokio::fs::read(path)
        .await
        .map_err(|e| format!("Failed to read file: {e}"))?;
    let (content, outline_titles) = match extension.as_str() {
        "docx" => (extract_docx_text(&bytes)?, Vec::new()),
        "pdf" => (extract_pdf_text(&bytes)?, pdf_outline_titles(&bytes)),
        _ => (
            String::from_utf8(bytes).map_err(|e| format!("Failed to read file: {e}"))?,
            Vec::new(),
        ),
    };

    if let Some((platform, conversations)) = super::parse_content(&content) {
        if conversations.is_empty() {
            return Err(format!(
                "This {platform} export contains no conversations with messages"
            ));
        }
        return Ok(ParsedImport::Conversations {
            platform,
            conversations,
        });
    }
    if matches!(extension.as_str(), "json" | "dms") {
        return Err(
            "Could not detect conversation format. Supported: ChatGPT, Claude, Grok, Gemini"
                .to_string(),
        );
    }

    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(file_path);
    document::parse_document_text(file_name, &extension, &content, &outline_titles)
        .map(ParsedImport::Document)
        .map_err(|e| format!("Failed to parse content: {e}"))
}

/// Drops drafts the vault already holds. Returns the rest and the number dropped.
pub fn skip_already_imported(
    store: &mut KnowledgeStore,
    mut drafts: Vec<NoteCreate>,
) -> (Vec<NoteCreate>, usize) {
    // The app and grafyn-mcp write the same vault, so look at what is on disk now.
    store.refresh_cache();
    let notes = store.cached_full_notes();
    let mut stored = HashSet::new();
    let mut stored_sections: HashMap<String, Vec<&Note>> = HashMap::new();
    for note in &notes {
        stored.extend(import_key(&note.properties));
        if note.properties.contains_key("section_index") {
            let hash = text_property(&note.properties, SOURCE_HASH)
                .map_or_else(|| document::text_hash(&note.content), str::to_string);
            stored_sections.entry(hash).or_default().push(note);
        }
    }

    let total = drafts.len();
    let is_section = |draft: &NoteCreate| draft.properties.contains_key(SOURCE_HASH);
    let count_sections =
        |drafts: &[NoteCreate]| drafts.iter().filter(|draft| is_section(draft)).count();
    let sections = count_sections(&drafts);
    // Only document sections have a hash: their ids cover the file name and heading, so an
    // edited section keeps its id.
    drafts.retain(|draft| {
        let Some(hash) = text_property(&draft.properties, SOURCE_HASH) else {
            return true;
        };
        let Some(same_text) = stored_sections.get_mut(hash) else {
            return true;
        };
        let id = text_property(&draft.properties, "source_id").unwrap_or_default();
        let file_name = text_property(&draft.properties, "source_file_name").unwrap_or_default();
        let found = same_text.iter().position(|note| {
            let stored_id = text_property(&note.properties, "source_id").unwrap_or_default();
            let position = note.properties["section_index"].as_u64();
            let position = position.and_then(|position| u16::try_from(position).ok());
            stored_id == id
                || position.is_some_and(|position| {
                    document::is_old_section_id(stored_id, position, file_name, &draft.content)
                })
        });
        // Each stored note stands for one section, as headings and texts can repeat in a file.
        match found {
            Some(idx) => {
                same_text.swap_remove(idx);
                false
            }
            None => true,
        }
    });
    // The id of an index covers only the file name. A file with no known section is another file.
    // shortcut: two files with one name and one equal section share an index, and leaving out
    // every known section adds one; store the file's path or hash if that matters.
    let is_other_file = sections > 0 && count_sections(&drafts) == sections;
    drafts.retain(|draft| {
        is_section(draft)
            || is_other_file
            || import_key(&draft.properties).is_none_or(|key| !stored.contains(&key))
    });
    let skipped = total - drafts.len();
    (drafts, skipped)
}

pub fn skipped_message(count: usize) -> String {
    format!(
        "skipped {count} already imported (existing notes are not updated, even if this file is newer)"
    )
}

fn text_property<'a>(properties: &'a HashMap<String, Value>, key: &str) -> Option<&'a str> {
    properties.get(key)?.as_str()
}

fn import_key(properties: &HashMap<String, Value>) -> Option<(&str, &str)> {
    Some((
        text_property(properties, "source")?,
        text_property(properties, "source_id")?,
    ))
}

fn conversation_note(conv: &ParsedConversation, origin: Option<&str>) -> NoteCreate {
    let mut tags = conv.suggested_tags.clone();
    if !tags.contains(&"import".to_string()) {
        tags.push("import".to_string());
    }
    tags.truncate(5);

    let is_interview = conv.platform == "interview";
    let created_via = origin.unwrap_or(if is_interview {
        "interview_import"
    } else {
        "import"
    });
    let mut properties = HashMap::from([
        ("source".to_string(), Value::from(conv.platform.as_str())),
        ("source_id".to_string(), Value::from(conv.id.as_str())),
        ("created_via".to_string(), Value::from(created_via)),
    ]);
    if is_interview {
        properties.insert("source_type".into(), Value::from("interview"));
        properties.insert("interview_id".into(), Value::from(conv.id.as_str()));
        properties.insert("speaker_role".into(), Value::from("mixed"));
    }
    if let Some(created_at) = conv.metadata.created_at {
        properties.insert(
            "original_created_at".into(),
            Value::from(created_at.to_rfc3339()),
        );
    }

    evidence_note(
        conv.title.clone(),
        super::format_as_markdown(conv),
        tags,
        properties,
        origin.unwrap_or("import"),
    )
}

fn document_note(item: DocumentImportItem, origin: Option<&str>) -> NoteCreate {
    evidence_note(
        item.title,
        item.content,
        item.suggested_tags,
        item.metadata,
        origin.unwrap_or("content_import"),
    )
}

fn evidence_note(
    title: String,
    content: String,
    tags: Vec<String>,
    properties: HashMap<String, Value>,
    migration_source: &str,
) -> NoteCreate {
    NoteCreate {
        title,
        content,
        relative_path: None,
        aliases: Vec::new(),
        status: NoteStatus::Evidence,
        tags,
        schema_version: CURRENT_NOTE_SCHEMA_VERSION,
        migration_source: Some(migration_source.to_string()),
        properties,
    }
}

fn extract_pdf_text(bytes: &[u8]) -> Result<String, String> {
    let text = pdf_extract::extract_text_from_mem(bytes)
        .map_err(|e| format!("Failed to extract text from PDF: {e}"))?;
    let text = text.trim();
    if text.is_empty() {
        Err("PDF did not contain readable text".to_string())
    } else {
        Ok(text.to_string())
    }
}

fn pdf_outline_titles(bytes: &[u8]) -> Vec<String> {
    let Ok(toc) = lopdf::Document::load_mem(bytes).and_then(|pdf| pdf.get_toc()) else {
        return Vec::new();
    };
    toc.toc
        .into_iter()
        .map(|entry| entry.title.trim().to_string())
        .filter(|title| !title.is_empty())
        .collect()
}

/// The character of a `<w:sym w:char="00B1"/>`, which Word writes for Insert > Symbol.
fn symbol_char(symbol: &BytesStart) -> Option<char> {
    let code = symbol.try_get_attribute("w:char").ok()??;
    char::from_u32(u32::from_str_radix(std::str::from_utf8(&code.value).ok()?, 16).ok()?)
        // A private code has a meaning only in its own symbol font.
        .filter(|ch| !('\u{e000}'..='\u{f8ff}').contains(ch))
}

fn extract_docx_text(bytes: &[u8]) -> Result<String, String> {
    let cursor = Cursor::new(bytes);
    let mut archive =
        ZipArchive::new(cursor).map_err(|e| format!("Failed to open DOCX archive: {}", e))?;
    let mut document = archive
        .by_name("word/document.xml")
        .map_err(|e| format!("Failed to find DOCX document text: {}", e))?;
    let mut xml = String::new();
    document
        .read_to_string(&mut xml)
        .map_err(|e| format!("Failed to read DOCX document text: {}", e))?;

    let mut reader = Reader::from_str(&xml);
    reader.config_mut().trim_text(false);
    reader.config_mut().expand_empty_elements = true;
    let mut text = String::new();
    let mut in_text_run = false;

    loop {
        match reader.read_event() {
            Ok(Event::Start(event)) => match event.name().as_ref() {
                b"w:t" => in_text_run = true,
                b"w:tab" | b"w:ptab" => text.push('\t'),
                b"w:br" | b"w:cr" => text.push('\n'),
                b"w:noBreakHyphen" => text.push('\u{2011}'),
                b"w:sym" => text.extend(symbol_char(&event)),
                _ => {}
            },
            Ok(Event::Text(event)) if in_text_run => {
                let decoded = event
                    .xml_content()
                    .map_err(|e| format!("Failed to decode DOCX text: {}", e))?;
                text.push_str(&decoded);
            }
            Ok(Event::CData(event)) if in_text_run => {
                let decoded = event
                    .xml_content()
                    .map_err(|e| format!("Failed to decode DOCX text: {}", e))?;
                text.push_str(&decoded);
            }
            Ok(Event::GeneralRef(event)) if in_text_run => {
                let reference = format!("&{};", String::from_utf8_lossy(&event));
                let decoded = quick_xml::escape::unescape(&reference)
                    .map_err(|e| format!("Failed to decode DOCX text: {}", e))?;
                text.push_str(&decoded);
            }
            Ok(Event::End(event)) => match event.name().as_ref() {
                b"w:t" => in_text_run = false,
                b"w:p" if !text.ends_with('\n') => text.push('\n'),
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("Failed to parse DOCX document text: {}", e)),
            _ => {}
        }
    }

    let content = text.trim().to_string();
    if content.is_empty() {
        Err("DOCX did not contain readable text".to_string())
    } else {
        Ok(content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::io::Write;
    use zip::write::FileOptions;

    #[tokio::test]
    async fn docx_transcript_text_is_extracted() {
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

        let content =
            extract_docx_text(&std::fs::read(&path).expect("docx bytes")).expect("docx content");

        assert!(content.contains("Interviewer: How do you decide what to trust?"));
        assert!(content.contains("Expert: I need a real demo first."));
        let parsed = parse_import_file(path.to_str().unwrap()).await.unwrap();
        assert_eq!(parsed.platform(), "interview");
    }

    fn open_store() -> (tempfile::TempDir, KnowledgeStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = KnowledgeStore::new(dir.path().join("vault"), dir.path().join("data"));
        (dir, store)
    }

    /// Imports `text` as `file_name` and returns the title and body of each new note.
    async fn import(
        store: &mut KnowledgeStore,
        file_name: &str,
        text: &str,
    ) -> Vec<(String, String)> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(file_name);
        std::fs::write(&path, text).unwrap();
        let parsed = parse_import_file(path.to_str().unwrap()).await.unwrap();
        let (drafts, _) = skip_already_imported(store, parsed.into_notes(&[], None));
        let mut added = Vec::new();
        for draft in drafts {
            let note = store.create_note(draft).unwrap();
            let body = note.content.split("## Content\n").last().unwrap();
            added.push((note.title, body.trim().to_string()));
        }
        added
    }

    fn bodies(sections: &[(String, String)]) -> Vec<&str> {
        sections.iter().map(|(_, body)| body.as_str()).collect()
    }

    const LOG: &str = "# Fixed\n\nCrash.\n\n# Fixed\n\nTypos.\n";

    #[tokio::test]
    async fn repeated_headings_do_not_make_old_sections_new() {
        let (_dir, mut store) = open_store();
        assert_eq!(import(&mut store, "log.md", LOG).await.len(), 3);

        let newer = format!("# Fixed\n\nLeak.\n\n{LOG}");
        let added = import(&mut store, "log.md", &newer).await;
        assert_eq!(bodies(&added), ["Leak."]);

        // The same heading and text as an older entry is still an entry of its own.
        let newest = format!("# Fixed\n\nTypos.\n\n{newer}");
        let added = import(&mut store, "log.md", &newest).await;
        assert_eq!(bodies(&added), ["Typos."]);
        assert!(import(&mut store, "log.md", &newest).await.is_empty());
    }

    #[tokio::test]
    async fn headings_with_link_characters_are_linked_and_not_imported_twice() {
        let (_dir, mut store) = open_store();
        let text = "# [1.1.0] - 2026\n\nNew.\n\n# (1.1.0) - 2026\n\nOther.\n\n# A | B #1\n\nOld.\n";
        assert_eq!(import(&mut store, "LOG [v2].md", text).await.len(), 4);

        let notes = store.cached_full_notes();
        let titles: HashSet<&str> = notes.iter().map(|note| note.title.as_str()).collect();
        assert_eq!(titles.len(), 4, "{titles:?}");
        for note in &notes {
            assert!(!note.parsed_links.is_empty());
            for link in &note.parsed_links {
                assert!(
                    titles.contains(link.target_title.as_str()),
                    "{link:?} in {titles:?}"
                );
            }
        }
        let first = notes
            .iter()
            .find(|note| note.content.contains("\nNew."))
            .unwrap();
        assert!(first.content.starts_with("# LOG [v2] - [1.1.0] - 2026\n"));
        assert!(import(&mut store, "LOG [v2].md", text).await.is_empty());
    }

    /// Released versions put the position and the repeat count in the id.
    #[tokio::test]
    async fn repeated_headings_imported_by_an_earlier_version_still_match() {
        let (_dir, mut store) = open_store();
        for (position, title, id, body) in [
            (0, "Fixed", "document-section-08f0671c47addaff", "Crash."),
            (
                1,
                "Fixed (2)",
                "document-section-cd406a07d6506b71",
                "Typos.",
            ),
            (2, "[1.0]", "document-section-6c15ee277af9bce9", "First."),
        ] {
            let draft = serde_json::json!({
                "title": title,
                "content": format!("# {title}\n\nPart of: [[log]]\n\n## Content\n{body}\n"),
                "properties": {
                    "source": "document", "source_file_name": "log.md",
                    "source_id": id, "section_index": position,
                },
            });
            let draft = serde_json::from_value(draft).unwrap();
            store.create_note(draft).unwrap();
        }

        let newer = format!("# Fixed\n\nLeak.\n\n{LOG}\n# [1.0]\n\nFirst.\n");
        let added = import(&mut store, "log.md", &newer).await;
        assert_eq!(bodies(&added[1..]), ["Leak."]);
    }

    #[tokio::test]
    async fn sections_with_the_same_heading_can_be_selected_one_by_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("log.md");
        std::fs::write(&path, LOG).unwrap();
        let parsed = parse_import_file(path.to_str().unwrap()).await.unwrap();
        let ParsedImport::Document(batch) = &parsed else {
            panic!("log.md is a document");
        };
        let second = batch.items[2].id.clone();
        let notes = parsed.into_notes(&[second], None);
        assert_eq!(notes.len(), 1);
        assert!(notes[0].content.contains("Typos."));
    }

    #[tokio::test]
    async fn an_unrelated_file_with_the_same_name_gets_its_own_index() {
        let (_dir, mut store) = open_store();
        for (text, section) in [
            ("# Boats\n\nOars.\n", "README - Boats"),
            ("# Planes\n\nWings.\n", "README - Planes"),
        ] {
            let added = import(&mut store, "README.md", text).await;
            let titles: Vec<_> = added.iter().map(|(title, _)| title.as_str()).collect();
            assert_eq!(titles, ["README", section]);
            assert!(added[0].1.contains(&format!("[[{section}]]")));
            assert!(import(&mut store, "README.md", text).await.is_empty());
        }
    }

    #[test]
    fn docx_text_keeps_escaped_and_special_characters() {
        for (run, expected) in [
            (
                "<w:t>R&amp;D &lt; 5 &gt; 3 &quot;a&quot; &#8211; &#x20AC;9</w:t>",
                "R&D < 5 > 3 \"a\" \u{2013} \u{20ac}9",
            ),
            ("<w:t><![CDATA[a < b]]></w:t>", "a < b"),
            (
                "<w:t>a</w:t><w:tab/><w:t>b</w:t><w:ptab/><w:t>c</w:t>",
                "a\tb\tc",
            ),
            (
                "<w:t>a</w:t><w:br/><w:t>b</w:t><w:cr/><w:t>c</w:t>",
                "a\nb\nc",
            ),
            (
                "<w:t>555</w:t><w:noBreakHyphen/><w:t>1234</w:t>",
                "555\u{2011}1234",
            ),
            (
                r#"<w:t>5 </w:t><w:sym w:font="Calibri" w:char="00B1"/><w:t> 2</w:t>"#,
                "5 \u{b1} 2",
            ),
            // Symbol fonts use private codes, which show as an empty box in any other font.
            (
                r#"<w:t>Next</w:t><w:sym w:font="Wingdings" w:char="F0E0"/><w:t> step</w:t>"#,
                "Next step",
            ),
        ] {
            let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
            zip.start_file("word/document.xml", FileOptions::default())
                .unwrap();
            write!(
                zip,
                r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r>{run}</w:r></w:p></w:body></w:document>"#
            )
            .unwrap();
            let bytes = zip.finish().unwrap().into_inner();
            assert_eq!(extract_docx_text(&bytes).unwrap(), expected, "{run}");
        }
    }
}
