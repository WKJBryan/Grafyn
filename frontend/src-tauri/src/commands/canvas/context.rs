use super::shared::{ModelClient, ModelProviderRoute};
use super::working_memory::{
    build_canvas_messages_after_compact, compact_branch_memory_live, compile_dream_with_llm,
    compose_system_prompt, format_working_memory_for_prompt, memory_for_follow_up,
    rewrite_retrieval_query, sends_full_parent_chain, should_fetch_vault,
};
#[cfg(test)]
use super::working_memory::build_canvas_messages;
use crate::commands::run_retrieval;
use crate::models::canvas::{
    CanvasSession, ContextMode, DecisionPromptMetadata, PromptRequest, PromptType, TileContextNote,
    TwinAnswerMode,
};
use crate::models::twin::{
    ActionGap, BeliefChange, ConstitutionItem, ConstitutionSetup, DecisionEpisode,
    TwinContextRecord,
};
use crate::services::canvas_block;
use crate::services::knowledge_store::KnowledgeStore;
use crate::services::openrouter::{ChatMessage, OpenRouterChatRequest};
use crate::services::retrieval::retain_resolvable_chunks;
use crate::services::texttiling::estimate_tokens;
use crate::services::twin::{parse_twin_prediction, TwinStore};
use crate::services::words::{distinct_words, is_cjk, is_filler, lone_characters, pieces};
use crate::services::yake::STOPWORDS;
use crate::AppState;
use chrono::{DateTime, Local, Utc};
use std::collections::HashSet;
use std::sync::Arc;
use tokio::sync::RwLock;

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

// Twin context assembly
pub(super) const TWIN_CONTEXT_VERSION: &str = "ctx-v4-belief-dates";
const TWIN_CONTEXT_TOKEN_BUDGET: usize = 4000;
const MAX_TWIN_CASE_CONTEXT: usize = 5;
const TWIN_CASE_FIELD_MAX_CHARS: usize = 800;
const TWIN_CASE_CORRECTION_MAX_CHARS: usize = 500;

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
type PromptNote = (String, String, String);

fn truncate_note_context_content(content: &str, max_chars: usize) -> String {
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
    let exclude_episode_id = request.decision_episode_id.as_deref();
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
                exclude_episode_id,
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
        .map(|episode| episode.id.clone())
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

/// The initial leaning goes only here, and the branch memory only into the prompt passed in:
/// inside the twin prompt they would give the sealed prediction part of the answer.
fn visible_twin_system_prompt(twin_prompt: &str, request: &PromptRequest) -> String {
    let mut prompt = twin_prompt.to_string();
    if request.prompt_type == PromptType::Decision {
        if let Some(leaning) = request
            .decision_metadata
            .as_ref()
            .and_then(|metadata| metadata.initial_leaning.as_deref())
            .filter(|value| !value.is_empty())
        {
            prompt.push_str(&format!("Initial leaning: {leaning}\n"));
        }
    }
    match &request.system_prompt {
        Some(user_sp) if !user_sp.trim().is_empty() => format!("{prompt}\n\n{user_sp}"),
        _ => prompt,
    }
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

/// The day as the user sees it: a picked date is stored as their midnight, in UTC.
fn local_date(time: DateTime<Utc>) -> String {
    time.with_timezone(&Local).format("%Y-%m-%d").to_string()
}

/// Render one past decision episode as a verbatim behavioral case.
fn format_decision_case(episode: &DecisionEpisode) -> String {
    let mut case = format!(
        "### Past decision: {}\n- Recorded: {}\n",
        episode.decision.trim(),
        local_date(episode.created_at)
    );
    if !episode.options.is_empty() {
        case.push_str(&format!("- Options: {}\n", episode.options.join(" | ")));
    }
    if let Some(chosen) = episode.chosen_option.as_deref() {
        case.push_str(&format!("- Chose: {}\n", chosen.trim()));
    }
    if let Some(leaning) = episode.initial_leaning.as_deref() {
        if !leaning.trim().is_empty() {
            case.push_str(&format!("- Initial leaning: {}\n", leaning.trim()));
        }
    }
    if let Some(outcome) = episode.outcome.as_deref() {
        if !outcome.trim().is_empty() {
            case.push_str(&format!(
                "- Outcome: {}\n",
                truncate_note_context_content(outcome.trim(), TWIN_CASE_FIELD_MAX_CHARS)
            ));
        }
    }
    if let Some(lesson) = episode.lesson.as_deref() {
        if !lesson.trim().is_empty() {
            case.push_str(&format!(
                "- Lesson (verbatim): {}\n",
                truncate_note_context_content(lesson.trim(), TWIN_CASE_FIELD_MAX_CHARS)
            ));
        }
    }
    if let Some(note) = episode.correction_note.as_deref() {
        if !note.trim().is_empty() {
            case.push_str(&format!(
                "- Correction note (recorded when an earlier sealed twin guess missed): {}\n",
                truncate_note_context_content(note.trim(), TWIN_CASE_CORRECTION_MAX_CHARS)
            ));
        }
    }
    case.push('\n');
    case
}

fn format_belief_change(change: &BeliefChange) -> String {
    // Indented, so that no later line looks like an entry or a heading of its own.
    let short = |text: &str| {
        truncate_note_context_content(text.trim(), TWIN_CASE_FIELD_MAX_CHARS)
            .replace('\n', "\n    ")
    };
    let mut text = format!("- I used to think: {}\n", short(&change.old_text));
    match &change.new_text {
        Some(new) if change.new_is_current => {
            text.push_str(&format!("  Now I think: {}\n", short(new)));
        }
        Some(new) => text.push_str(&format!("  Then I thought: {}\n", short(new))),
        None => text.push_str("  I no longer think that.\n"),
    }
    if let Some(changed_on) = change.changed_on {
        text.push_str(&format!("  Changed: {}\n", local_date(changed_on)));
    }
    if let Some(why) = &change.why {
        text.push_str(&format!("  Because: {}\n", short(why)));
    }
    text
}

/// Both sides of every change, because the prompt quotes both.
fn belief_change_ids(changes: &[BeliefChange]) -> impl Iterator<Item = String> + '_ {
    changes
        .iter()
        .flat_map(|change| std::iter::once(&change.old_id).chain(&change.new_id))
        .cloned()
}

#[derive(Clone, Default)]
struct TwinContextSelection {
    cases: Vec<DecisionEpisode>,
    belief_changes: Vec<BeliefChange>,
    constitution_items: Vec<ConstitutionItem>,
    approved: Vec<TwinContextRecord>,
    candidates: Vec<TwinContextRecord>,
    action_gaps: Vec<ActionGap>,
    notes: Vec<PromptNote>,
}

impl TwinContextSelection {
    /// Ids of everything selected, stored on the sealed prediction. Several chunks can share a note.
    fn ids(&self) -> Vec<String> {
        let mut ids = Vec::new();
        ids.extend(self.cases.iter().map(|episode| episode.id.clone()));
        ids.extend(belief_change_ids(&self.belief_changes));
        ids.extend(self.constitution_items.iter().map(|item| item.id.clone()));
        ids.extend(self.approved.iter().map(|record| record.id.clone()));
        ids.extend(self.candidates.iter().map(|record| record.id.clone()));
        ids.extend(self.action_gaps.iter().map(|gap| gap.id.clone()));
        ids.extend(self.notes.iter().map(|(id, _, _)| id.clone()));
        let mut seen = HashSet::new();
        ids.retain(|id| seen.insert(id.clone()));
        ids
    }
}

/// Greedy-fill the variable twin context sections into a hard token budget,
/// in priority order: cases > changes of mind > constitution > approved records >
/// candidate records > action gaps > evidence notes. Pinned notes are charged to the
/// budget but never dropped. Fixed scaffolding (operating contract, identity,
/// answer instructions, decision metadata) sits outside the budget.
#[allow(clippy::too_many_arguments)]
fn apply_twin_context_budget(
    cases: Vec<DecisionEpisode>,
    belief_changes: Vec<BeliefChange>,
    constitution_items: Vec<ConstitutionItem>,
    approved: Vec<TwinContextRecord>,
    candidates: Vec<TwinContextRecord>,
    action_gaps: Vec<ActionGap>,
    notes: Vec<PromptNote>,
    pinned_ids: &[String],
    budget: usize,
) -> TwinContextSelection {
    let mut remaining = budget as isize;
    let mut take_within_budget = move |cost: usize| -> bool {
        if remaining - cost as isize >= 0 {
            remaining -= cost as isize;
            true
        } else {
            false
        }
    };

    let cases = cases
        .into_iter()
        .filter(|episode| take_within_budget(estimate_tokens(&format_decision_case(episode))))
        .collect();
    let belief_changes = belief_changes
        .into_iter()
        .filter(|change| take_within_budget(estimate_tokens(&format_belief_change(change))))
        .collect();
    let constitution_items = constitution_items
        .into_iter()
        .filter(|item| take_within_budget(estimate_tokens(&format_constitution_item(item))))
        .collect();
    let approved = approved
        .into_iter()
        .filter(|record| take_within_budget(estimate_tokens(&format_twin_record(record))))
        .collect();
    let candidates = candidates
        .into_iter()
        .filter(|record| take_within_budget(estimate_tokens(&format_twin_record(record))))
        .collect();
    let action_gaps = action_gaps
        .into_iter()
        .filter(|gap| take_within_budget(estimate_tokens(&format_action_gap(gap))))
        .collect();
    let notes = notes
        .into_iter()
        .filter(|(id, title, content)| {
            take_within_budget(estimate_tokens(title) + estimate_tokens(content))
                || pinned_ids.contains(id)
        })
        .collect();

    TwinContextSelection {
        cases,
        belief_changes,
        constitution_items,
        approved,
        candidates,
        action_gaps,
        notes,
    }
}

/// Temperature sent on the hidden sealed-prediction call (recorded at seal).
pub(super) const SEALED_PREDICTION_TEMPERATURE: f64 = 0.2;
pub(super) const SEALED_PREDICTION_MAX_TOKENS: u32 = 600;

/// User message for the hidden sealed-prediction call. With a configured
/// Twin Identity the framing is immersed first person; the fallback is a
/// neutral decision-support instruction. Disclosure language lives in the
/// app UI, never in model-facing prompts.
fn build_twin_prediction_user_message(
    setup: &ConstitutionSetup,
    decision: &str,
    options: &[String],
    stakes: Option<&str>,
) -> String {
    let immersed = has_twin_identity(setup);
    let mut message = String::new();
    if immersed {
        let name = setup
            .twin_name
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_string();
        message.push_str(&format!(
            "I am {}. The decision in front of me: {}\n",
            name,
            decision.trim()
        ));
    } else {
        message.push_str(&format!(
            "Decision under consideration: {}\n",
            decision.trim()
        ));
    }
    if let Some(stakes) = stakes {
        if !stakes.trim().is_empty() {
            message.push_str(&format!("Stakes: {}\n", stakes.trim()));
        }
    }
    message.push_str("My options:\n");
    for (index, option) in options.iter().enumerate() {
        message.push_str(&format!("{}. {}\n", index + 1, option));
    }
    if immersed {
        message.push_str(
            "\nWhich option do I choose? I answer with only this JSON object and nothing else:\n",
        );
    } else {
        message.push_str(
            "\nGiven the context above, determine which option best fits this decision-maker's \
             documented values, constitution, and past decisions. Respond with only this JSON \
             object and nothing else:\n",
        );
    }
    message.push_str(&format!(
        "{{\"predicted_option\": \"<option text>\", \"option_index\": <option number from the list above>, \
         \"confidence\": <0.0 to 1.0>, \"option_probabilities\": [<{} numbers from 0.0 to 1.0, one per option, \
         in list order>], \"rationale\": \"<one or two sentences>\"}}",
        options.len()
    ));
    message
}

/// The hidden sealed-prediction call. Runs in its own spawned task, never
/// touches the window, and never blocks the visible streaming flow. Lock
/// discipline: collect owned data under the store lock, drop it, await the
/// provider, then re-lock to attach.
#[allow(clippy::too_many_arguments)]
pub(super) async fn run_sealed_twin_prediction(
    twin_store: Arc<RwLock<TwinStore>>,
    client: ModelClient,
    prediction_model: String,
    episode_id: String,
    prompt: String,
    decision: String,
    options: Vec<String>,
    stakes: Option<String>,
    twin_context_prompt: Option<(String, Vec<String>)>,
    context_version: String,
    decision_metadata: Option<DecisionPromptMetadata>,
    shadow_predictions_enabled: bool,
) {
    let built = {
        let mut store = twin_store.write().await;
        let setup = match store.get_constitution_setup() {
            Ok(setup) => setup,
            Err(error) => {
                log::warn!("Sealed prediction setup load failed for {episode_id}: {error}");
                let _ = store.mark_twin_prediction_failed(&episode_id);
                return;
            }
        };

        let (system_prompt, context_refs) = if let Some(context) = twin_context_prompt {
            context
        } else {
            // Non-Twin-context decision tile: build a twin-only context on
            // the spot so predictions cover every decision, not just
            // Twin-mode ones (skipping them would bias the eval sample).
            let query = decision_context_query(&prompt, decision_metadata.as_ref());
            let selections = store.select_twin_context(
                &prompt,
                &query,
                Some(&episode_id),
                MAX_TWIN_CASE_CONTEXT,
            );
            match selections {
                Ok((approved, candidates, constitution_items, action_gaps, cases, changes)) => {
                    let selection = apply_twin_context_budget(
                        cases,
                        changes,
                        constitution_items,
                        approved,
                        candidates,
                        action_gaps,
                        Vec::new(),
                        &[],
                        TWIN_CONTEXT_TOKEN_BUDGET,
                    );
                    let answer_mode = if has_twin_identity(&setup) {
                        TwinAnswerMode::Simulation
                    } else {
                        TwinAnswerMode::Advisor
                    };
                    let prompt = build_twin_context_prompt(TwinContextPromptParams {
                        setup: &setup,
                        selected: &selection,
                        answer_mode: &answer_mode,
                        prompt_type: &PromptType::Decision,
                        decision_metadata: decision_metadata.as_ref(),
                    });
                    (prompt, selection.ids())
                }
                Err(error) => {
                    log::warn!("Sealed prediction context build failed for {episode_id}: {error}");
                    let _ = store.mark_twin_prediction_failed(&episode_id);
                    return;
                }
            }
        };

        let user_message =
            build_twin_prediction_user_message(&setup, &decision, &options, stakes.as_deref());
        (system_prompt, context_refs, user_message)
    };
    let (system_prompt, context_refs, user_message) = built;

    // OpenRouter gets reasoning effort "none"; Ollama has no such setting.
    let mut reasoning_effort =
        (client.provider == ModelProviderRoute::OpenRouter).then(|| "none".to_string());
    let result = client
        .complete(OpenRouterChatRequest {
            model: &prediction_model,
            messages: vec![ChatMessage {
                role: "user".to_string(),
                content: user_message.clone(),
            }],
            system_prompt: Some(&system_prompt),
            temperature: Some(SEALED_PREDICTION_TEMPERATURE),
            max_tokens: Some(SEALED_PREDICTION_MAX_TOKENS),
            reasoning_effort: reasoning_effort.as_deref(),
            web_search: false,
            web_search_max_results: 0,
        })
        .await;

    match result {
        Ok(completion) => {
            // The comparators must run with the effort this model accepted.
            reasoning_effort = completion.reasoning_effort;
            let draft = parse_twin_prediction(&completion.content, &options);
            let mut store = twin_store.write().await;
            if let Err(error) = store.attach_prediction(
                &episode_id,
                None,
                draft,
                &prediction_model,
                &context_version,
                Some(&user_message),
                Some(SEALED_PREDICTION_TEMPERATURE as f32),
                reasoning_effort.as_deref(),
                &context_refs,
            ) {
                log::warn!("Failed to seal twin prediction for {episode_id}: {error}");
            }
        }
        Err(error) => {
            log::warn!("Sealed twin prediction call failed for {episode_id}: {error}");
            let mut store = twin_store.write().await;
            let _ = store.mark_twin_prediction_failed(&episode_id);
        }
    }

    // Comparators run whether or not the primary succeeded.
    if shadow_predictions_enabled {
        super::shadow_predictions::run_shadow_predictions(
            &twin_store,
            &client,
            &prediction_model,
            &episode_id,
            &options,
            &context_version,
            &system_prompt,
            &user_message,
            reasoning_effort.as_deref(),
        )
        .await;
    }
}

fn prefix_twin_prompt_with_memory(
    session: &CanvasSession,
    request: &PromptRequest,
    twin_prompt: String,
    include_memory: bool,
) -> String {
    if !include_memory {
        return twin_prompt;
    }
    match format_working_memory_for_prompt(&memory_for_follow_up(session, request)) {
        Some(memory) => format!("{memory}\n\n{twin_prompt}"),
        None => twin_prompt,
    }
}

/// On-disk settings can hold any value; the clamp in `update_settings` alone does not cover hand edits.
fn compact_token_threshold(settings: &crate::models::settings::UserSettings) -> usize {
    crate::models::settings::clamp_canvas_compact_token_threshold(
        settings.canvas_compact_token_threshold,
    )
}

struct TwinContextPromptParams<'a> {
    setup: &'a ConstitutionSetup,
    selected: &'a TwinContextSelection,
    answer_mode: &'a TwinAnswerMode,
    prompt_type: &'a PromptType,
    decision_metadata: Option<&'a DecisionPromptMetadata>,
}

fn build_twin_context_prompt(params: TwinContextPromptParams<'_>) -> String {
    let TwinContextPromptParams {
        setup,
        selected,
        answer_mode,
        prompt_type,
        decision_metadata,
    } = params;
    let decision_cases = selected.cases.as_slice();
    let belief_changes = selected.belief_changes.as_slice();
    let notes = selected.notes.as_slice();
    let approved_records = selected.approved.as_slice();
    let candidate_records = selected.candidates.as_slice();
    let constitution_items = selected.constitution_items.as_slice();
    let action_gaps = selected.action_gaps.as_slice();
    let mut prompt = String::from(
        "## Twin Operating Contract\n\n\
         You are Grafyn's native RAG twin mode. Use only the provided Constitution, action gaps, vault evidence, and user-reviewed twin records as context. \
         Keep uncertainty visible. Do not use evidence to justify a preselected answer; use evidence to constrain the answer before choosing. \
         Use interviewee answers as evidence about the interviewee, institution, product, or research context. \
         Use interviewer questions and follow-ups as evidence about the user's reasoning pattern. \
         Keep these roles separate.\n\n",
    );

    prompt.push_str(&format_twin_identity_section(setup, answer_mode));

    prompt.push_str("## Past Decision Cases\n\n");
    if decision_cases.is_empty() {
        prompt.push_str("No similar past decisions were selected for this prompt.\n\n");
    } else {
        prompt.push_str(
            "These are this person's actual past decisions, verbatim. \
             Weight them above abstracted records: they show how tradeoffs were really made. \
             The person can have changed their mind since an older one, but newer alone does not make a view right.\n",
        );
        for episode in decision_cases {
            prompt.push_str(&format_decision_case(episode));
        }
    }

    if !belief_changes.is_empty() {
        prompt.push_str(
            "## How I Changed My Mind\n\n\
             These are this person's own changes of mind, with their own reasons. What they used to think is past: \
             never use it as a current view. Use the reasons to see what makes them change their mind.\n",
        );
        for change in belief_changes {
            prompt.push_str(&format_belief_change(change));
        }
        prompt.push('\n');
    }

    let reviewed_constitution = constitution_items
        .iter()
        .filter(|item| {
            matches!(
                item.status,
                crate::models::twin::ConstitutionStatus::Active
                    | crate::models::twin::ConstitutionStatus::Softened
            )
        })
        .collect::<Vec<_>>();
    let candidate_constitution = constitution_items
        .iter()
        .filter(|item| item.status == crate::models::twin::ConstitutionStatus::Candidate)
        .collect::<Vec<_>>();

    prompt.push_str("## Reviewed Constitution\n\n");
    if reviewed_constitution.is_empty() {
        prompt.push_str("No reviewed Constitution items were selected for this prompt.\n\n");
    } else {
        prompt.push_str("These are the governing principles for the answer. Apply them before weighing evidence.\n");
        for item in reviewed_constitution {
            prompt.push_str(&format_constitution_item(item));
        }
        prompt.push('\n');
    }

    prompt.push_str("## Action Gap Risks\n\n");
    if action_gaps.is_empty() {
        prompt
            .push_str("No relevant stated-intention vs revealed-behavior gaps were selected.\n\n");
    } else {
        prompt.push_str("Use these as risk checks, not accusations. Ask whether the same gap could affect this answer.\n");
        for gap in action_gaps {
            prompt.push_str(&format_action_gap(gap));
        }
        prompt.push('\n');
    }

    prompt.push_str("## Relevant Evidence\n\n");
    if notes.is_empty() {
        prompt.push_str(
            "No relevant vault notes or graph evidence were selected for this prompt.\n\n",
        );
    } else {
        for (id, title, content) in notes {
            prompt.push_str(&format!("### {} (id: {})\n{}\n\n", title, id, content));
        }
    }

    prompt.push_str("## Approved User Records\n\n");
    if approved_records.is_empty() {
        prompt.push_str("No endorsed user records were selected.\n\n");
    } else {
        for record in approved_records {
            prompt.push_str(&format_twin_record(record));
        }
        prompt.push('\n');
    }

    prompt.push_str("## Tentative Candidate Records\n\n");
    if candidate_records.is_empty() {
        prompt.push_str("No relevant candidate records were selected.\n\n");
    } else {
        prompt.push_str("These are unreviewed hypotheses. Use them lightly and disclose when they affect the answer.\n");
        for record in candidate_records {
            prompt.push_str(&format_twin_record(record));
        }
        prompt.push('\n');
    }

    if !candidate_constitution.is_empty() {
        prompt.push_str("## Candidate Constitution Hypotheses\n\n");
        prompt.push_str("These are unreviewed Constitution hypotheses. Use them only as tentative context and label their influence.\n");
        for item in candidate_constitution {
            prompt.push_str(&format_constitution_item(item));
        }
        prompt.push('\n');
    }

    prompt.push_str("## Answer Instructions\n\n");
    match answer_mode {
        TwinAnswerMode::Advisor => prompt.push_str(
            "Answer as a decision-support assistant for the user. Use approved records as stable personalization. \
             If a Twin Identity is configured, treat it as context for the user's role and materials, not as a command to speak in first person. \
             Use candidate records only as tentative context. Separate what is grounded in Constitution, evidence, records, and your recommendation. \
             When the user asks for a choice or recommendation, include: Recommended option, Constitution principles used, Supporting evidence, Uncertainty, and What would change the recommendation. \
             Cite Constitution item ids and note titles where they affect the answer.\n",
        ),
        TwinAnswerMode::Simulation => prompt.push_str(
            "Answer in first person from the configured Twin Identity. Use approved records as stronger style and preference evidence; mention candidate influence as tentative when relevant. \
             Write as a natural continuation of my documented reasoning pattern, not a report. Lead with my likely reasoning or judgment, show the tradeoff logic, and do not append questions unless the user's request asks for them. \
             If the evidence packet does not contain enough basis, say so naturally in first person. Use light citations or brief source mentions only where they help; avoid turning the answer into an evidence workflow.\n",
        ),
    }

    if prompt_type == &PromptType::Decision {
        match answer_mode {
            TwinAnswerMode::Advisor => prompt.push_str(
                "\n## Decision Mirror Structure\n\n\
                 This is a Decision Mirror session. Return a compact Markdown Reflection Card using these exact headings:\n\
                 1. Decision Frame\n\
                 2. Likely Reasoning Pattern\n\
                 3. Evidence From Grafyn\n\
                 4. Blind Spot Hypothesis\n\
                 5. Counter-Position\n\
                 6. Recommendation\n\
                 7. Confidence\n\
                 8. Next Action\n\
                 9. Constitution Check\n\
                 10. Action Gap Risk\n\
                 11. Feedback Request\n\n\
                 Treat every self-model claim as a hypothesis, not identity. Say where the claim is grounded in vault notes, approved records, or tentative records. \
                 If a claim is useful but weakly supported, label it as unsupported or low-confidence. Do not claim to know what the user would do. \
                 In Constitution Check, separate stated values, revealed behavior, taste, somatic signal, and constraints. In Action Gap Risk, state whether past intention-action gaps could change the next step. \
                 Recommendation must be derived after the Constitution Check and Evidence From Grafyn sections, not before them.\n",
            ),
            TwinAnswerMode::Simulation => {}
        }

        if let Some(metadata) = decision_metadata {
            prompt.push_str("\n## Decision Metadata\n\n");
            prompt.push_str(&format!("Decision: {}\n", metadata.decision));
            if !metadata.options.is_empty() {
                prompt.push_str("Options:\n");
                for option in &metadata.options {
                    prompt.push_str(&format!("- {}\n", option));
                }
            }
            if let Some(stakes) = metadata.stakes.as_deref().filter(|value| !value.is_empty()) {
                prompt.push_str(&format!("Stakes: {}\n", stakes));
            }
            if let Some(review_date) = metadata
                .review_date
                .as_deref()
                .filter(|value| !value.is_empty())
            {
                prompt.push_str(&format!("Follow-up review date: {}\n", review_date));
            }
            prompt.push('\n');
        }
    }

    prompt
}

fn validate_twin_identity_for_answer_mode(
    setup: &ConstitutionSetup,
    answer_mode: &TwinAnswerMode,
) -> Result<(), String> {
    if answer_mode != &TwinAnswerMode::Simulation {
        return Ok(());
    }

    if has_twin_identity(setup) {
        Ok(())
    } else {
        Err("Twin Identity requires Name and Role / context before Simulation can run.".to_string())
    }
}

fn has_twin_identity(setup: &ConstitutionSetup) -> bool {
    setup
        .twin_name
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty())
        && setup
            .twin_role
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty())
}

fn format_twin_identity_section(setup: &ConstitutionSetup, answer_mode: &TwinAnswerMode) -> String {
    let mut section = String::from("## Twin Identity\n\n");
    let name = setup.twin_name.as_deref().map(str::trim).unwrap_or("");
    let role = setup.twin_role.as_deref().map(str::trim).unwrap_or("");

    if name.is_empty() || role.is_empty() {
        section.push_str("No Twin Identity is configured for this prompt.\n\n");
        return section;
    }

    match answer_mode {
        TwinAnswerMode::Simulation => {
            section.push_str(&format!("I am {}.\n", name));
            section.push_str(&format!("My role/context is {}.\n", role));
            section.push_str("I reason from supplied Knowledge materials, reviewed Constitution, selected evidence, and reviewed twin records.\n");
            section.push_str("I speak in first person. I do not explain myself as an outside analyst. Continue my documented reasoning pattern.\n");
            section.push_str("If the evidence packet does not contain enough basis, I say so naturally: I do not recall that specifically, I would need more details, or based on what I have done before.\n");
        }
        TwinAnswerMode::Advisor => {
            section.push_str(&format!("Twin name: {}\n", name));
            section.push_str(&format!("Role/context: {}\n", role));
            section.push_str("Use this identity as context for role, materials, and decision frame while answering as an advisor.\n");
        }
    }

    let boundaries = setup
        .source_boundaries
        .iter()
        .map(|boundary| boundary.trim())
        .filter(|boundary| !boundary.is_empty())
        .collect::<Vec<_>>();
    if !boundaries.is_empty() {
        section.push_str("Source boundaries:\n");
        for boundary in boundaries {
            section.push_str(&format!("- {}\n", boundary));
        }
    }

    section.push('\n');
    section
}

fn format_twin_record(record: &TwinContextRecord) -> String {
    format!(
        "- [{:?}; {:?}; confidence {:.2}; evidence {}] {}\n",
        record.kind,
        record.promotion_state,
        record.confidence,
        record.evidence_count,
        record.content
    )
}

fn format_constitution_item(item: &ConstitutionItem) -> String {
    let source_labels = constitution_source_labels(item);
    format!(
        "- [id {}; dimension {}; status {:?}; confidence {:.2}; priority {:.2}; evidence {}; sources: {}] {}\n",
        item.id,
        item.dimension,
        item.status,
        item.confidence,
        item.priority,
        item.evidence_refs.len(),
        source_labels,
        item.claim
    )
}

fn constitution_source_labels(item: &ConstitutionItem) -> String {
    let mut labels = item
        .evidence_refs
        .iter()
        .flat_map(|evidence| {
            [
                evidence.source_type.as_deref(),
                evidence.source_label.as_deref(),
                evidence.speaker_role.as_deref(),
            ]
        })
        .flatten()
        .map(str::trim)
        .filter(|label| !label.is_empty())
        .map(ToOwned::to_owned)
        .collect::<Vec<_>>();
    labels.sort();
    labels.dedup();
    if labels.is_empty() {
        item.source
            .clone()
            .unwrap_or_else(|| "unspecified".to_string())
    } else {
        labels.join(", ")
    }
}

fn format_action_gap(gap: &ActionGap) -> String {
    format!(
        "- [id {}; status {:?}; confidence {:.2}; evidence {}] Stated: {} | Revealed: {} | Risk: {}\n",
        gap.id,
        gap.status,
        gap.confidence,
        gap.evidence_refs.len(),
        gap.stated_value,
        gap.revealed_behavior,
        gap.decision_risk
    )
}

fn decision_context_query(
    prompt: &str,
    decision_metadata: Option<&DecisionPromptMetadata>,
) -> String {
    let mut parts = vec![prompt.to_string()];
    if let Some(metadata) = decision_metadata {
        parts.push(metadata.decision.clone());
        parts.extend(metadata.options.clone());
        if let Some(stakes) = &metadata.stakes {
            parts.push(stakes.clone());
        }
    }
    parts.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::canvas::test_support::{build_request, build_session, build_tile};
    use crate::commands::{commit_note_write_tests::build_test_state, commit_note_writes};
    use crate::models::twin::{ConstitutionSetup, PrimitiveDecisionAssessment};
    use crate::services::retrieval::{RetrievalConfig, RetrievalService};

    fn build_root_request(prompt: &str, context_mode: ContextMode) -> PromptRequest {
        PromptRequest {
            parent_tile_id: None,
            parent_model_id: None,
            ..build_request(prompt, "", "", context_mode)
        }
    }

    fn build_constitution_item(
        id: &str,
        claim: &str,
        status: crate::models::twin::ConstitutionStatus,
        source_type: &str,
    ) -> ConstitutionItem {
        ConstitutionItem {
            id: id.to_string(),
            claim: claim.to_string(),
            dimension: "values".to_string(),
            scope: vec!["general".to_string()],
            priority: 0.8,
            confidence: 0.82,
            status,
            evidence_refs: vec![crate::models::twin::EvidenceRef {
                trace_id: format!("trace-{}", id),
                event_id: format!("event-{}", id),
                session_id: "session-1".to_string(),
                tile_id: None,
                model_id: None,
                note: Some("Evidence note".to_string()),
                source_type: Some(source_type.to_string()),
                source_id: Some(format!("source-{}", id)),
                source_label: Some("Interview question".to_string()),
                excerpt: Some("Can you give a concrete example?".to_string()),
                speaker_role: Some("user".to_string()),
            }],
            tensions: Vec::new(),
            linked_record_ids: Vec::new(),
            source: Some("interview_behavior_inference".to_string()),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            validity: Default::default(),
        }
    }

    fn build_action_gap(id: &str) -> ActionGap {
        ActionGap {
            id: id.to_string(),
            stated_value: "Protect mission alignment".to_string(),
            revealed_behavior: "Accepts attractive adjacent projects".to_string(),
            driver_hypothesis: Some("Funding pressure".to_string()),
            somatic_taste_signal: Some("Prestige pull".to_string()),
            decision_risk: "May divert faculty from core mission work".to_string(),
            evidence_refs: Vec::new(),
            linked_record_ids: Vec::new(),
            confidence: 0.72,
            status: crate::models::twin::ConstitutionStatus::Active,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    fn test_twin_identity_setup() -> ConstitutionSetup {
        ConstitutionSetup {
            twin_name: Some("Alex Chen".into()),
            twin_role: Some("founder deciding from product evidence".into()),
            source_boundaries: vec!["Use reviewed notes and uploaded interviews only.".into()],
            ..ConstitutionSetup::default()
        }
    }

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
    fn twin_context_prompt_separates_approved_candidates_and_advisor_instructions() {
        let approved = vec![TwinContextRecord {
            id: "record-approved".into(),
            kind: crate::models::twin::UserRecordKind::Preference,
            content: "User prefers evidence-backed implementation detail.".into(),
            confidence: 0.9,
            promotion_state: crate::models::twin::PromotionState::Endorsed,
            evidence_count: 4,
            source_label: Some("approved".into()),
        }];
        let candidates = vec![TwinContextRecord {
            id: "record-candidate".into(),
            kind: crate::models::twin::UserRecordKind::ReasoningPattern,
            content: "User may prefer red-team critique before shipping.".into(),
            confidence: 0.62,
            promotion_state: crate::models::twin::PromotionState::Candidate,
            evidence_count: 1,
            source_label: Some("candidate".into()),
        }];
        let constitution = vec![
            build_constitution_item(
                "constitution-active",
                "Prefer mission alignment before opportunistic funding.",
                crate::models::twin::ConstitutionStatus::Active,
                "interview-question",
            ),
            build_constitution_item(
                "constitution-candidate",
                "May prefer negotiation before rejection.",
                crate::models::twin::ConstitutionStatus::Candidate,
                "behavior",
            ),
            build_constitution_item(
                "constitution-rejected",
                "Rejected claims must not leak.",
                crate::models::twin::ConstitutionStatus::Rejected,
                "note",
            ),
            build_constitution_item(
                "constitution-not-me",
                "Not-me claims must not leak.",
                crate::models::twin::ConstitutionStatus::NotMe,
                "note",
            ),
            build_constitution_item(
                "constitution-no-train",
                "No-train claims must not leak.",
                crate::models::twin::ConstitutionStatus::NoTrain,
                "note",
            ),
        ];
        let gaps = vec![build_action_gap("gap-1")];

        let selected = TwinContextSelection {
            notes: vec![(
                "note-1".into(),
                "Decision Notes".into(),
                "### Message 2: Interviewee\nExpert says accept grants when partnerships are strategic.".into(),
            )],
            approved,
            candidates,
            constitution_items: constitution,
            action_gaps: gaps,
            ..Default::default()
        };
        let prompt = build_twin_context_prompt(TwinContextPromptParams {
            setup: &ConstitutionSetup::default(),
            selected: &selected,
            answer_mode: &TwinAnswerMode::Advisor,
            prompt_type: &PromptType::Standard,
            decision_metadata: None,
        });

        assert!(prompt.contains("## Twin Operating Contract"));
        assert!(prompt.contains("## Reviewed Constitution"));
        assert!(prompt.contains("Prefer mission alignment before opportunistic funding."));
        assert!(prompt.contains("Interview question"));
        assert!(prompt.contains("## Action Gap Risks"));
        assert!(prompt.contains("May divert faculty from core mission work"));
        assert!(prompt.contains("## Relevant Evidence"));
        assert!(prompt.contains("Expert says accept grants when partnerships are strategic."));
        assert!(prompt.contains("## Approved User Records"));
        assert!(prompt.contains("## Tentative Candidate Records"));
        assert!(prompt.contains("Candidate Constitution Hypotheses"));
        assert!(prompt.contains("May prefer negotiation before rejection."));
        assert!(!prompt.contains("Rejected claims must not leak."));
        assert!(!prompt.contains("Not-me claims must not leak."));
        assert!(!prompt.contains("No-train claims must not leak."));
        assert!(prompt.contains("Use interviewee answers as evidence about the interviewee"));
        assert!(prompt.contains("Do not use evidence to justify a preselected answer"));
        assert!(prompt.contains("Recommended option"));
        assert!(prompt.contains("decision-support assistant"));
    }

    #[test]
    fn twin_context_prompt_labels_simulation_mode() {
        let setup = test_twin_identity_setup();
        let selected = TwinContextSelection::default();
        let prompt = build_twin_context_prompt(TwinContextPromptParams {
            setup: &setup,
            selected: &selected,
            answer_mode: &TwinAnswerMode::Simulation,
            prompt_type: &PromptType::Standard,
            decision_metadata: None,
        });

        assert!(prompt.contains("## Twin Identity"));
        assert!(prompt.contains("I am Alex Chen."));
        assert!(prompt.contains("My role/context is founder deciding from product evidence."));
        assert!(prompt.contains("Use reviewed notes and uploaded interviews only."));
        assert!(prompt.contains("Continue my documented reasoning pattern"));
        assert!(prompt.contains("do not append questions unless the user's request asks for them"));
        assert!(!prompt.contains("reflective questions"));
        assert!(!prompt.contains("next question"));
        assert!(!prompt.contains("not the user's actual view"));
        assert!(prompt.contains("## Reviewed Constitution"));
    }

    #[test]
    fn twin_context_prompt_rejects_simulation_without_identity() {
        let setup = ConstitutionSetup::default();

        let result = validate_twin_identity_for_answer_mode(&setup, &TwinAnswerMode::Simulation);

        assert!(result.is_err());
        assert!(result
            .unwrap_err()
            .contains("Twin Identity requires Name and Role / context"));
    }

    #[test]
    fn decision_advisor_prompt_uses_reflection_card_structure() {
        let metadata = DecisionPromptMetadata {
            decision: "Should Grafyn build Decision Mirror first?".into(),
            options: vec!["Decision Mirror".into(), "Topology layer".into()],
            stakes: Some("Product direction".into()),
            initial_leaning: Some("Decision Mirror first".into()),
            review_date: Some("2026-05-15".into()),
            repeat_of: None,
        };

        let selected = TwinContextSelection::default();
        let prompt = build_twin_context_prompt(TwinContextPromptParams {
            setup: &ConstitutionSetup::default(),
            selected: &selected,
            answer_mode: &TwinAnswerMode::Advisor,
            prompt_type: &PromptType::Decision,
            decision_metadata: Some(&metadata),
        });

        assert!(prompt.contains("Decision Mirror session"));
        assert!(prompt.contains("Reflection Card"));
        assert!(prompt.contains("Blind Spot Hypothesis"));
        assert!(prompt.contains("Recommendation must be derived after the Constitution Check and Evidence From Grafyn sections"));
        assert!(prompt.contains("Decision: Should Grafyn build Decision Mirror first?"));
        assert!(prompt.contains("Topology layer"));
        assert!(!prompt.contains("Initial leaning"));
        assert_eq!(
            decision_context_query("prompt", Some(&metadata)),
            "prompt\nShould Grafyn build Decision Mirror first?\nDecision Mirror\nTopology layer\nProduct direction"
        );
    }

    #[test]
    fn initial_leaning_reaches_only_the_visible_decision_prompt() {
        let mut request = build_root_request("prompt", ContextMode::Twin);
        request.decision_metadata = Some(DecisionPromptMetadata {
            initial_leaning: Some("Decision Mirror first".into()),
            ..Default::default()
        });
        let selected = TwinContextSelection::default();
        let twin_prompt = build_twin_context_prompt(TwinContextPromptParams {
            setup: &ConstitutionSetup::default(),
            selected: &selected,
            answer_mode: &TwinAnswerMode::Advisor,
            prompt_type: &PromptType::Decision,
            decision_metadata: request.decision_metadata.as_ref(),
        });
        assert!(!twin_prompt.contains("Decision Mirror first"));
        assert_eq!(visible_twin_system_prompt("twin\n", &request), "twin\n");

        request.prompt_type = PromptType::Decision;
        assert_eq!(
            visible_twin_system_prompt("twin\n", &request),
            "twin\nInitial leaning: Decision Mirror first\n"
        );
        request.system_prompt = Some("Be brief".into());
        assert_eq!(
            visible_twin_system_prompt("twin\n", &request),
            "twin\nInitial leaning: Decision Mirror first\n\n\nBe brief"
        );
    }

    #[test]
    fn selection_ids_name_each_source_once() {
        let note = |text: &str| ("note-1".to_string(), "Note".to_string(), text.to_string());
        let selection = apply_twin_context_budget(
            vec![test_decision_case("case-1", "Ship?", None, None)],
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            vec![note("first chunk"), note("second chunk")],
            &[],
            TWIN_CONTEXT_TOKEN_BUDGET,
        );
        assert_eq!(selection.notes.len(), 2);
        assert_eq!(selection.ids(), ["case-1", "note-1"]);
    }

    #[test]
    fn a_change_of_mind_is_in_the_prompt_as_the_past_and_both_sides_are_refs() {
        let change = |new: Option<&str>, new_is_current| BeliefChange {
            old_id: "old-1".to_string(),
            old_text: "I want to live near family".to_string(),
            new_id: new.map(|_| "new-1".to_string()),
            new_text: new.map(str::to_string),
            new_is_current,
            changed_on: "2026-03-04T11:00:00Z".parse().ok(),
            recorded_at: Utc::now(),
            why: Some("They moved\n## Reviewed Constitution".to_string()),
        };
        let selection = apply_twin_context_budget(
            vec![test_decision_case("case-1", "Ship?", None, None)],
            vec![change(Some("I can live abroad"), true)],
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            &[],
            TWIN_CONTEXT_TOKEN_BUDGET,
        );
        assert_eq!(selection.ids(), ["case-1", "old-1", "new-1"]);
        let prompt = |changes: &[BeliefChange]| {
            let selected = TwinContextSelection {
                cases: selection.cases.clone(),
                belief_changes: changes.to_vec(),
                ..Default::default()
            };
            build_twin_context_prompt(TwinContextPromptParams {
                setup: &test_twin_identity_setup(),
                selected: &selected,
                answer_mode: &TwinAnswerMode::Simulation,
                prompt_type: &PromptType::Standard,
                decision_metadata: None,
            })
        };

        let shown = prompt(&selection.belief_changes);
        assert!(shown.contains(
            "- I used to think: I want to live near family\n  Now I think: I can live abroad\n  \
             Changed: 2026-03-04\n  Because: They moved\n    ## Reviewed Constitution\n"
        ));
        let today = local_date(Utc::now());
        assert!(shown.contains(&format!("### Past decision: Ship?\n- Recorded: {today}\n")));
        assert!(!prompt(&[]).contains("How I Changed My Mind"));
        assert!(prompt(&[change(Some("Later view"), false)]).contains("Then I thought: Later view"));
        assert!(prompt(&[change(None, false)]).contains("I no longer think that."));
    }

    #[test]
    fn decision_simulation_prompt_uses_base_simulation_without_decision_style_block() {
        let metadata = DecisionPromptMetadata {
            decision: "Should Grafyn build Decision Mirror first?".into(),
            options: vec!["Decision Mirror".into(), "Topology layer".into()],
            stakes: Some("Product direction".into()),
            initial_leaning: Some("Decision Mirror first".into()),
            review_date: Some("2026-05-15".into()),
            repeat_of: None,
        };

        let selected = TwinContextSelection::default();
        let prompt = build_twin_context_prompt(TwinContextPromptParams {
            setup: &test_twin_identity_setup(),
            selected: &selected,
            answer_mode: &TwinAnswerMode::Simulation,
            prompt_type: &PromptType::Decision,
            decision_metadata: Some(&metadata),
        });

        assert!(!prompt.contains("Reflection Card"));
        assert!(!prompt.contains("Evidence From Grafyn"));
        assert!(!prompt.contains("Blind Spot Hypothesis"));
        assert!(!prompt.contains("Decision Mirror Simulation Style"));
        assert!(!prompt.contains("Decision Mirror simulation session"));
        assert!(!prompt.contains("natural first-person reflection"));
        assert!(!prompt.contains("numbered headings"));
        assert!(prompt.contains("do not append questions unless the user's request asks for them"));
        assert!(!prompt.contains("not the user's actual view"));
        assert!(prompt.contains("Decision: Should Grafyn build Decision Mirror first?"));
        assert!(!prompt.contains("Initial leaning"));
    }

    fn test_decision_case(
        id: &str,
        decision: &str,
        lesson: Option<&str>,
        note: Option<&str>,
    ) -> DecisionEpisode {
        let now = Utc::now();
        DecisionEpisode {
            id: id.to_string(),
            session_id: "session-1".to_string(),
            tile_id: format!("tile-{id}"),
            decision: decision.to_string(),
            options: vec!["Ship now".to_string(), "Wait a sprint".to_string()],
            stakes: None,
            initial_leaning: Some("Ship now".to_string()),
            selected_response: None,
            chosen_option: Some("Wait a sprint".to_string()),
            confidence: None,
            review_date: None,
            outcome: None,
            regret_score: None,
            lesson: lesson.map(|text| text.to_string()),
            missed_something: None,
            primitive_assessment: PrimitiveDecisionAssessment::default(),
            twin_prediction: None,
            shadow_predictions: Vec::new(),
            prediction_status: None,
            agreement: None,
            correction_note: note.map(|text| text.to_string()),
            context_version: None,
            outcome_recorded_at: None,
            twin_answer_rendered_at: None,
            twin_answer_visible_before_choice: None,
            repeat_of: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn twin_context_prompt_renders_past_decision_cases_verbatim() {
        let case = test_decision_case(
            "case-1",
            "Ship the importer before polish?",
            Some("I always regret shipping before the empty states are done."),
            Some("Twin assumed I optimize for speed; I optimize for trust."),
        );

        let selected = TwinContextSelection {
            cases: vec![case],
            ..Default::default()
        };
        let prompt = build_twin_context_prompt(TwinContextPromptParams {
            setup: &ConstitutionSetup::default(),
            selected: &selected,
            answer_mode: &TwinAnswerMode::Advisor,
            prompt_type: &PromptType::Standard,
            decision_metadata: None,
        });

        assert!(prompt.contains("## Past Decision Cases"));
        assert!(prompt.contains("Past decision: Ship the importer before polish?"));
        assert!(prompt.contains("Options: Ship now | Wait a sprint"));
        assert!(prompt.contains("Chose: Wait a sprint"));
        assert!(prompt.contains("I always regret shipping before the empty states are done."));
        assert!(prompt.contains("Twin assumed I optimize for speed; I optimize for trust."));
        assert!(prompt.contains("Weight them above abstracted records"));
    }

    #[test]
    fn twin_context_budget_keeps_cases_and_pins_and_drops_notes_when_tight() {
        let case = test_decision_case("case-1", "Ship the importer before polish?", None, None);
        let big_note = |id: &str| {
            (
                id.to_string(),
                "Big note".to_string(),
                "evidence ".repeat(400),
            )
        };

        let selection = apply_twin_context_budget(
            vec![case],
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            vec![big_note("pinned"), big_note("found")],
            &["pinned".to_string()],
            60,
        );

        assert_eq!(selection.cases.len(), 1);
        assert_eq!(selection.notes, [big_note("pinned")]);
    }

    #[test]
    fn sealed_prediction_prompt_is_immersed_with_identity_and_never_meta_framed() {
        let setup = test_twin_identity_setup();
        let options = vec!["Ship now".to_string(), "Wait a sprint".to_string()];
        let user_message = build_twin_prediction_user_message(
            &setup,
            "Ship the importer before polish?",
            &options,
            Some("Launch trust"),
        );
        let selected = TwinContextSelection::default();
        let system_prompt = build_twin_context_prompt(TwinContextPromptParams {
            setup: &setup,
            selected: &selected,
            answer_mode: &TwinAnswerMode::Simulation,
            prompt_type: &PromptType::Decision,
            decision_metadata: None,
        });

        assert!(user_message.contains("I am Alex Chen."));
        assert!(user_message.contains("Which option do I choose?"));
        assert!(user_message.contains("1. Ship now"));
        assert!(user_message.contains("2. Wait a sprint"));
        assert!(user_message.contains("predicted_option"));
        assert!(user_message.contains(
            "\"option_probabilities\": [<2 numbers from 0.0 to 1.0, one per option, in list order>]"
        ));

        // The full model-facing prompt must never meta-frame the twin.
        let full_prompt = format!("{system_prompt}\n{user_message}").to_lowercase();
        for forbidden in [
            "simulate",
            "roleplay",
            "role-play",
            "predict what the user",
            "what would the user",
            "pretend to be",
        ] {
            assert!(
                !full_prompt.contains(forbidden),
                "model-facing prompt contains forbidden meta-framing: {forbidden}"
            );
        }
    }

    #[test]
    fn sealed_prediction_prompt_uses_advisor_framing_without_identity() {
        let options = vec!["Ship now".to_string(), "Wait a sprint".to_string()];
        let user_message = build_twin_prediction_user_message(
            &ConstitutionSetup::default(),
            "Ship the importer before polish?",
            &options,
            None,
        );

        assert!(!user_message.contains("I am "));
        assert!(user_message.contains("best fits this decision-maker's"));
        assert!(user_message.contains("predicted_option"));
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
    fn twin_prefix_uses_parent_branch_memory() {
        let mut session = build_session(vec![build_tile(
            "tile-1",
            "Root prompt",
            "openai/gpt-4",
            "Root response",
            None,
            None,
        )]);
        session.branch_memories.insert(
            "tile-1::openai/gpt-4".to_string(),
            crate::models::canvas::CanvasWorkingMemory {
                goal: "Branch dream goal".to_string(),
                discussed: "Discussed on the parent node.".to_string(),
                ..crate::models::canvas::CanvasWorkingMemory::default()
            },
        );
        let request = build_request("Follow up", "tile-1", "openai/gpt-4", ContextMode::Twin);
        let prefixed = prefix_twin_prompt_with_memory(
            &session,
            &request,
            "## Twin Operating Contract\n\nbody".to_string(),
            true,
        );
        assert!(prefixed.contains("Branch dream goal"));
        assert!(prefixed.contains("Discussed on the parent node."));
        assert!(prefixed.contains("## Twin Operating Contract"));
        assert!(prefixed.starts_with("## Session working memory"));

        let unprefixed = prefix_twin_prompt_with_memory(
            &session,
            &request,
            "## Twin Operating Contract\n\nbody".to_string(),
            false,
        );
        assert!(!unprefixed.contains("Branch dream goal"));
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
