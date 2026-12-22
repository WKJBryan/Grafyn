use crate::commands::commit_note_writes;
use crate::models::note::{DistillResponse, Note, NoteCreate, NoteStatus, NoteUpdate};
use crate::services::canvas_block;
use crate::services::texttiling::{self, TextTilingConfig};
use crate::services::yake;
use crate::AppState;
use chrono::NaiveDateTime;
use lazy_static::lazy_static;
use regex::Regex;
use std::collections::HashMap;
use std::ops::Range;
use tauri::State;

lazy_static! {
    /// Whitespace run for tag normalization (collapse multiple spaces → single hyphen)
    static ref WHITESPACE_RUN: Regex = Regex::new(r"\s+").unwrap();
}

// ── Tag utilities ──────────────────────────────────────────────────────────

/// Normalize a single tag: lowercase, strip leading #, collapse whitespace→hyphens, strip edge hyphens
fn normalize_tag(tag: &str) -> String {
    let result = tag.trim_start_matches('#').to_lowercase();
    let result = result.trim();
    let result = WHITESPACE_RUN.replace_all(result, "-");
    result.trim_matches('-').to_string()
}

/// Normalize and deduplicate a list of tags
fn normalize_all_tags(tags: &[String]) -> Vec<String> {
    let mut set: std::collections::HashSet<String> =
        tags.iter().map(|t| normalize_tag(t)).collect();
    // Remove empty strings
    set.remove("");
    let mut sorted: Vec<String> = set.into_iter().collect();
    sorted.sort();
    sorted
}

/// Parse inline #tags from markdown, ignoring code blocks and headings
fn parse_inline_tags(content: &str) -> Vec<String> {
    normalize_all_tags(&crate::services::knowledge_store::extract_inline_hashtags(
        content,
    ))
}

/// Suggest a hub title from tags, preferring the tag most relevant to the section title.
///
/// Priority: tag whose hyphen-split words appear most often in the title wins.
/// Ties broken by tag length (longer = more specific). Falls back to first significant tag.
fn suggest_hub(title: &str, tags: &[String]) -> Option<String> {
    let title_lower = title.to_lowercase();

    let significant_tags: Vec<&String> = tags
        .iter()
        .filter(|t| *t != "grafyn" && *t != "draft")
        .filter(|t| crate::services::topic_hub::suggest_topic_hub_title(t).is_some())
        .collect();

    if significant_tags.is_empty() {
        return None;
    }

    // Score each tag by how many of its words appear in the title
    let best = significant_tags
        .iter()
        .map(|tag| {
            let word_matches = tag
                .split('-')
                .filter(|w| !w.is_empty() && title_lower.contains(*w))
                .count();
            (tag, word_matches, tag.len())
        })
        .max_by(|a, b| a.1.cmp(&b.1).then_with(|| a.2.cmp(&b.2)))
        .map(|(tag, _, _)| *tag);

    let chosen = best.unwrap_or(significant_tags[0]);

    crate::services::topic_hub::suggest_topic_hub_title(chosen)
}

// ── Candidate extraction (rules-based) ─────────────────────────────────────

struct AtomicCandidate {
    heading: String,
    title: String,
    summary: Vec<String>,
    recommended_tags: Vec<String>,
    suggested_hub: Option<String>,
}

const EXTRACTED_HEADER: &str = "## Extracted Atomic Notes";

/// Property of an atomic note that holds the id of its container.
const DISTILLED_FROM: &str = "distilled_from";

/// META_SECTIONS that should be skipped during extraction
const META_SECTIONS: &[&str] = &["metadata", "extracted atomic notes", "sources", "updates"];

/// Up to 5 bullet points from a section body, or its opening text when it has none
fn extract_summary(body: &str) -> Vec<String> {
    let bullets: Vec<String> = body
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            trimmed
                .strip_prefix("- ")
                .or_else(|| trimmed.strip_prefix("* "))
                .map(str::to_string)
        })
        .take(5)
        .collect();
    if !bullets.is_empty() {
        return bullets;
    }
    let opening: String = body.chars().take(200).collect();
    vec![if opening.len() < body.len() {
        format!("{}...", opening)
    } else {
        opening
    }]
}

/// Build inherited container tags (excluding meta tags)
fn inherited_tags(container_tags: &[String]) -> Vec<String> {
    container_tags
        .iter()
        .filter(|t| !["chat", "canvas-export", "evidence"].contains(&t.as_str()))
        .cloned()
        .collect()
}

/// Merge section tags with inherited tags, sort, and limit to 5
fn merge_and_limit_tags(section_tags: Vec<String>, inherited: &[String]) -> Vec<String> {
    let mut all_tags: std::collections::HashSet<String> = section_tags.into_iter().collect();
    all_tags.extend(inherited.iter().cloned());
    let mut tags: Vec<String> = all_tags.into_iter().collect();
    tags.sort();
    tags.truncate(5);
    tags
}

/// Build a candidate titled with the bare heading; `extract_candidates_algorithm` adds the container.
fn build_candidate(heading: &str, body: &str, inherited: &[String]) -> AtomicCandidate {
    let mut section_tags = parse_inline_tags(body);
    section_tags.extend(yake::extract_tags(body, 3));
    let recommended_tags = merge_and_limit_tags(section_tags, inherited);
    AtomicCandidate {
        heading: heading.to_string(),
        title: heading.to_string(),
        summary: extract_summary(body),
        suggested_hub: suggest_hub(heading, &recommended_tags),
        recommended_tags,
    }
}

/// Extract atomic candidates by splitting on H2 headings (rules-based).
///
/// When an H2 section contains H3 sub-headings (e.g. `## Conversation History`
/// with `### Message N` children), each H3 becomes a candidate of its own, and
/// so does the text between the H2 and the first H3. This handles imported
/// conversation container notes which pack all content under a single H2.
fn extract_candidates_rules(content: &str, container_tags: &[String]) -> Vec<AtomicCandidate> {
    let mut candidates = Vec::new();
    let inherited = inherited_tags(container_tags);

    // The added newline lets a heading on the first line match; text before the first H2 is skipped
    for section in format!("\n{}", content).split("\n## ").skip(1) {
        let (title, body) = section.split_once('\n').unwrap_or((section, ""));

        // Skip meta sections
        if META_SECTIONS.contains(&title.trim().to_lowercase().as_str()) {
            continue;
        }

        let body = format!("\n{}", body);
        let mut parts = body.split("\n### ");
        let lead = (title, parts.next().unwrap_or_default());
        let children = parts.map(|part| part.split_once('\n').unwrap_or((part, "")));
        for (heading, text) in std::iter::once(lead).chain(children) {
            let text = text.trim();
            // Skip if too short
            if text.len() >= 50 {
                candidates.push(build_candidate(heading.trim(), text, &inherited));
            }
        }
    }

    candidates
}

// ── TextTile extraction ──────────────────────────────────────────────────

/// Extract atomic candidates using TextTiling segmentation + YAKE keyphrases.
///
/// Splits the note content at detected topic boundaries, then uses YAKE to
/// generate titles and tags for each segment.
fn extract_candidates_texttile(content: &str, container_tags: &[String]) -> Vec<AtomicCandidate> {
    let config = TextTilingConfig::default();
    let segments = texttiling::segment(content, &config);
    let inherited = inherited_tags(container_tags);

    segments
        .into_iter()
        .filter(|seg| seg.content.split_whitespace().count() >= 30)
        .map(|seg| {
            build_candidate(
                &yake::generate_title(&seg.content),
                &seg.content,
                &inherited,
            )
        })
        .collect()
}

/// Algorithm extraction: heading heuristic (≥2 H2 → rules splitting, else TextTiling).
fn extract_candidates_algorithm(
    container_title: &str,
    content: &str,
    tags: &[String],
) -> Vec<AtomicCandidate> {
    let h2_count = content.matches("\n## ").count();
    let mut candidates = if h2_count >= 2 {
        extract_candidates_rules(content, tags)
    } else {
        extract_candidates_texttile(content, tags)
    };

    // Duplicates are found by title, and headings such as "Summary" repeat across and within notes
    let mut seen: HashMap<String, usize> = HashMap::new();
    for candidate in &mut candidates {
        candidate.title = format!("Atomic: {} - {}", container_title, candidate.title);
        let count = seen.entry(candidate.title.to_lowercase()).or_default();
        *count += 1;
        if *count > 1 {
            candidate.title = format!("{} ({})", candidate.title, count);
        }
    }
    candidates
}

/// Byte range of the list of a container's atomic notes, heading included. It ends at the
/// first line `distill` did not write, because a new run replaces the whole range.
fn extracted_section(content: &str) -> Option<Range<usize>> {
    let start = content.find(EXTRACTED_HEADER)?;
    let mut pos = start + EXTRACTED_HEADER.len();
    let mut end = pos;
    for line in content[pos..].split_inclusive('\n') {
        pos += line.len();
        if line.starts_with("- [[") || line.starts_with("*Last distilled: ") {
            end = pos;
        } else if !line.trim().is_empty() {
            break;
        }
    }
    Some(start..end)
}

// ── Deduplication ─────────────────────────────────────────────────────────

/// Find this container's atomic note with the same title, ignoring case and the "Atomic: " prefix.
/// Full-text search cannot do this: its query syntax rejects titles such as "Message 2: User".
/// `extracted` is the container's list of atomic notes.
fn find_duplicate<'a>(
    candidate: &AtomicCandidate,
    container_id: &str,
    extracted: &str,
    existing: &'a [Note],
) -> Option<&'a Note> {
    let core = |title: &str| {
        title
            .to_lowercase()
            .trim_start_matches("atomic: ")
            .to_string()
    };
    let wanted = core(&candidate.title);
    let old = core(&candidate.heading);
    let lists = |target: &str| extracted.contains(&format!("- [[{target}]]"));
    existing.iter().find(|note| {
        let title = core(&note.title);
        match note.properties.get(DISTILLED_FROM) {
            Some(container) => title == wanted && container == container_id,
            // Earlier versions stored no container. The first ones titled atomic notes by
            // heading alone and listed them by id.
            None => {
                (title == wanted && lists(&note.title))
                    || ((title == wanted || title == old) && lists(&note.id))
            }
        }
    })
}

// ── Hub policy ────────────────────────────────────────────────────────────

/// Hub title for each candidate, or None. Only a tag that 3 or more candidates share gives a hub.
fn apply_hub_policy(candidates: &[AtomicCandidate]) -> Vec<Option<String>> {
    // Count tag frequency across all candidates
    let mut tag_counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for candidate in candidates {
        for tag in &candidate.recommended_tags {
            *tag_counts.entry(tag.clone()).or_default() += 1;
        }
    }

    // Only create hubs for tags appearing 3+ times
    let frequent_tags: std::collections::HashSet<String> = tag_counts
        .iter()
        .filter(|(_, count)| **count >= 3)
        .map(|(tag, _)| tag.clone())
        .collect();

    candidates
        .iter()
        .map(|c| {
            c.suggested_hub.as_ref().and_then(|hub| {
                let has_frequent = c.recommended_tags.iter().any(|t| frequent_tags.contains(t));
                if has_frequent {
                    Some(hub.clone())
                } else {
                    None
                }
            })
        })
        .collect()
}

// ── Main distill command ───────────────────────────────────────────────────

/// Distill a container note into atomic draft notes, skipping those it already has.
#[tauri::command]
pub async fn distill_note(
    id: String,
    state: State<'_, AppState>,
) -> Result<DistillResponse, String> {
    distill(state.inner(), id).await
}

async fn distill(state: &AppState, id: String) -> Result<DistillResponse, String> {
    // 1. Get the container note
    let note = {
        let store = state.knowledge_store.read().await;
        store.get_note(&id).map_err(|e| e.to_string())?
    };

    // 2. Extract candidates; the list written by an earlier run is not source text
    let extracted = extracted_section(&note.content);
    let earlier_list = extracted.clone().map_or("", |range| &note.content[range]);
    let mut source = note.content.clone();
    if let Some(range) = extracted.clone() {
        // Nor is the text below it, up to the next H2, or it would join the section above
        let next_h2 = source[range.start..].find("\n## ");
        let end = next_h2.map_or(source.len(), |offset| range.start + offset);
        source.replace_range(range.start..end, "");
    }
    // The date line under each canvas answer would end up in the tags
    let source = canvas_block::without_markers(&source)
        .lines()
        .filter(|line| NaiveDateTime::parse_from_str(line, "*%Y-%m-%d %H:%M*").is_err())
        .collect::<Vec<_>>()
        .join("\n");
    let candidates = extract_candidates_algorithm(&note.title, &source, &note.tags);

    if candidates.is_empty() {
        return Ok(DistillResponse {
            created_note_ids: vec![],
            message: "No atomic note candidates found in this note".to_string(),
            skipped_duplicates: 0,
        });
    }

    // 3. Apply hub policy — determine which candidates get hubs
    let hub_assignments = apply_hub_policy(&candidates);

    // 4. Create atomic notes (with deduplication)
    let existing_notes = state.knowledge_store.read().await.cached_full_notes();
    let mut created_ids: Vec<String> = Vec::new();
    let mut created_links: Vec<String> = Vec::new();
    let mut skipped_duplicates: usize = 0;
    let mut touched_ids: Vec<String> = Vec::new();

    for (i, candidate) in candidates.iter().enumerate() {
        // Check for duplicates
        if let Some(duplicate) = find_duplicate(candidate, &id, earlier_list, &existing_notes) {
            log::info!(
                "Skipping duplicate: '{}' matches '{}'",
                candidate.title,
                duplicate.title
            );
            skipped_duplicates += 1;
            continue;
        }

        let mut tags = candidate.recommended_tags.clone();
        if let Some(hub_title) = hub_assignments[i].as_ref() {
            let hub_topic_tag = normalize_tag(hub_title.trim_start_matches("Hub: "));
            if !hub_topic_tag.is_empty() {
                tags.push(hub_topic_tag);
            }
        }
        tags.push("draft".to_string());
        let tags = normalize_all_tags(&tags);

        let summary_list: String = candidate
            .summary
            .iter()
            .map(|s| format!("- {}", s))
            .collect::<Vec<_>>()
            .join("\n");

        let content = format!(
            "# {}\n\n\
            ## TL;DR\n\
            {}\n\n\
            ## Details\n\
            <!-- Expand on the key points here -->\n\n\
            ## Sources\n\
            - [[{}]]\n\n\
            ## Updates\n\
            <!-- Future updates appended here with date headers -->\n",
            candidate.title,
            summary_list,
            note.link_target(&existing_notes)
        );

        let note_create = NoteCreate {
            title: candidate.title.clone(),
            content,
            relative_path: None,
            aliases: Vec::new(),
            status: NoteStatus::Draft,
            tags,
            schema_version: crate::models::note::CURRENT_NOTE_SCHEMA_VERSION,
            migration_source: None,
            properties: HashMap::from([(DISTILLED_FROM.to_string(), id.as_str().into())]),
        };

        // Create the note
        let created = {
            let mut store = state.knowledge_store.write().await;
            store.create_note(note_create).map_err(|e| e.to_string())?
        };

        touched_ids.push(created.id.clone());
        created_links.push(format!("- [[{}]]", created.link_target(&existing_notes)));
        created_ids.push(created.id);
    }

    // 5. Update container note with extracted links, before those of earlier runs: the
    // last of those can have a line of the user's under it
    if !created_ids.is_empty() {
        let timestamp = chrono::Utc::now().format("%Y-%m-%d %H:%M").to_string();
        let earlier_links = earlier_list
            .lines()
            .filter(|line| line.starts_with("- [["))
            .map(str::to_string);
        let links = created_links
            .into_iter()
            .chain(earlier_links)
            .collect::<Vec<_>>()
            .join("\n");

        let section = format!(
            "{}\n\n*Last distilled: {}*\n\n{}\n",
            EXTRACTED_HEADER, timestamp, links
        );

        let new_content = if let Some(range) = extracted {
            let mut content = note.content.clone();
            content.replace_range(range, &section);
            content
        } else {
            format!("{}\n\n{}", note.content, section)
        };

        let update = NoteUpdate {
            content: Some(new_content),
            ..Default::default()
        };

        let updated = {
            let mut store = state.knowledge_store.write().await;
            store.update_note(&id, update).ok()
        };

        if let Some(updated_note) = updated {
            touched_ids.push(updated_note.id);
        }
    }

    commit_note_writes(state, &touched_ids, "distill_note").await;

    // 6. Build response message
    let count = created_ids.len();
    let mut parts = vec![format!(
        "Created {} draft atomic notes using algorithm",
        count
    )];
    if skipped_duplicates > 0 {
        parts.push(format!("skipped {} duplicates", skipped_duplicates));
    }
    let message = parts.join(", ");

    Ok(DistillResponse {
        created_note_ids: created_ids,
        message,
        skipped_duplicates,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::commit_note_write_tests::build_test_state;

    #[test]
    fn test_hub_policy_auto_below_threshold() {
        // Only 2 candidates share the "rust" tag — below the 3+ threshold
        let candidates = vec![
            AtomicCandidate {
                heading: "A".into(),
                title: "A".into(),
                summary: vec![],
                recommended_tags: vec!["rust".into()],
                suggested_hub: Some("Hub: Rust".into()),
            },
            AtomicCandidate {
                heading: "B".into(),
                title: "B".into(),
                summary: vec![],
                recommended_tags: vec!["rust".into()],
                suggested_hub: Some("Hub: Rust".into()),
            },
        ];
        let result = apply_hub_policy(&candidates);
        assert_eq!(result, vec![None, None]);
    }

    #[test]
    fn test_hub_policy_auto_above_threshold() {
        // 3 candidates share "rust" tag — meets the 3+ threshold
        let candidates = vec![
            AtomicCandidate {
                heading: "A".into(),
                title: "A".into(),
                summary: vec![],
                recommended_tags: vec!["rust".into()],
                suggested_hub: Some("Hub: Rust".into()),
            },
            AtomicCandidate {
                heading: "B".into(),
                title: "B".into(),
                summary: vec![],
                recommended_tags: vec!["rust".into()],
                suggested_hub: Some("Hub: Rust".into()),
            },
            AtomicCandidate {
                heading: "C".into(),
                title: "C".into(),
                summary: vec![],
                recommended_tags: vec!["rust".into(), "wasm".into()],
                suggested_hub: Some("Hub: Rust".into()),
            },
        ];
        let result = apply_hub_policy(&candidates);
        assert_eq!(
            result,
            vec![
                Some("Hub: Rust".into()),
                Some("Hub: Rust".into()),
                Some("Hub: Rust".into()),
            ]
        );
    }

    #[test]
    fn test_hub_policy_auto_mixed_tags() {
        // "rust" appears 3 times, "python" only 1 time
        let candidates = vec![
            AtomicCandidate {
                heading: "A".into(),
                title: "A".into(),
                summary: vec![],
                recommended_tags: vec!["rust".into()],
                suggested_hub: Some("Hub: Rust".into()),
            },
            AtomicCandidate {
                heading: "B".into(),
                title: "B".into(),
                summary: vec![],
                recommended_tags: vec!["rust".into()],
                suggested_hub: Some("Hub: Rust".into()),
            },
            AtomicCandidate {
                heading: "C".into(),
                title: "C".into(),
                summary: vec![],
                recommended_tags: vec!["rust".into()],
                suggested_hub: Some("Hub: Rust".into()),
            },
            AtomicCandidate {
                heading: "D".into(),
                title: "D".into(),
                summary: vec![],
                recommended_tags: vec!["python".into()],
                suggested_hub: Some("Hub: Python".into()),
            },
        ];
        let result = apply_hub_policy(&candidates);
        // First 3 get hubs (rust is frequent), last one doesn't (python not frequent)
        assert_eq!(
            result,
            vec![
                Some("Hub: Rust".into()),
                Some("Hub: Rust".into()),
                Some("Hub: Rust".into()),
                None,
            ]
        );
    }

    #[test]
    fn test_rules_extraction_h2_sections() {
        let content = "# Container\n\nIntro text\n\n## First Section\n\nThis is a long enough section body with more than fifty characters of content for testing.\n\n- Point one\n- Point two\n\n## Second Section\n\nAnother section that also has enough content to pass the fifty character minimum threshold.\n\n- Detail A\n- Detail B\n";
        let tags = vec!["test".to_string()];
        let candidates = extract_candidates_rules(content, &tags);
        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0].title, "First Section");
        assert_eq!(candidates[1].title, "Second Section");
    }

    #[test]
    fn test_rules_extraction_skips_meta_sections() {
        let content = "# Container\n\n## Metadata\n\nThis should be skipped even though it has enough characters to pass the threshold.\n\n## Real Section\n\nThis is a real section with enough content to pass the fifty character minimum threshold.\n";
        let tags = vec![];
        let candidates = extract_candidates_rules(content, &tags);
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].title, "Real Section");
    }

    #[test]
    fn test_rules_extraction_skips_short_sections() {
        let content = "# Container\n\n## Short\n\nToo short.\n\n## Long Enough\n\nThis section has enough content to pass the fifty character minimum threshold for extraction.\n";
        let tags = vec![];
        let candidates = extract_candidates_rules(content, &tags);
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].title, "Long Enough");
    }

    #[test]
    fn rules_extraction_cuts_summaries_on_character_boundaries() {
        let body = format!("{}—{}", "a".repeat(199), "b".repeat(60));
        let content = format!("Intro\n\n## Plain\n\n{body}\n\n## Nested\n\n### Child\n\n{body}");
        let candidates = extract_candidates_rules(&content, &[]);
        let expected = vec![format!("{}—...", "a".repeat(199))];
        assert_eq!(candidates.len(), 2);
        assert!(candidates.iter().all(|c| c.summary == expected));
    }

    #[test]
    fn rules_extraction_keeps_the_first_h2_the_first_h3_and_the_text_before_it() {
        let content = format!(
            "## Alone\n\n{0}\n\n## Conversation History\n\n### Message 1\n\n{0}\n\n## Mixed\n\nLead text: {0}\n\n### Child\n\n{0}",
            PARAGRAPH
        );
        let candidates = extract_candidates_rules(&content, &[]);
        let titles: Vec<&str> = candidates.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, ["Alone", "Message 1", "Mixed", "Child"]);
        assert!(candidates[2].summary[0].starts_with("Lead text"));
    }

    const PARAGRAPH: &str =
        "Robot arms need careful calibration before every shift, or the gripper misses the tray.";

    async fn add_container(state: &AppState, title: &str, content: &str) -> String {
        let mut store = state.knowledge_store.write().await;
        let create: NoteCreate =
            serde_json::from_value(serde_json::json!({"title": title, "content": content}))
                .unwrap();
        store.create_note(create).unwrap().id
    }

    async fn run(state: &AppState, id: &str) -> DistillResponse {
        distill(state, id.to_string()).await.unwrap()
    }

    #[tokio::test]
    async fn containers_that_share_headings_are_both_distilled() {
        let (state, _vault, _data) = build_test_state();
        let content = format!("Intro\n\n## Summary\n\n{0}\n\n## Next\n\n{0}", PARAGRAPH);
        for title in ["First Chat", "Second Chat"] {
            let id = add_container(&state, title, &content).await;
            let response = run(&state, &id).await;
            assert_eq!(response.created_note_ids.len(), 2, "{}", response.message);
            assert_eq!(response.skipped_duplicates, 0);
        }
    }

    #[tokio::test]
    async fn the_dates_of_canvas_answers_do_not_become_tags() {
        let (state, _vault, _data) = build_test_state();
        let mut created = Vec::new();
        for (title, date) in [("Dated", "*2026-12-22 14:06*\n\n"), ("Plain", "")] {
            let answer = format!("### Model (m1)\n\n{date}{PARAGRAPH}");
            let content =
                format!("# Trip\n\n## One\n\nWhy?\n\n{answer}\n\n## Two\n\nHow?\n\n{answer}");
            let id = add_container(&state, title, &content).await;
            created.push(run(&state, &id).await.created_note_ids);
        }
        assert_eq!(created[0].len(), 2);

        let store = state.knowledge_store.read().await;
        for (dated, plain) in created[0].iter().zip(&created[1]) {
            let tags = |id: &str| store.get_note(id).unwrap().tags;
            assert_eq!(tags(dated), tags(plain));
        }
    }

    async fn linked_ids(state: &AppState, id: &str) -> std::collections::HashSet<String> {
        let graph = state.graph_index.read().await;
        graph.get_outgoing(id).into_iter().map(|n| n.id).collect()
    }

    #[tokio::test]
    async fn containers_with_the_same_title_are_both_distilled() {
        let (state, _vault, _data) = build_test_state();
        for topic in ["Boats need a dry dock", "Bread needs a warm oven"] {
            let content = format!("Chat\n\n## Summary\n\n{topic}. {PARAGRAPH}\n\n## Next\n\n{topic} soon. {PARAGRAPH}");
            let id = add_container(&state, "New chat", &content).await;
            let created = run(&state, &id).await.created_note_ids;
            assert_eq!(created.len(), 2, "{topic}");

            let expected = created.iter().cloned().collect();
            assert_eq!(linked_ids(&state, &id).await, expected, "{topic}");
            let sources = linked_ids(&state, &created[0]).await;
            assert!(sources.contains(&id), "{topic}: {sources:?}");
            assert_eq!(run(&state, &id).await.skipped_duplicates, 2);
        }
    }

    /// Earlier versions did not store which container an atomic note came from.
    #[tokio::test]
    async fn an_older_atomic_note_counts_only_when_this_container_lists_it() {
        let (state, _vault, _data) = build_test_state();
        for title in ["Atomic: Lab - Arms", "Atomic: Lab - Trays"] {
            add_container(&state, title, "old").await;
        }
        let content = format!(
            "Intro\n\n## Arms\n\n{PARAGRAPH}\n\n## Trays\n\n{PARAGRAPH}\n\n{EXTRACTED_HEADER}\n\n- [[Atomic: Lab - Arms]]\n"
        );
        let id = add_container(&state, "Lab", &content).await;
        let response = run(&state, &id).await;
        assert_eq!(response.skipped_duplicates, 1, "{}", response.message);
        assert_eq!(response.created_note_ids.len(), 1);
    }

    #[tokio::test]
    async fn text_below_the_list_is_not_distilled() {
        let (state, _vault, _data) = build_test_state();
        let rules = format!("Intro\n\n## Arms\n\n{PARAGRAPH}\n\n## Open questions\n\nNone.");
        let tiling = format!("Intro\n\n## Arms\n\n{}", [PARAGRAPH; 3].join(" "));
        for (title, content) in [("Rules", rules), ("Tiling", tiling)] {
            let id = add_container(&state, title, &content).await;
            assert_eq!(run(&state, &id).await.created_note_ids.len(), 1, "{title}");

            let distilled = state.knowledge_store.read().await.get_note(&id).unwrap();
            let remark = "Private remark: I will leave this lab in June and tell nobody.";
            let update = NoteUpdate {
                content: Some(format!("{}\n{remark}\n", distilled.content)),
                ..Default::default()
            };
            state
                .knowledge_store
                .write()
                .await
                .update_note(&id, update)
                .unwrap();
            let second = run(&state, &id).await;
            assert!(
                second.created_note_ids.is_empty(),
                "{title}: {}",
                second.message
            );
            assert_eq!(second.skipped_duplicates, 1, "{title}");
        }
    }

    #[tokio::test]
    async fn distilling_one_chat_twice_creates_nothing_the_second_time() {
        let (state, _vault, _data) = build_test_state();
        let messages = format!(
            "## Conversation History\n\n### Message 1: User\n\n{0}\n\n### Message 2: Assistant (gpt-4)\n\n{0} {0}",
            PARAGRAPH
        );
        // Two sections under one heading take the rules path, a single H2 takes TextTiling.
        let repeated = format!(
            "{messages}\n\n## Summary\n\n{0}\n\n## Summary\n\n{0}",
            PARAGRAPH
        );
        for (title, content, count) in [("Rules", &repeated, 4), ("Tiling", &messages, 1)] {
            let id = add_container(&state, title, &format!("Imported chat\n\n{content}")).await;
            let first = run(&state, &id).await;
            assert_eq!(
                first.created_note_ids.len(),
                count,
                "{title}: {}",
                first.message
            );
            let second = run(&state, &id).await;
            assert!(
                second.created_note_ids.is_empty(),
                "{title}: {}",
                second.message
            );
            assert_eq!(second.skipped_duplicates, count);
        }
    }

    #[tokio::test]
    async fn a_container_distilled_by_an_earlier_version_is_not_distilled_again() {
        let (state, _vault, _data) = build_test_state();
        // Titled by heading alone, and listed by id.
        let arms = add_container(&state, "Atomic: Arms", "old").await;
        add_container(&state, "Atomic: Trays", "from another container").await;
        let content = format!(
            "Intro [[Atomic: Trays]]\n\n## Arms\n\n{0}\n\n## Trays\n\n{0}\n\n## Extracted Atomic Notes\n\n*Last distilled: 2026-01-01 10:00*\n\n- [[{arms}]]\n",
            PARAGRAPH
        );
        let id = add_container(&state, "Lab", &content).await;

        let response = run(&state, &id).await;
        assert_eq!(response.skipped_duplicates, 1, "{}", response.message);
        assert_eq!(response.created_note_ids.len(), 1);
        let store = state.knowledge_store.read().await;
        let created = store.get_note(&response.created_note_ids[0]).unwrap();
        assert_eq!(created.title, "Atomic: Lab - Trays");
    }

    #[tokio::test]
    async fn container_links_to_the_atomic_notes_of_every_run() {
        let (state, _vault, _data) = build_test_state();
        let section = |heading: &str| format!("\n\n## {heading}\n\n{PARAGRAPH}");
        let content = format!("Intro{}{}", section("Robot Arms"), section("Grippers"));
        let id = add_container(&state, "Lab Notes", &content).await;
        let mut created = run(&state, &id).await.created_note_ids;

        let distilled = state.knowledge_store.read().await.get_note(&id).unwrap();
        let update = NoteUpdate {
            content: Some(format!(
                "{}{}",
                distilled.content,
                section("Trays: Loading")
            )),
            ..Default::default()
        };
        state
            .knowledge_store
            .write()
            .await
            .update_note(&id, update)
            .unwrap();
        created.extend(run(&state, &id).await.created_note_ids);
        assert_eq!(created.len(), 3);

        let graph = state.graph_index.read().await;
        let linked: std::collections::HashSet<String> =
            graph.get_outgoing(&id).into_iter().map(|n| n.id).collect();
        assert_eq!(linked, created.into_iter().collect());
    }

    #[tokio::test]
    async fn distilling_again_keeps_what_the_user_wrote_in_and_below_the_list() {
        let (state, _vault, _data) = build_test_state();
        let section = |heading: &str| format!("\n\n## {heading}\n\n{PARAGRAPH}");
        let content = format!("Intro{}{}", section("Robot Arms"), section("Grippers"));
        let id = add_container(&state, "Lab", &content).await;
        assert_eq!(run(&state, &id).await.created_note_ids.len(), 2);

        let first = "- [[Atomic: Lab - Robot Arms]]\n";
        let distilled = state.knowledge_store.read().await.get_note(&id).unwrap();
        assert!(distilled.content.contains(first), "{}", distilled.content);
        let annotated = distilled.content.replace(
            first,
            &format!("- [[My Own Note]] by hand\n{first}  - wrong arm\n"),
        );
        let update = NoteUpdate {
            content: Some(format!(
                "{}\n\nMY OWN CONCLUSION.\n\n### My H3\n\nmore of mine{}",
                annotated.trim_end(),
                section("Trays")
            )),
            ..Default::default()
        };
        state
            .knowledge_store
            .write()
            .await
            .update_note(&id, update)
            .unwrap();
        assert_eq!(run(&state, &id).await.created_note_ids.len(), 1);

        let after = state.knowledge_store.read().await.get_note(&id).unwrap();
        for kept in [
            "- [[My Own Note]] by hand\n",
            &format!("{first}  - wrong arm\n- [[Atomic: Lab - Grippers]]\n"),
            "- [[Atomic: Lab - Trays]]\n",
            "\n\nMY OWN CONCLUSION.\n\n### My H3\n\nmore of mine\n\n## Trays\n",
        ] {
            assert!(
                after.content.contains(kept),
                "lost {kept:?}:\n{}",
                after.content
            );
        }
        assert_eq!(after.content.matches("*Last distilled: ").count(), 1);
    }
}
