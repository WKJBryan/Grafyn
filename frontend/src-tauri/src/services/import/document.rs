use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocumentImportBatch {
    pub source_title: String,
    pub items: Vec<DocumentImportItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocumentImportItem {
    pub id: String,
    pub title: String,
    pub content: String,
    pub content_kind: String,
    pub suggested_tags: Vec<String>,
    #[serde(default)]
    pub metadata: HashMap<String, Value>,
}

/// Property that keeps a section's `text_hash` from the import, whatever is edited later.
pub(super) const SOURCE_HASH: &str = "source_hash";

/// Title for the text before the first heading or link.
const LEAD_TITLE: &str = "Opening Text";

#[derive(Debug, Clone)]
struct SectionDraft {
    title: String,
    body: String,
    source_url: Option<String>,
    level: usize,
}

impl SectionDraft {
    fn new(title: impl Into<String>, body: String, level: usize) -> Self {
        Self {
            title: title.into(),
            body,
            source_url: None,
            level,
        }
    }
}

pub fn parse_document_text(
    file_name: &str,
    extension: &str,
    content: &str,
    outline_titles: &[String],
) -> Result<DocumentImportBatch> {
    let source_title = source_title_from_file(file_name);
    let extension = extension.trim_start_matches('.').to_ascii_lowercase();
    let sections = match extension.as_str() {
        "docx" => docx_sections(content),
        "pdf" => pdf_sections(content, outline_titles),
        _ => markdown_sections(content),
    }
    .or_else(|| generic_sections(content))
    .ok_or_else(|| anyhow!("Document did not contain readable text"))?;

    Ok(build_batch(source_title, file_name, extension, sections))
}

fn source_title_from_file(file_name: &str) -> String {
    Path::new(file_name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(file_name)
        .trim()
        .to_string()
}

fn build_batch(
    source_title: String,
    file_name: &str,
    extension: String,
    mut sections: Vec<SectionDraft>,
) -> DocumentImportBatch {
    // Bare headings such as "Introduction" would link to another document's section.
    for section in &mut sections {
        section.title = format!("{} - {}", source_title, section.title);
    }
    let index_title = link_safe(&source_title);
    let mut section_titles = sections
        .iter()
        .map(|section| link_safe(&section.title))
        .collect::<Vec<_>>();
    make_titles_unique(&mut section_titles);
    let mut items = Vec::new();
    let parent_id = stable_id("document-parent", file_name, &source_title);
    let mut parent_metadata = base_metadata(file_name, &extension, "document_index");
    parent_metadata.insert(
        "section_count".to_string(),
        Value::from(section_titles.len()),
    );
    parent_metadata.insert("source_id".to_string(), Value::from(parent_id.as_str()));

    items.push(DocumentImportItem {
        id: parent_id,
        title: index_title.clone(),
        content: format_index_note(&source_title, file_name, &section_titles),
        content_kind: "document_index".to_string(),
        suggested_tags: vec![
            "import".to_string(),
            "document".to_string(),
            "evidence".to_string(),
        ],
        metadata: parent_metadata,
    });

    for (idx, (section, title)) in sections.iter().zip(&section_titles).enumerate() {
        let mut metadata = base_metadata(file_name, &extension, "document_section");
        // A repeat count moves when a section is added above, so it stays out of the stored id.
        metadata.insert(
            "source_id".to_string(),
            Value::from(section_id(file_name, &section.title)),
        );
        metadata.insert("section_index".to_string(), Value::from(idx));
        metadata.insert("section_level".to_string(), Value::from(section.level));
        if let Some(url) = section.source_url.as_ref() {
            metadata.insert("source_url".to_string(), Value::String(url.clone()));
        }

        let content = format_section_note(&index_title, &section_titles, idx, section);
        metadata.insert(SOURCE_HASH.to_string(), Value::from(text_hash(&content)));

        items.push(DocumentImportItem {
            // Sections are selected by this id, so repeated headings need different ones.
            id: section_id(file_name, title),
            title: title.clone(),
            content,
            content_kind: "document_section".to_string(),
            suggested_tags: vec![
                "import".to_string(),
                "document".to_string(),
                "evidence".to_string(),
            ],
            metadata,
        });
    }

    DocumentImportBatch {
        source_title,
        items,
    }
}

fn base_metadata(file_name: &str, extension: &str, content_kind: &str) -> HashMap<String, Value> {
    HashMap::from([
        ("source".to_string(), Value::String("document".to_string())),
        (
            "source_type".to_string(),
            Value::String("document".to_string()),
        ),
        (
            "source_file_name".to_string(),
            Value::String(file_name.to_string()),
        ),
        (
            "source_extension".to_string(),
            Value::String(extension.to_string()),
        ),
        (
            "content_kind".to_string(),
            Value::String(content_kind.to_string()),
        ),
        (
            "created_via".to_string(),
            Value::String("content_import".to_string()),
        ),
    ])
}

fn format_index_note(source_title: &str, file_name: &str, section_titles: &[String]) -> String {
    let links = section_titles
        .iter()
        .map(|title| format!("- [[{}]]", title))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "# {}\n\nImported from `{}` as section-level evidence notes.\n\n## Sections\n{}\n",
        source_title, file_name, links
    )
}

/// The first line is the original heading, which [`is_old_section_id`] reads.
fn format_section_note(
    index_title: &str,
    section_titles: &[String],
    idx: usize,
    section: &SectionDraft,
) -> String {
    let mut lines = vec![
        format!("# {}", section.title),
        String::new(),
        format!("Part of: [[{}]]", index_title),
    ];
    if idx > 0 {
        lines.push(format!("Previous: [[{}]]", section_titles[idx - 1]));
    }
    if idx + 1 < section_titles.len() {
        lines.push(format!("Next: [[{}]]", section_titles[idx + 1]));
    }
    if let Some(url) = section.source_url.as_ref() {
        lines.push(format!("Source: {}", url));
    }
    lines.push(String::new());
    lines.push("## Content".to_string());
    lines.push(section.body.trim_end().to_string());
    lines.push(String::new());
    lines.join("\n")
}

fn markdown_sections(content: &str) -> Option<Vec<SectionDraft>> {
    let mut sections = vec![SectionDraft::new(LEAD_TITLE, String::new(), 1)];
    let mut fence = None;

    for line in content.lines() {
        track_code_fence(&mut fence, line);
        match markdown_heading(line) {
            Some((level, title)) if fence.is_none() => {
                sections.push(SectionDraft::new(title, String::new(), level));
            }
            _ => {
                if let Some(section) = sections.last_mut() {
                    push_body_line(&mut section.body, line);
                }
            }
        }
    }

    if sections.len() == 1 {
        return None;
    }
    if sections[0].body.trim().is_empty() {
        sections.remove(0);
    }
    Some(sections)
}

/// Opens or closes `fence` (its marker and length) when `line` is a code fence.
fn track_code_fence(fence: &mut Option<(char, usize)>, line: &str) {
    let line = line.trim();
    let Some(marker) = line.chars().next().filter(|ch| matches!(ch, '`' | '~')) else {
        return;
    };
    let length = line.chars().take_while(|ch| *ch == marker).count();
    let rest = &line[length..];
    match *fence {
        Some((open, open_length)) => {
            if marker == open && length >= open_length && rest.is_empty() {
                *fence = None;
            }
        }
        None if length >= 3 && !rest.contains('`') => *fence = Some((marker, length)),
        None => {}
    }
}

fn docx_sections(content: &str) -> Option<Vec<SectionDraft>> {
    let lines = normalized_lines(content);
    let is_text = |idx: usize| lines.get(idx).is_some_and(|line| !is_url(line));
    // A link followed by a title and a body opens a page; any other link is a reference.
    let starts = (0..lines.len())
        .filter(|&idx| is_url(&lines[idx]) && is_text(idx + 1) && is_text(idx + 2))
        .collect::<Vec<_>>();

    let mut sections = lead_section(&lines[..*starts.first()?]);
    for (pos, &start) in starts.iter().enumerate() {
        let end = starts.get(pos + 1).copied().unwrap_or(lines.len());
        let first = &lines[start + 1];
        let (title, body_start) = if is_title_like_after_url(first) {
            (first.clone(), start + 2)
        } else {
            (first.chars().take(90).collect(), start + 1)
        };
        let mut section = SectionDraft::new(title, lines[body_start..end].join("\n"), 1);
        section.source_url = Some(lines[start].clone());
        sections.push(section);
    }
    Some(sections)
}

fn pdf_sections(content: &str, outline_titles: &[String]) -> Option<Vec<SectionDraft>> {
    let mut lines = normalized_lines(content);
    // References look like headings, so the sources tail stays one section.
    let sources = lines
        .iter()
        .rposition(|line| line.trim_end_matches(':').eq_ignore_ascii_case("sources"))
        .map(|idx| lines.split_off(idx));
    let mut headings = outline_heading_indices(&lines, outline_titles);
    if headings.is_empty() {
        headings = pdf_heading_indices(&lines);
    }

    let mut sections = lead_section(&lines[..*headings.first()?]);
    for (pos, &idx) in headings.iter().enumerate() {
        let end = headings.get(pos + 1).copied().unwrap_or(lines.len());
        let body = lines[(idx + 1)..end].join("\n");
        sections.push(SectionDraft::new(lines[idx].clone(), body, 1));
    }
    if let Some(sources) = sources {
        sections.push(SectionDraft::new("Sources", sources[1..].join("\n"), 1));
    }
    Some(sections)
}

fn outline_heading_indices(lines: &[String], outline_titles: &[String]) -> Vec<usize> {
    let outline_set = outline_titles
        .iter()
        .map(|title| title.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<HashSet<_>>();
    let mut current = None;
    lines
        .iter()
        .enumerate()
        // A page header can repeat the chapter's title on every page.
        .filter(|(_, line)| outline_set.contains(*line) && current.replace(*line) != Some(*line))
        .map(|(idx, _)| idx)
        .collect()
}

fn lead_section(lines: &[String]) -> Vec<SectionDraft> {
    if lines.is_empty() {
        Vec::new()
    } else {
        vec![SectionDraft::new(LEAD_TITLE, lines.join("\n"), 1)]
    }
}

fn generic_sections(content: &str) -> Option<Vec<SectionDraft>> {
    let body = content.trim();
    if body.is_empty() {
        None
    } else {
        Some(vec![SectionDraft::new(
            "Imported Content",
            body.to_string(),
            1,
        )])
    }
}

fn normalized_lines(content: &str) -> Vec<String> {
    content
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .collect()
}

fn markdown_heading(line: &str) -> Option<(usize, String)> {
    let trimmed = line.trim_start();
    let level = trimmed.chars().take_while(|ch| *ch == '#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let rest = &trimmed[level..];
    let title = rest.split_whitespace().collect::<Vec<_>>().join(" ");
    // "#tag" has no space after the hash and is not a heading.
    if title.is_empty() || !rest.starts_with(char::is_whitespace) {
        None
    } else {
        Some((level, title))
    }
}

fn pdf_heading_indices(lines: &[String]) -> Vec<usize> {
    let mut indices = Vec::new();
    let mut seen = HashSet::new();
    for (idx, line) in lines.iter().enumerate() {
        if seen.contains(line) {
            continue;
        }
        let Some(next) = lines.get(idx + 1) else {
            continue;
        };
        if is_pdf_heading(line, next) {
            seen.insert(line.clone());
            indices.push(idx);
        }
    }
    indices
}

fn is_pdf_heading(line: &str, next_line: &str) -> bool {
    let word_count = line.split_whitespace().count();
    if !(2..=10).contains(&word_count) {
        return false;
    }
    if line.ends_with('.') || line.ends_with(',') || line.ends_with(';') || line.contains(':') {
        return false;
    }
    if line
        .chars()
        .all(|ch| ch.is_ascii_digit() || ch.is_whitespace())
    {
        return false;
    }
    if next_line.split_whitespace().count() < 6 {
        return false;
    }
    let lower = line.to_ascii_lowercase();
    let has_known_heading_word = [
        "style",
        "values",
        "priorities",
        "evolution",
        "perspective",
        "views",
        "education",
        "work",
    ]
    .iter()
    .any(|needle| lower.contains(needle));
    has_known_heading_word || title_case_ratio(line) >= 0.58 || line.contains("(AI)")
}

fn title_case_ratio(line: &str) -> f64 {
    let words = line.split_whitespace().collect::<Vec<_>>();
    if words.is_empty() {
        return 0.0;
    }
    let title_words = words
        .iter()
        .filter(|word| {
            word.chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '(')
        })
        .count();
    title_words as f64 / words.len() as f64
}

fn is_url(line: &str) -> bool {
    line.starts_with("http://") || line.starts_with("https://")
}

fn is_title_like_after_url(line: &str) -> bool {
    let word_count = line.split_whitespace().count();
    word_count <= 25 && (title_case_ratio(line) >= 0.45 || !line.ends_with('.'))
}

fn push_body_line(body: &mut String, line: &str) {
    if !body.is_empty() {
        body.push('\n');
    }
    body.push_str(line);
}

/// Replaces the characters that would end or split a `[[title]]` link.
fn link_safe(title: &str) -> String {
    let replace = |ch| match ch {
        '[' => '(',
        ']' => ')',
        '|' => '-',
        '#' => '\u{ff03}', // looks like "#", so "C#" does not become "C"
        _ => ch,
    };
    title.chars().map(replace).collect()
}

fn make_titles_unique(titles: &mut [String]) {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for unique in titles {
        let title = unique.clone();
        // A loop, because "Notes (2)" can also be a heading of the file.
        while counts.contains_key(unique) {
            let count = counts.entry(title.clone()).or_default();
            *count += 1;
            *unique = format!("{title} ({count})");
        }
        counts.insert(unique.clone(), 1);
    }
}

/// Hash of a section note's own text. The title and links above it change with the
/// neighbours, and earlier versions collapsed whitespace.
pub(super) fn text_hash(content: &str) -> String {
    let text = content
        .lines()
        .skip_while(|line| !line.starts_with("Source: ") && *line != "## Content")
        .flat_map(str::split_whitespace)
        .collect::<Vec<_>>()
        .join(" ");
    stable_id("text", "", &text)
}

fn section_id(file_name: &str, title: &str) -> String {
    stable_id("document-section", file_name, title)
}

/// Whether an earlier version gave `old_id` to the section whose note text is `content`.
/// It hashed the position and the heading, with a count after a repeated heading.
pub(super) fn is_old_section_id(
    old_id: &str,
    position: u16,
    file_name: &str,
    content: &str,
) -> bool {
    let title = content.lines().next().unwrap_or_default();
    let prefix = format!("# {} - ", source_title_from_file(file_name));
    let heading = title.strip_prefix(&prefix).unwrap_or(title);
    let is_from = |heading: &str| section_id(file_name, &format!("{position}:{heading}")) == old_id;
    is_from(heading)
        || (2..=u32::from(position) + 1).any(|count| is_from(&format!("{heading} ({count})")))
}

fn stable_id(prefix: &str, file_name: &str, value: &str) -> String {
    let mut hasher = DefaultHasher::new();
    file_name.hash(&mut hasher);
    value.hash(&mut hasher);
    format!("{}-{:016x}", prefix, hasher.finish())
}
