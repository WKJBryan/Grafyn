//! The twin system prompt: what is selected for it, the token budget, and its text.

use super::context::{truncate_note_context_content, PromptNote};
use super::working_memory::{format_working_memory_for_prompt, memory_for_follow_up};
use crate::models::canvas::{
    CanvasSession, DecisionPromptMetadata, PromptRequest, PromptType, TwinAnswerMode,
};
use crate::models::twin::{
    ActionGap, BeliefChange, CaseQuote, ConstitutionItem, ConstitutionSetup, DecisionEpisode,
    LearnedCase, PastCase, RecordedPick, TwinContextRecord,
};
use crate::services::texttiling::estimate_tokens;
use chrono::{DateTime, Local, Utc};
use std::collections::HashSet;

pub(super) const TWIN_CONTEXT_VERSION: &str = "ctx-v5-learned-cases";
pub(super) const TWIN_CONTEXT_TOKEN_BUDGET: usize = 4000;
pub(super) const MAX_TWIN_CASE_CONTEXT: usize = 5;
const TWIN_CASE_FIELD_MAX_CHARS: usize = 800;
const TWIN_CASE_CORRECTION_MAX_CHARS: usize = 500;

/// The initial leaning goes only here, and the branch memory only into the prompt passed in:
/// inside the twin prompt they would give the sealed prediction part of the answer.
pub(super) fn visible_twin_system_prompt(twin_prompt: &str, request: &PromptRequest) -> String {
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
    if let Some(reason) = episode.choice_reason.as_deref() {
        case.push_str(&format!("- Reason (verbatim): {}\n", case_field(reason)));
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

/// Indented, so that no later line looks like an entry or a heading of its own.
fn case_field(text: &str) -> String {
    truncate_note_context_content(text.trim(), TWIN_CASE_FIELD_MAX_CHARS).replace('\n', "\n    ")
}

/// The words of others carry their name: this person never wrote them.
fn format_quote(quote: &CaseQuote) -> String {
    let text = case_field(&quote.text);
    let text = match &quote.speaker {
        Some(speaker) => format!("{text} (written by {speaker})"),
        None => text,
    };
    match quote.question {
        Some(index) => format!("Answer to question {}: {text}", index + 1),
        None => text,
    }
}

/// With numbers when the answers of a ranking are to different questions.
fn format_situation(case: &LearnedCase) -> String {
    let is_numbered = case.picked.iter().any(|quote| quote.question.is_some());
    let quotes = case.situation.iter().map(format_quote).enumerate();
    let quotes = quotes.map(|(index, quote)| match is_numbered {
        true => format!("Question {}: {quote}", index + 1),
        false => quote,
    });
    quotes.collect::<Vec<_>>().join(" | ")
}

fn format_quotes(quotes: &[CaseQuote]) -> String {
    let quotes = quotes.iter().map(format_quote);
    quotes.collect::<Vec<_>>().join(" | ")
}

fn format_learned_case(case: &LearnedCase) -> String {
    let mut text = format!(
        "### Past choice in a chat\n- Recorded: {}\n",
        local_date(case.decided_at)
    );
    let pick = match case.pick {
        RecordedPick::DebateSide if case.picked.is_empty() => "Convinced by neither side",
        RecordedPick::DebateSide => "Was convinced by this side",
        RecordedPick::MatchesMe => "Said that this answer matches them",
        RecordedPick::NotMe => "Said that this answer does not match them",
        RecordedPick::Ranking => "Ranked these answers, best first",
    };
    if !case.situation.is_empty() {
        text.push_str(&format!("- Situation: {}\n", format_situation(case)));
    }
    for (label, quotes) in [
        ("Options", &case.options),
        (pick, &case.picked),
        ("Reason (verbatim)", &case.reasons),
    ] {
        if !quotes.is_empty() {
            text.push_str(&format!("- {label}: {}\n", format_quotes(quotes)));
        } else if label == pick {
            text.push_str(&format!("- {label}\n"));
        }
    }
    text.push('\n');
    text
}

fn format_past_case(case: &PastCase) -> String {
    match case {
        PastCase::Decision(episode) => format_decision_case(episode),
        PastCase::Learned(case) => format_learned_case(case),
    }
}

fn format_belief_change(change: &BeliefChange) -> String {
    let mut text = format!("- I used to think: {}\n", case_field(&change.old_text));
    match &change.new_text {
        Some(new) if change.new_is_current => {
            text.push_str(&format!("  Now I think: {}\n", case_field(new)));
        }
        Some(new) => text.push_str(&format!("  Then I thought: {}\n", case_field(new))),
        None => text.push_str("  I no longer think that.\n"),
    }
    if let Some(changed_on) = change.changed_on {
        text.push_str(&format!("  Changed: {}\n", local_date(changed_on)));
    }
    if let Some(why) = &change.why {
        text.push_str(&format!("  Because: {}\n", case_field(why)));
    }
    text
}

/// Both sides of every change, because the prompt quotes both.
pub(super) fn belief_change_ids(changes: &[BeliefChange]) -> impl Iterator<Item = String> + '_ {
    changes
        .iter()
        .flat_map(|change| std::iter::once(&change.old_id).chain(&change.new_id))
        .cloned()
}

#[derive(Clone, Default)]
pub(super) struct TwinContextSelection {
    pub(super) cases: Vec<PastCase>,
    pub(super) belief_changes: Vec<BeliefChange>,
    pub(super) constitution_items: Vec<ConstitutionItem>,
    pub(super) approved: Vec<TwinContextRecord>,
    pub(super) candidates: Vec<TwinContextRecord>,
    pub(super) action_gaps: Vec<ActionGap>,
    pub(super) notes: Vec<PromptNote>,
}

impl TwinContextSelection {
    /// Ids of everything selected, stored on the sealed prediction. Several chunks can share a note.
    pub(super) fn ids(&self) -> Vec<String> {
        let mut ids = Vec::new();
        ids.extend(self.cases.iter().map(|case| case.id().to_string()));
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
pub(super) fn apply_twin_context_budget(
    cases: Vec<PastCase>,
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
        .filter(|case| take_within_budget(estimate_tokens(&format_past_case(case))))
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

pub(super) fn prefix_twin_prompt_with_memory(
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

pub(super) struct TwinContextPromptParams<'a> {
    pub(super) setup: &'a ConstitutionSetup,
    pub(super) selected: &'a TwinContextSelection,
    pub(super) answer_mode: &'a TwinAnswerMode,
    pub(super) prompt_type: &'a PromptType,
    pub(super) decision_metadata: Option<&'a DecisionPromptMetadata>,
}

pub(super) fn build_twin_context_prompt(params: TwinContextPromptParams<'_>) -> String {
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
        for case in decision_cases {
            prompt.push_str(&format_past_case(case));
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

pub(super) fn validate_twin_identity_for_answer_mode(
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

pub(super) fn has_twin_identity(setup: &ConstitutionSetup) -> bool {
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

pub(super) fn decision_context_query(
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
    use crate::commands::canvas::test_support::{
        build_request, build_root_request, build_session, build_tile, test_twin_identity_setup,
    };
    use crate::models::canvas::ContextMode;
    use crate::models::twin::{PrimitiveDecisionAssessment, PromotionState};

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
    ) -> PastCase {
        let now = Utc::now();
        PastCase::Decision(Box::new(DecisionEpisode {
            id: id.to_string(),
            session_id: "session-1".to_string(),
            tile_id: format!("tile-{id}"),
            decision: decision.to_string(),
            options: vec!["Ship now".to_string(), "Wait a sprint".to_string()],
            stakes: None,
            initial_leaning: Some("Ship now".to_string()),
            selected_response: None,
            chosen_option: Some("Wait a sprint".to_string()),
            choice_reason: Some("The empty states confuse people.".to_string()),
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
        }))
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
        assert!(prompt.contains("- Reason (verbatim): The empty states confuse people.\n"));
        assert!(prompt.contains("I always regret shipping before the empty states are done."));
        assert!(prompt.contains("Twin assumed I optimize for speed; I optimize for trust."));
        assert!(prompt.contains("Weight them above abstracted records"));
    }

    #[test]
    fn a_learned_case_in_the_prompt_says_whose_words_are_whose() {
        let mine = |text: &str| CaseQuote {
            text: text.to_string(),
            speaker: None,
            ..Default::default()
        };
        let from_model = |text: &str| CaseQuote {
            text: text.to_string(),
            speaker: Some("Model A".to_string()),
            ..Default::default()
        };
        let now = Utc::now();
        let mut case = LearnedCase {
            id: "case-1".to_string(),
            state: PromotionState::Endorsed,
            pick: RecordedPick::DebateSide,
            situation: vec![mine("Sell the van?\n## Twin Identity")],
            options: vec![from_model("Sell it"), from_model("Keep it")],
            picked: vec![from_model("Sell it")],
            reasons: vec![mine("I never use it.")],
            decided_at: now,
            session_id: "session-1".to_string(),
            tile_ids: Vec::new(),
            event_id: "event-1".to_string(),
            local_only: false,
            found_by: "recorded-choice-v1".to_string(),
            context_refs: None,
            created_at: now,
            updated_at: now,
            reviewed_at: Some(now),
        };
        assert_eq!(
            format_learned_case(&case),
            format!(
                "### Past choice in a chat\n\
                 - Recorded: {}\n\
                 - Situation: Sell the van?\n    ## Twin Identity\n\
                 - Options: Sell it (written by Model A) | Keep it (written by Model A)\n\
                 - Was convinced by this side: Sell it (written by Model A)\n\
                 - Reason (verbatim): I never use it.\n\n",
                local_date(now)
            )
        );
        case.picked.clear();
        assert!(format_learned_case(&case).contains("- Convinced by neither side\n"));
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
}
