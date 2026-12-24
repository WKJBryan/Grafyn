use super::shared::ModelProviderRoute;
use super::twin_prompt::{
    apply_twin_context_budget, belief_change_ids, build_twin_context_prompt,
    decision_context_query, prefix_twin_prompt_with_memory,
    validate_twin_identity_for_answer_mode, visible_twin_system_prompt, TwinContextPromptParams,
    MAX_TWIN_CASE_CONTEXT, TWIN_CONTEXT_TOKEN_BUDGET, TWIN_CONTEXT_VERSION,
};
#[cfg(test)]
use super::working_memory::build_canvas_messages;
use super::working_memory::{
    build_canvas_messages_after_compact, compact_branch_memory_live, compile_dream_with_llm,
    compose_system_prompt, memory_for_follow_up, rewrite_retrieval_query, sends_full_parent_chain,
    should_fetch_vault,
};
use crate::commands::run_retrieval;
use crate::models::canvas::{
    CanvasSession, ContextMode, PromptRequest, PromptType, TileContextNote,
};
use crate::models::twin::{ActionGap, ConstitutionItem, PromptTarget, TwinContextRecord};
use crate::services::canvas_block;
use crate::services::knowledge_store::KnowledgeStore;
use crate::services::openrouter::ChatMessage;
use crate::services::retrieval::retain_resolvable_chunks;
use crate::services::texttiling::estimate_tokens;
use crate::services::words::{distinct_words, is_cjk, is_filler, lone_characters, pieces};
use crate::services::yake::STOPWORDS;
use crate::AppState;
use std::collections::HashSet;

const MIN_CANVAS_QUERY_TOKEN_LEN: usize = 3;
/// Question words that `STOPWORDS` does not have.
const CANVAS_RETRIEVAL_STOPWORDS: &[&str] = &[
    "difference",
    "example",
    "explain",
    "give",
    "know",
    "please",
    "real",
    "say",
    "summarize",
    "tell",
    "think",
    "use",
    "want",
    "works",
    "write",
];
/// Part of the best relevant passage's score that lets a passage with one shared word through.
/// Useful passages measured 0.28 and up.
const FAIR_SCORE_SHARE: f32 = 0.25;
/// For the openings of all pinned notes together: more pins means less of each, never fewer pins.
/// Passages of pinned notes that match the query are on the budget of the found passages.
const PINNED_NOTES_TOKEN_BUDGET: usize = 4000;

#[derive(Debug, Clone)]
pub(super) struct ResolvedPromptContext {
    pub(super) messages: Vec<ChatMessage>,
    pub(super) context_notes: Vec<TileContextNote>,
    pub(super) approved_twin_records: Vec<TwinContextRecord>,
    pub(super) candidate_twin_records: Vec<TwinContextRecord>,
    pub(super) constitution_items: Vec<ConstitutionItem>,
    pub(super) action_gaps: Vec<ActionGap>,
    pub(super) system_prompt: Option<String>,
    /// Raw twin system prompt before the branch memory, the user's leaning or system prompt is
    /// merged in, with the ids of what it holds; reused verbatim by the sealed-prediction call.
    pub(super) twin_context_prompt: Option<(String, Vec<String>)>,
    pub(super) context_version: Option<String>,
    pub(super) decision_case_ids: Vec<String>,
    pub(super) belief_change_ids: Vec<String>,
}

/// A note's id, its title and the text of it that the model is sent.
pub(super) type PromptNote = (String, String, String);

pub(super) fn truncate_note_context_content(content: &str, max_chars: usize) -> String {
    let mut truncated = String::new();
    let mut chars = content.chars();
    for _ in 0..max_chars {
        match chars.next() {
            Some(ch) => truncated.push(ch),
            None => return truncated,
        }
    }

    if chars.next().is_some() {
        truncated.push_str("...");
    }

    truncated
}

fn canvas_query_token(word: &str) -> Option<String> {
    let token = word.to_ascii_lowercase();
    let is_stopword = STOPWORDS.contains(&token.as_str())
        || CANVAS_RETRIEVAL_STOPWORDS.contains(&token.as_str())
        || is_filler(&token);
    (token.len() >= MIN_CANVAS_QUERY_TOKEN_LEN && !is_stopword).then_some(token)
}

fn normalize_canvas_query_tokens(text: &str) -> HashSet<String> {
    pieces(text).filter_map(canvas_query_token).collect()
}

/// Whether the text writes this word with a capital, and if so whether it does inside a
/// sentence, where a capital marks a name.
fn capital(text: &str, word: &str) -> Option<bool> {
    pieces(text)
        .filter(|part| part.starts_with(char::is_uppercase) && part.eq_ignore_ascii_case(word))
        .map(|part| {
            let before = &text[..part.as_ptr() as usize - text.as_ptr() as usize];
            let before = before.trim_end_matches(|ch: char| {
                ch != '\n' && !ch.is_alphanumeric() && !".!?:".contains(ch)
            });
            !before.is_empty() && !before.ends_with(['\n', '.', '!', '?', ':'])
        })
        .reduce(|a, b| a || b)
}

/// Keeps passages that share two query words, or half of a shorter query, and passages that
/// share one and score a fair part of the best of those. When there are none, one shared word
/// is enough if it is in the note's title, or is a name that at most two of the notes have. In a
/// small vault common words are rare too, so a low count alone does not make a word specific.
/// Chinese, Japanese and Korean have no capitals, so there one shared word is enough then. Half
/// of their one-character words (`猫`) is always enough.
/// shortcut: German capitalizes every noun, so there this lets common nouns through.
fn retain_relevant(query: &str, passages: &mut Vec<(f32, PromptNote)>) {
    let query_words = distinct_words(query, canvas_query_token).len();
    let enough = query_words.div_ceil(2).clamp(1, 2);
    let shared = |(_, title, text): &PromptNote| -> HashSet<String> {
        let text_tokens = normalize_canvas_query_tokens(&format!("{title} {text}"));
        distinct_words(query, |word| {
            canvas_query_token(word).filter(|token| text_tokens.contains(token))
        })
    };
    let alone = lone_characters(query);
    let has_half_alone = |(_, title, text): &PromptNote| {
        let found = alone.iter().filter(|c| title.contains(**c) || text.contains(**c));
        found.count() >= (alone.len() / 2).max(1)
    };
    let best = passages
        .iter()
        .filter(|(_, note)| shared(note).len() >= enough)
        .map(|(score, _)| *score)
        .reduce(f32::max);
    let Some(best) = best else {
        let uses: HashSet<(String, String)> = passages
            .iter()
            .flat_map(|(_, note)| shared(note).into_iter().map(|word| (word, note.0.clone())))
            .collect();
        let small_words: HashSet<String> = passages
            .iter()
            .flat_map(|(_, note)| pieces(&note.2))
            .chain(pieces(query))
            .map(str::to_string)
            .collect();
        // At the start of a sentence every word has a capital; a name is never written small.
        let is_name = |word: &str, text: &str| {
            let capitals = [capital(query, word), capital(text, word)];
            capitals.iter().all(Option::is_some)
                && (capitals.contains(&Some(true)) || !small_words.contains(word))
        };
        passages.retain(|(_, note)| {
            has_half_alone(note) || shared(note).iter().any(|word| {
                word.contains(is_cjk)
                    || normalize_canvas_query_tokens(&note.1).contains(word)
                    || uses.iter().filter(|(used, _)| used == word).count() <= 2
                        && is_name(word, &note.2)
            })
        });
        return;
    };
    // A score alone proves little: in a small vault stopwords and recency score nearly as high.
    passages.retain(|(score, note)| {
        let shared = shared(note).len();
        shared >= enough
            || shared > 0 && *score >= best * FAIR_SCORE_SHARE
            || has_half_alone(note)
    });
}

/// The longest any text may be so that texts of these lengths fit `total` together.
fn even_share(mut lengths: Vec<usize>, total: usize) -> usize {
    lengths.sort_unstable();
    let mut left = total;
    for (index, length) in lengths.iter().enumerate() {
        let share = left / (lengths.len() - index);
        if *length > share {
            return share;
        }
        left -= length;
    }
    usize::MAX
}

pub(super) async fn resolve_prompt_context(
    state: &AppState,
    session: &mut CanvasSession,
    request: &PromptRequest,
    window: Option<&tauri::Window>,
) -> Result<ResolvedPromptContext, String> {
    let settings = state.settings_service.read().await.get().clone();
    let compact_token_threshold = compact_token_threshold(&settings);
    let compact_action = compact_branch_memory_live(
        state,
        session,
        request,
        compact_token_threshold,
        window,
        |prompt| compile_dream_with_llm(state, &settings, request, prompt),
    )
    .await;
    let messages = build_canvas_messages_after_compact(
        session,
        request,
        compact_token_threshold,
        compact_action,
    )?;
    let include_memory = !sends_full_parent_chain(session, request, compact_token_threshold);

    if request.context_mode == ContextMode::Twin {
        return resolve_twin_prompt_context(
            state,
            messages,
            session,
            request,
            include_memory,
        )
        .await;
    }

    let mut note_prompt = None;
    let mut context_notes = Vec::new();
    if matches!(
        request.context_mode,
        ContextMode::KnowledgeSearch
    ) {
        let parent_memory = memory_for_follow_up(session, request);
        let (notes, tile_notes) = resolve_note_context(
            state,
            &rewrite_retrieval_query(&request.prompt, &parent_memory),
            should_fetch_vault(&request.prompt, &parent_memory),
            &session.pinned_note_ids,
        )
        .await;
        note_prompt = (!notes.is_empty()).then(|| build_note_context_prompt(&notes));
        context_notes = tile_notes;
    }

    Ok(ResolvedPromptContext {
        messages,
        context_notes,
        approved_twin_records: Vec::new(),
        candidate_twin_records: Vec::new(),
        constitution_items: Vec::new(),
        action_gaps: Vec::new(),
        system_prompt: compose_system_prompt(session, request, note_prompt, include_memory),
        twin_context_prompt: None,
        context_version: None,
        decision_case_ids: Vec::new(),
        belief_change_ids: Vec::new(),
    })
}

async fn resolve_twin_prompt_context(
    state: &AppState,
    messages: Vec<ChatMessage>,
    session: &CanvasSession,
    request: &PromptRequest,
    include_memory: bool,
) -> Result<ResolvedPromptContext, String> {
    let is_decision = request.prompt_type == PromptType::Decision;
    let target = PromptTarget {
        episode_id: request.decision_episode_id.as_deref(),
        session_id: is_decision.then_some(session.id.as_str()),
        runs_locally: request.twin_llm_provider.as_deref()
            == Some(ModelProviderRoute::Ollama.as_str()),
    };
    let parent_memory = memory_for_follow_up(session, request);
    let retrieval_query = rewrite_retrieval_query(&request.prompt, &parent_memory);
    let (notes, mut context_notes) = resolve_note_context(
        state,
        &retrieval_query,
        should_fetch_vault(&request.prompt, &parent_memory),
        &session.pinned_note_ids,
    )
    .await;

    let constitution_query =
        decision_context_query(&retrieval_query, request.decision_metadata.as_ref());
    let (
        setup,
        approved_twin_records,
        candidate_twin_records,
        constitution_items,
        action_gaps,
        decision_cases,
        belief_changes,
    ) = {
        let mut twin_store = state.twin_store.write().await;
        let setup = twin_store
            .get_constitution_setup()
            .map_err(|error| error.to_string())?;
        validate_twin_identity_for_answer_mode(&setup, &request.twin_answer_mode)?;
        let (approved, candidate, items, gaps, cases, changes) = twin_store
            .select_twin_context(
                &retrieval_query,
                &constitution_query,
                target,
                MAX_TWIN_CASE_CONTEXT,
            )
            .map_err(|error| error.to_string())?;
        (setup, approved, candidate, items, gaps, cases, changes)
    };

    let selection = apply_twin_context_budget(
        decision_cases,
        belief_changes,
        constitution_items,
        approved_twin_records,
        candidate_twin_records,
        action_gaps,
        notes,
        &session.pinned_note_ids,
        TWIN_CONTEXT_TOKEN_BUDGET,
    );
    context_notes.retain(|note| selection.notes.iter().any(|(id, _, _)| id == &note.id));
    let decision_case_ids = selection
        .cases
        .iter()
        .map(|case| case.id().to_string())
        .collect::<Vec<_>>();
    let belief_change_ids = belief_change_ids(&selection.belief_changes).collect();
    let context_refs = selection.ids();

    let twin_prompt = build_twin_context_prompt(TwinContextPromptParams {
        setup: &setup,
        selected: &selection,
        answer_mode: &request.twin_answer_mode,
        prompt_type: &request.prompt_type,
        decision_metadata: request.decision_metadata.as_ref(),
    });
    let system_prompt = visible_twin_system_prompt(
        &prefix_twin_prompt_with_memory(session, request, twin_prompt.clone(), include_memory),
        request,
    );

    Ok(ResolvedPromptContext {
        messages,
        context_notes,
        approved_twin_records: selection.approved,
        candidate_twin_records: selection.candidates,
        constitution_items: selection.constitution_items,
        action_gaps: selection.action_gaps,
        system_prompt: Some(system_prompt),
        twin_context_prompt: Some((twin_prompt, context_refs)),
        context_version: Some(TWIN_CONTEXT_VERSION.to_string()),
        decision_case_ids,
        belief_change_ids,
    })
}

/// The notes the model is sent and the same notes as the tile lists them, pinned notes first.
/// Pinned notes are always included; other notes must share words with the query.
async fn resolve_note_context(
    state: &AppState,
    query: &str,
    fetch_vault: bool,
    pinned_ids: &[String],
) -> (Vec<PromptNote>, Vec<TileContextNote>) {
    let mut found: Vec<(f32, PromptNote)> = Vec::new();

    if fetch_vault {
        let mut chunks = {
            let retrieval = state.retrieval_service.read().await;
            let config = retrieval.get_config();
            if config.chunk_retrieval_enabled {
                let chunk_index = state.chunk_index.read().await;
                let graph = state.graph_index.read().await;
                retrieval
                    .retrieve_chunks(
                        &chunk_index,
                        &graph,
                        query,
                        config.default_token_budget,
                        pinned_ids,
                    )
                    .unwrap_or_default()
            } else {
                Vec::new()
            }
        };
        // Chunks can outlive notes deleted by grafyn-mcp; drop orphans.
        retain_resolvable_chunks(&mut chunks, &*state.knowledge_store.read().await);
        found.extend(chunks.into_iter().map(|chunk| {
            let note = (chunk.parent_note_id, chunk.parent_title, chunk.text);
            (chunk.search_score, note)
        }));
        retain_relevant(query, &mut found);

        if found.is_empty() {
            let results = run_retrieval(state, query, 5, pinned_ids)
                .await
                .unwrap_or_default();
            let store = state.knowledge_store.read().await;
            found.extend(
                results
                    .iter()
                    .filter_map(|result| Some((result.score, read_note(&store, &result.note.id)?))),
            );
            retain_relevant(query, &mut found);
        }
    }

    let mut pins: Vec<(f32, PromptNote)> = Vec::new();
    {
        let store = state.knowledge_store.read().await;
        for pinned_id in pinned_ids {
            if !pins.iter().any(|(_, (id, _, _))| id == pinned_id) {
                pins.extend(read_note(&store, pinned_id).map(|note| (0.0, note)));
            }
        }
    }
    let pin_tokens = |(_, (_, _, text)): &(f32, PromptNote)| estimate_tokens(text);
    let share = even_share(pins.iter().map(pin_tokens).collect(), PINNED_NOTES_TOKEN_BUDGET);
    for pin in &mut pins {
        let tokens = pin_tokens(pin);
        if tokens > share {
            let text = &mut pin.1 .2;
            *text = truncate_note_context_content(text, text.chars().count() * share / tokens);
        }
    }
    found.retain(|(score, (id, _, passage))| {
        let Some((pin_score, (_, _, text))) = pins.iter_mut().find(|(_, pin)| &pin.0 == id) else {
            return true;
        };
        *pin_score = score.max(*pin_score);
        !text.contains(passage.trim())
    });
    found.splice(0..0, pins);

    let mut tile_notes: Vec<TileContextNote> = Vec::new();
    for (score, (id, title, text)) in &found {
        if !tile_notes.iter().any(|note| &note.id == id) {
            tile_notes.push(TileContextNote {
                id: id.clone(),
                title: title.clone(),
                snippet: truncate_note_context_content(text, 200),
                score: *score,
                pinned: pinned_ids.contains(id),
            });
        }
    }
    log::info!(
        "Canvas context: {} passages from {} notes",
        found.len(),
        tile_notes.len()
    );

    (
        found.into_iter().map(|(_, note)| note).collect(),
        tile_notes,
    )
}

/// The start of a note, or `None` when it no longer exists.
fn read_note(store: &KnowledgeStore, id: &str) -> Option<PromptNote> {
    let note = store.get_note(id).ok()?;
    let text = truncate_note_context_content(&canvas_block::without_markers(&note.content), 1500);
    Some((id.to_string(), note.title, text))
}

/// Build a system prompt from notes. Several passages of one note share its heading.
fn build_note_context_prompt(notes: &[PromptNote]) -> String {
    let mut prompt = String::from(
        "You are a helpful knowledge assistant for the user's personal note-taking system (Grafyn). \
         Answer questions using the context from the user's notes below. \
         Reference specific notes by title when citing information. \
         If the notes don't contain relevant information, say so honestly.\n\n\
         ## Relevant Notes\n\n",
    );

    let mut seen = HashSet::new();
    for (id, title, _) in notes {
        if seen.insert(id) {
            prompt.push_str(&format!("### {} (id: {})\n", title, id));
            for (_, _, text) in notes.iter().filter(|(note_id, _, _)| note_id == id) {
                prompt.push_str(text);
                prompt.push_str("\n\n");
            }
        }
    }

    prompt
}

/// On-disk settings can hold any value; the clamp in `update_settings` alone does not cover hand edits.
fn compact_token_threshold(settings: &crate::models::settings::UserSettings) -> usize {
    crate::models::settings::clamp_canvas_compact_token_threshold(
        settings.canvas_compact_token_threshold,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::canvas::test_support::{
        build_request, build_root_request, build_session, build_tile,
    };
    use crate::commands::{commit_note_write_tests::build_test_state, commit_note_writes};
    use crate::models::canvas::{DecisionPromptMetadata, TwinAnswerMode};
    use crate::models::twin::{
        PrimitiveDecisionAssessment, PromotionState, RecordedChoice, RecordedPick, TraceEventType,
    };
    use crate::services::retrieval::{RetrievalConfig, RetrievalService};
    use crate::services::twin::TwinStore;

    #[test]
    fn test_build_note_context_prompt_with_notes() {
        let notes = vec![
            ("id1".into(), "Note A".into(), "Content of A".into()),
            ("id2".into(), "Note B".into(), "Content of B".into()),
        ];
        let prompt = build_note_context_prompt(&notes);

        assert!(prompt.contains("Note A"));
        assert!(prompt.contains("Content of A"));
        assert!(prompt.contains("Note B"));
        assert!(prompt.contains("id: id1"));
    }

    #[test]
    fn test_build_note_context_prompt_groups_passages_by_note() {
        let notes = [
            ("note-a", "Note A", "First paragraph of A"),
            ("note-b", "Note B", "Content of B"),
            ("note-a", "Note A", "Second paragraph of A"),
        ]
        .map(|(id, title, text)| (id.to_string(), title.to_string(), text.to_string()));
        let prompt = build_note_context_prompt(&notes);

        assert!(prompt.ends_with(
            "### Note A (id: note-a)\nFirst paragraph of A\n\nSecond paragraph of A\n\n\
             ### Note B (id: note-b)\nContent of B\n\n"
        ));
    }

    #[test]
    fn test_root_prompt_without_parent_ids_ignores_unrelated_canvas_tiles() {
        let session = build_session(vec![
            build_tile(
                "tile-1",
                "Unrelated root prompt",
                "openai/gpt-4",
                "Unrelated root response",
                None,
                None,
            ),
            build_tile(
                "tile-2",
                "Unrelated branch prompt",
                "openai/gpt-4",
                "Unrelated branch response",
                Some("tile-1"),
                Some("openai/gpt-4"),
            ),
        ]);
        let request = build_root_request("Fresh root prompt", ContextMode::None);

        let messages = build_canvas_messages(&session, &request).unwrap();

        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].role, "user");
        assert_eq!(messages[0].content, "Fresh root prompt");
    }

    #[test]
    fn retain_relevant_wants_shared_words_or_a_fair_share_of_the_best_score() {
        let kept = |question: &str, passages: &[(f32, &str)]| -> Vec<String> {
            let mut passages = passages
                .iter()
                .enumerate()
                .map(|(id, (score, text))| (*score, (id.to_string(), String::new(), text.to_string())))
                .collect();
            retain_relevant(question, &mut passages);
            passages.into_iter().map(|(_, (_, _, text))| text).collect()
        };
        let question = "How can I make the Mirofish social media architecture more robust?";
        let posting = "A note about robust social media posting.";
        let design = "Mirofish runs on two servers.";
        let other = "How can I make more of it?";
        let club = "The social club met twice.";

        assert_eq!(kept(question, &[(9.0, posting), (4.0, design)]), [posting, design]);
        assert_eq!(kept(question, &[(9.0, posting), (1.0, design)]), [posting]);
        assert_eq!(kept(question, &[(9.0, posting), (8.0, other)]), [posting]);
        assert_eq!(kept(question, &[(4.0, design), (8.0, club)]), [design]);
        assert!(kept(&question.to_lowercase(), &[(4.0, design)]).is_empty());
        let three = [(4.0, design), (4.0, design), (4.0, design)];
        assert!(kept(question, &three).is_empty());
        assert!(kept("What about it?", &[(4.0, "What about it?")]).is_empty());
    }

    /// Each question goes through the real search, among all notes of its language.
    #[test]
    fn cjk_questions_keep_their_note_and_few_others() {
        let mut missing = Vec::new();
        let mut extra = Vec::new();
        for case in crate::services::words::tests::CJK_CASES {
            let dir = tempfile::tempdir().unwrap();
            let mut search = crate::services::search::SearchService::new(dir.path().to_path_buf()).unwrap();
            let notes: Vec<_> = case
                .notes()
                .map(|(title, text)| crate::models::note::Note {
                    id: title.to_string(),
                    title: title.to_string(),
                    content: text.to_string(),
                    ..Default::default()
                })
                .collect();
            search.reindex_all(&notes).unwrap();
            for (question, title, _) in case.related {
                let mut passages: Vec<(f32, PromptNote)> = search
                    .search(question, 20)
                    .unwrap()
                    .into_iter()
                    .map(|hit| {
                        let note = notes.iter().find(|note| note.id == hit.note.id).unwrap();
                        (hit.score, (note.id.clone(), note.title.clone(), note.content.clone()))
                    })
                    .collect();
                retain_relevant(question, &mut passages);
                let (right, others): (Vec<_>, Vec<_>) =
                    passages.into_iter().map(|(_, note)| note.0).partition(|id| id == title);
                if right.is_empty() {
                    missing.push(*question);
                }
                extra.extend(others.into_iter().map(|other| format!("{question} {other}")));
            }
        }
        // "Toothache" and "dentist" share one character, not a word.
        assert_eq!(missing, ["牙疼怎么处理？"], "{extra:#?}");
        // One note too many costs little, but most of the 100 questions should bring none.
        assert!(extra.len() <= 74, "{extra:#?}");
    }

    #[test]
    fn compact_token_threshold_clamps_out_of_range_on_disk_values() {
        let mut settings = crate::models::settings::UserSettings {
            canvas_compact_token_threshold: 100,
            ..Default::default()
        };
        assert_eq!(compact_token_threshold(&settings), 8_000);
        settings.canvas_compact_token_threshold = 10_000_000;
        assert_eq!(compact_token_threshold(&settings), 150_000);
        settings.canvas_compact_token_threshold = 32_000;
        assert_eq!(compact_token_threshold(&settings), 32_000);
    }

    async fn add_notes(state: &AppState, notes: &[(&str, &str)]) -> Vec<String> {
        let mut ids = Vec::new();
        for (title, content) in notes {
            let create = serde_json::json!({ "title": title, "content": content });
            let create = serde_json::from_value(create).unwrap();
            ids.push(
                state
                    .knowledge_store
                    .write()
                    .await
                    .create_note(create)
                    .unwrap()
                    .id,
            );
        }
        commit_note_writes(state, &ids, "test").await;
        ids
    }

    fn note_request(prompt: &str, context_mode: ContextMode) -> PromptRequest {
        PromptRequest {
            twin_answer_mode: TwinAnswerMode::Advisor,
            ..build_root_request(prompt, context_mode)
        }
    }

    async fn resolve(
        state: &AppState,
        pinned: &[String],
        request: &PromptRequest,
    ) -> ResolvedPromptContext {
        let mut session = build_session(Vec::new());
        session.pinned_note_ids = pinned.to_vec();
        resolve_prompt_context(state, &mut session, request, None)
            .await
            .unwrap()
    }

    /// Ids of the notes in the prompt, checked against the notes shown on the tile.
    fn note_ids(context: &ResolvedPromptContext) -> Vec<String> {
        let mut in_prompt = Vec::new();
        for line in context.system_prompt.as_deref().unwrap_or_default().lines() {
            let heading = line
                .strip_prefix("### ")
                .and_then(|line| line.strip_suffix(')'));
            if let Some((_, id)) = heading.and_then(|heading| heading.rsplit_once("(id: ")) {
                if !in_prompt.iter().any(|seen| seen == id) {
                    in_prompt.push(id.to_string());
                }
            }
        }
        let on_tile: Vec<String> = context.context_notes.iter().map(|n| n.id.clone()).collect();
        assert_eq!(
            on_tile, in_prompt,
            "the tile must list the notes the model was sent"
        );
        in_prompt
    }

    #[tokio::test]
    async fn a_pinned_note_is_sent_next_to_the_notes_that_match() {
        let (state, _vault, _data) = build_test_state();
        // Enough other notes that the matching one scores well.
        let mut notes = vec![
            ("House rules", "Always answer in haiku."),
            ("Vendors", "The supplier contract renewal is in May."),
        ];
        notes.extend(["Ash", "Birch", "Cedar", "Elm", "Fir", "Oak"].map(|tree| (tree, "A tree.")));
        let ids = add_notes(&state, &notes).await;

        for chunks in [true, false] {
            set_chunk_retrieval(&state, chunks).await;
            for mode in [ContextMode::KnowledgeSearch, ContextMode::Twin] {
                let request = note_request("When is the supplier contract renewal?", mode);
                let context = resolve(&state, &ids[..1], &request).await;

                assert_eq!(note_ids(&context), ids[..2]);
                let prompt = context.system_prompt.unwrap();
                assert!(prompt.contains("Always answer in haiku."));
                assert!(prompt.contains("The supplier contract renewal is in May."));
                assert!(context.context_notes[0].pinned && !context.context_notes[1].pinned);
            }
        }
    }

    async fn set_chunk_retrieval(state: &AppState, enabled: bool) {
        let config = RetrievalConfig {
            chunk_retrieval_enabled: enabled,
            ..Default::default()
        };
        let data = tempfile::tempdir().unwrap();
        let config = serde_json::to_string(&config).unwrap();
        std::fs::write(data.path().join("retrieval_config.json"), config).unwrap();
        *state.retrieval_service.write().await = RetrievalService::new(data.path().to_path_buf());
    }

    const THREE_NOTES: &[(&str, &str)] = &[
        (
            "Tuesday",
            "Lunch was late and the train was full, so we walked back along the river and talked \
             about the summer.\n\nI decided the supplier contract renewal should wait until the \
             audit is done.",
        ),
        (
            "Bread",
            "I should have let the dough rest because it did not rise.",
        ),
        (
            "Running",
            "What did I learn about pace? Start slower than I think.",
        ),
    ];

    #[tokio::test]
    async fn a_question_gets_the_paragraph_that_answers_it_from_a_small_vault() {
        let (state, _vault, _data) = build_test_state();
        let ids = add_notes(&state, THREE_NOTES).await;

        for question in [
            "What did I conclude about the supplier contract renewal?",
            "What are my notes about the audit?",
        ] {
            for chunks in [true, false] {
                set_chunk_retrieval(&state, chunks).await;
                let request = note_request(question, ContextMode::KnowledgeSearch);
                let context = resolve(&state, &[], &request).await;

                assert_eq!(note_ids(&context), ids[..1], "{question} chunks={chunks}");
                assert!(context
                    .system_prompt
                    .unwrap()
                    .contains("wait until the audit is done"));
            }
        }
    }

    #[tokio::test]
    async fn an_unrelated_question_gets_no_notes() {
        let (state, _vault, _data) = build_test_state();
        add_notes(&state, THREE_NOTES).await;

        for chunks in [true, false] {
            set_chunk_retrieval(&state, chunks).await;
            let question = "What should I think about because I did not sleep?";
            let request = note_request(question, ContextMode::KnowledgeSearch);
            let context = resolve(&state, &[], &request).await;

            assert!(note_ids(&context).is_empty());
            assert_eq!(context.system_prompt, None);
        }
    }

    #[tokio::test]
    async fn a_question_gets_the_notes_that_answer_it_and_no_others() {
        type Note = (&'static str, &'static str);
        const FLAT: Note = ("Flat", "The rent is 900 euros per month.");
        const BILLS: Note = ("Bills", "We pay the rent from the joint account.");
        const NAMES: &[Note] = &[
            ("Northwind interview notes", "The office is close to home."),
            ("Salary talk", "If Northwind makes an offer, wait a day."),
            ("1:1 with Priya", "The release slipped by a week."),
            ("Conflict with Tom", "We argued about the deadline."),
        ];
        const STARTS: &[Note] = &[
            ("Board meeting", "Budget was cut. Nobody liked the smaller budget."),
            ("Flatbread", "Water, flour and salt. Add water slowly."),
            ("Journal", "- Energy was low in winter. No energy to cook."),
            ("Garage", "The old Volvo needs a new belt."),
            ("Physio", "Saw Dr. Miller today. Rest and ice for two weeks."),
            ("Presents", "Priya loves ceramics and hates wine."),
        ];
        const OTHERS: &[Note] = &[
            ("Garden log", "My watering history is patchy, so the ferns died."),
            ("Snakes", "Saw a python at the zoo. It was asleep under a lamp."),
            ("Sourdough", "To explain the difference in rise: the flour was cold."),
            ("Payroll", "For example, March was paid late."),
            ("Car", "Bought new in 2016."),
            ("Repairs", "Montgomery said the roof needs new tiles before winter."),
            ("Swimming", "We did ten lengths. I know Ana will tell me it was cold."),
        ];
        let cases: &[(&[Note], &str, &[&str])] = &[
            (&[FLAT, BILLS], "How much rent do we pay?", &["Bills", "Flat"]),
            (&[FLAT], "How much rent do we pay?", &["Flat"]),
            (&[], "How old is the car?", &["Car"]),
            (&[], "Summarize the history of the Roman empire", &[]),
            (&[], "Write python code to reverse a string", &[]),
            (&[], "Please explain the difference between TCP and UDP", &[]),
            (&[], "Give me an example of a haiku about volcanoes", &[]),
            (&[], "Tell me what I know about Berlin", &[]),
            (&[], "What did Montgomery say about the roof?", &["Repairs"]),
            (
                NAMES,
                "Is Northwind a good fit for me?",
                &["Northwind interview notes", "Salary talk"],
            ),
            (NAMES, "What should I ask Priya tomorrow?", &["1:1 with Priya"]),
            (NAMES, "How do I resolve the disagreement with Tom?", &["Conflict with Tom"]),
            (NAMES, "Write Python code that reverses a string", &[]),
            (NAMES, "How cold does winter get in Siberia?", &[]),
            (NAMES, "Should Bob push the release to Friday?", &[]),
            // The first word of a sentence always has a capital, so a word that the notes also
            // write small is no name there.
            (STARTS, "Budget airlines in Asia?", &[]),
            (STARTS, "Water boils at what temperature?", &[]),
            (STARTS, "Energy drinks: are they bad?", &[]),
            (STARTS, "Volvo or Saab, which lasts longer?", &["Garage"]),
            (STARTS, "What did Dr. Miller recommend for my back pain?", &["Physio"]),
            (STARTS, "Priya gift ideas for Christmas?", &["Presents"]),
        ];
        let fillers: Vec<String> = (0..60).map(|index| format!("Walk {index}")).collect();

        for filler_count in [0, fillers.len()] {
            for same_vault in cases.chunk_by(|a, b| a.0 == b.0) {
                let (state, _vault, _data) = build_test_state();
                let mut notes = [same_vault[0].0, OTHERS].concat();
                let filler = "A walk by the river with the dog, and we did not get wet.";
                notes.extend(fillers[..filler_count].iter().map(|t| (t.as_str(), filler)));
                add_notes(&state, &notes).await;

                for chunks in [true, false] {
                    set_chunk_retrieval(&state, chunks).await;
                    for (_, question, expected) in same_vault {
                        let request = note_request(question, ContextMode::KnowledgeSearch);
                        let context = resolve(&state, &[], &request).await;
                        let mut sent: Vec<&str> = context
                            .context_notes
                            .iter()
                            .map(|note| note.title.as_str())
                            .collect();
                        sent.sort_unstable();
                        assert_eq!(
                            &sent, expected,
                            "{question} fillers={filler_count} chunks={chunks}"
                        );
                    }
                }
            }
        }
    }

    #[tokio::test]
    async fn a_note_deleted_by_another_process_is_not_sent() {
        let (state, _vault, _data) = build_test_state();
        let ids = add_notes(&state, THREE_NOTES).await;
        // Only the file goes: the chunk index still has the note.
        state
            .knowledge_store
            .write()
            .await
            .delete_note(&ids[0])
            .unwrap();

        let question = "What did I conclude about the supplier contract renewal?";
        let request = note_request(question, ContextMode::KnowledgeSearch);
        assert!(note_ids(&resolve(&state, &[], &request).await).is_empty());
    }

    #[tokio::test]
    async fn a_pinned_note_keeps_its_opening_when_a_later_part_matches() {
        let (state, _vault, _data) = build_test_state();
        let filler = "The kitchen is cleaned on Fridays and the bins go out at night. ".repeat(40);
        let reef = "Coral reefs shelter tropical fish between their branches. ".repeat(12);
        let rules = format!("Always answer in haiku.\n\n{filler}\n\n{reef}");
        let notes = [("House rules", rules.as_str()), ("Tea", "Steep for three minutes.")];
        let ids = add_notes(&state, &notes).await;

        for mode in [ContextMode::KnowledgeSearch, ContextMode::Twin] {
            for (question, pinned, reef_sent) in [
                ("Say hello", &ids[..1], false),
                ("Where do coral reefs shelter tropical fish?", &ids[..1], true),
                ("Where do coral reefs shelter tropical fish?", &ids[..], true),
            ] {
                let context = resolve(&state, pinned, &note_request(question, mode.clone())).await;
                assert_eq!(note_ids(&context), pinned);
                let prompt = context.system_prompt.unwrap();
                assert_eq!(prompt.matches("Always answer in haiku.").count(), 1);
                assert_eq!(prompt.contains("Coral reefs shelter"), reef_sent, "{question}");
                assert_eq!(prompt.contains("Steep for three"), pinned.len() == 2);
            }
        }
    }

    #[tokio::test]
    async fn many_pinned_notes_are_shortened_to_one_cap_and_none_is_dropped() {
        let (state, _vault, _data) = build_test_state();
        let long = "The kitchen is cleaned on Fridays and the bins go out. ".repeat(40);
        let titles: Vec<String> = (0..60).map(|index| format!("Pin {index}")).collect();
        let mut notes: Vec<(&str, &str)> = titles.iter().map(|t| (t.as_str(), &*long)).collect();
        notes.push(("Short", "Always answer in haiku."));
        let ids = add_notes(&state, &notes).await;

        for mode in [ContextMode::KnowledgeSearch, ContextMode::Twin] {
            let context = resolve(&state, &ids, &note_request("Say hello", mode)).await;
            assert_eq!(note_ids(&context), ids);
            let prompt = context.system_prompt.unwrap();
            assert!(prompt.contains("Always answer in haiku."));
            assert_eq!(prompt.matches(")\nThe kitchen is cleaned").count(), 60);
            // The cap, plus the headings and the fixed instructions around the notes.
            let tokens = estimate_tokens(&prompt);
            assert!((4000..7500).contains(&tokens), "{tokens}");
        }
    }

    #[tokio::test]
    async fn many_long_pins_do_not_cut_off_the_passage_that_answers() {
        let (state, _vault, _data) = build_test_state();
        let filler = "The kitchen is cleaned on Fridays and the bins go out at night. ".repeat(40);
        let reef = "Coral reefs shelter tropical fish between their branches. ".repeat(12);
        let answer = format!("House rules apply.\n\n{filler}\n\n{reef}");
        let titles: Vec<String> = (0..12).map(|index| format!("Pin {index}")).collect();
        let mut notes = vec![("House", answer.as_str())];
        notes.extend(titles.iter().map(|title| (title.as_str(), filler.as_str())));
        let ids = add_notes(&state, &notes).await;

        for mode in [ContextMode::KnowledgeSearch, ContextMode::Twin] {
            let request = note_request("Where do coral reefs shelter tropical fish?", mode);
            let context = resolve(&state, &ids, &request).await;
            assert_eq!(note_ids(&context), ids);
            let prompt = context.system_prompt.unwrap();
            assert_eq!(prompt.matches("House rules apply.").count(), 1);
            assert!(prompt.contains("Coral reefs shelter tropical fish"));
        }
    }

    #[tokio::test]
    async fn the_sealed_prompt_has_no_leaning_from_the_request_or_the_branch_memory() {
        let (state, _vault, _data) = build_test_state();
        let mut session = build_session(vec![build_tile(
            "tile-1",
            "Which city?",
            "openai/gpt-4",
            &"word ".repeat(40_000),
            None,
            None,
        )]);
        session.branch_memories.insert(
            "tile-1::openai/gpt-4".to_string(),
            crate::models::canvas::CanvasWorkingMemory {
                goal: "The user is leaning towards Lisbon".to_string(),
                ..Default::default()
            },
        );
        let mut request =
            build_request("Oslo or Lisbon?", "tile-1", "openai/gpt-4", ContextMode::Twin);
        request.twin_answer_mode = TwinAnswerMode::Advisor;
        request.prompt_type = PromptType::Decision;
        request.decision_metadata = Some(DecisionPromptMetadata {
            initial_leaning: Some("Lisbon for the weather".into()),
            ..Default::default()
        });

        let context = resolve_prompt_context(&state, &mut session, &request, None)
            .await
            .unwrap();

        let visible = context.system_prompt.unwrap();
        assert!(visible.contains("The user is leaning towards Lisbon"));
        assert!(visible.contains("Initial leaning: Lisbon for the weather"));
        let (sealed, _) = context.twin_context_prompt.unwrap();
        assert!(sealed.contains("## Twin Operating Contract"));
        assert!(!sealed.contains("Lisbon"), "{sealed}");
    }

    #[tokio::test]
    async fn the_twin_budget_cuts_found_notes_before_pins_and_the_tile_shows_the_cut() {
        let (state, _vault, _data) = build_test_state();
        let rules = "Speak plainly to me. ".repeat(60);
        let clauses = "The supplier contract renewal has a clause. ".repeat(35);
        let titles: Vec<String> = (0..12).map(|index| format!("Vendor {index}")).collect();
        let mut notes = vec![("House rules", rules.as_str())];
        notes.extend(
            titles
                .iter()
                .map(|title| (title.as_str(), clauses.as_str())),
        );
        let trees = ["Ash", "Birch", "Cedar", "Elm", "Fir", "Oak"].repeat(4);
        let trees: Vec<String> = trees
            .iter()
            .enumerate()
            .map(|(index, tree)| format!("{tree} {index}"))
            .collect();
        notes.extend(trees.iter().map(|title| (title.as_str(), "A tree.")));
        let ids = add_notes(&state, &notes).await;
        {
            let mut twin = state.twin_store.write().await;
            for index in 0..4 {
                decide(
                    &mut twin,
                    &format!("decision-{index}"),
                    &"Because it was fair. ".repeat(35),
                );
            }
        }

        let request = note_request(
            "What about the supplier contract renewal?",
            ContextMode::Twin,
        );
        let context = resolve(&state, &ids[..1], &request).await;

        let sent = note_ids(&context);
        assert_eq!(sent[0], ids[0]);
        assert!(
            (2..13).contains(&sent.len()),
            "some notes fit, some are cut: {}",
            sent.len()
        );
        assert!(context
            .system_prompt
            .unwrap()
            .contains("Speak plainly to me."));
    }

    fn decide(twin: &mut TwinStore, id: &str, lesson: &str) {
        twin.record_decision_episode(crate::models::twin::DecisionEpisodeCreate {
            id: id.to_string(),
            session_id: "session-1".to_string(),
            tile_id: format!("tile-{id}"),
            decision: "Which supplier city?".to_string(),
            options: vec!["Oslo".to_string(), "Lisbon".to_string()],
            stakes: None,
            initial_leaning: Some("Oslo".to_string()),
            review_date: None,
            primitive_assessment: PrimitiveDecisionAssessment::default(),
            context_version: None,
            repeat_of: None,
        })
        .unwrap();
        twin.update_decision_outcome(
            id,
            crate::models::twin::DecisionOutcomeUpdate {
                chosen_option: Some("Lisbon".to_string()),
                lesson: Some(lesson.to_string()),
                ..Default::default()
            },
        )
        .unwrap();
    }

    #[tokio::test]
    async fn a_prompt_gets_an_approved_case_except_for_a_decision_in_its_chat_or_a_cloud_model() {
        let (state, _vault_dir, _data_dir) = build_test_state();
        let mut session = build_session(Vec::new());
        for (session_id, reason, local_only) in [
            (session.id.as_str(), "I never drive it", false),
            ("another-chat", "My street has no parking", true),
        ] {
            let mut store = state.twin_store.write().await;
            let event = store
                .append_trace_event(
                    session_id,
                    TraceEventType::FeedbackRecorded,
                    serde_json::json!({}),
                )
                .unwrap();
            let choice = RecordedChoice {
                pick: RecordedPick::NotMe,
                situation: Vec::new(),
                options: Vec::new(),
                picked: Vec::new(),
                reason: format!("{reason}, so the van can go."),
                session_id: session_id.to_string(),
                tile_ids: Vec::new(),
                event,
                local_only,
            };
            let case = store.record_choice(choice).unwrap();
            store
                .review_case(&case.id, PromotionState::Endorsed)
                .unwrap();
        }

        for (prompt_type, provider, has_own_chat, has_local) in [
            (PromptType::Standard, "openrouter", true, false),
            (PromptType::Standard, "ollama", true, true),
            (PromptType::Decision, "openrouter", false, false),
            (PromptType::Decision, "ollama", false, true),
        ] {
            let mut request = build_root_request("Sell the van?", ContextMode::Twin);
            request.prompt_type = prompt_type;
            request.twin_answer_mode = TwinAnswerMode::Advisor;
            request.twin_llm_provider = Some(provider.to_string());
            let context = resolve_prompt_context(&state, &mut session, &request, None)
                .await
                .unwrap();
            let prompt = context.system_prompt.unwrap();
            assert_eq!(prompt.contains("I never drive it"), has_own_chat);
            assert_eq!(prompt.contains("My street has no parking"), has_local);
            let expected_ids = usize::from(has_own_chat) + usize::from(has_local);
            assert_eq!(context.decision_case_ids.len(), expected_ids);
        }
    }

    #[tokio::test]
    async fn answering_a_decided_decision_again_does_not_show_what_was_chosen() {
        let (state, _vault, _data) = build_test_state();
        {
            let mut twin = state.twin_store.write().await;
            decide(&mut twin, "decision-1", "Rent mattered most.");
            twin.run_constitution_inference().unwrap();
        }
        let mut request = note_request("Which city, Oslo or Lisbon?", ContextMode::Twin);
        request.prompt_type = PromptType::Decision;

        request.decision_episode_id = Some("decision-2".to_string());
        let other = resolve(&state, &[], &request).await;
        let shown = other.system_prompt.unwrap();
        assert!(shown.contains("- Chose: Lisbon") && shown.contains("Chosen option: Lisbon"));

        request.decision_episode_id = Some("decision-1".to_string());
        let own = resolve(&state, &[], &request).await;
        assert!(own.decision_case_ids.is_empty());
        assert!(!own.system_prompt.unwrap().contains("Lisbon"));
    }
}
