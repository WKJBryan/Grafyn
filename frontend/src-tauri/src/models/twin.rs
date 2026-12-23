use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum UserRecordKind {
    #[default]
    Fact,
    Preference,
    ReasoningPattern,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum RecordOrigin {
    #[default]
    User,
    Synthetic,
    Inferred,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum PromotionState {
    /// Old records hold `auto_promoted`: the app had approved them, not the user.
    #[default]
    #[serde(alias = "auto_promoted")]
    Candidate,
    Endorsed,
    Rejected,
    Private,
    NoTrain,
}

impl PromotionState {
    pub fn default_for_origin(origin: &RecordOrigin) -> Self {
        match origin {
            RecordOrigin::User => PromotionState::Endorsed,
            RecordOrigin::Synthetic | RecordOrigin::Inferred => PromotionState::Candidate,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RecordLinkType {
    Supports,
    Contradicts,
    Supersedes,
    DerivedFrom,
    UserDimension,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecordLink {
    pub relation: RecordLinkType,
    pub target_record_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TraceEventType {
    SessionCreated,
    SessionUpdated,
    SessionDeleted,
    NoteCreated,
    NoteUpdated,
    NoteCanonicalPromoted,
    PromptSubmitted,
    ResponseCompleted,
    ResponseErrored,
    ModelsAdded,
    ResponseRegenerated,
    DebateStarted,
    DebateContinued,
    DebateVerdictRecorded,
    NoteExported,
    FeedbackRecorded,
    RankingRecorded,
    InsightCaptured,
    DecisionEpisodeCreated,
    ReflectionCardRecorded,
    MemoryDigestReviewed,
    OutcomeFollowUpRecorded,
    ConstitutionSetupSaved,
    ConstitutionItemReviewed,
    ActionGapReviewed,
    ConstitutionInferenceRun,
    TileDeleted,
    ResponseDeleted,
    TwinPredictionSealed,
    TwinPredictionVoided,
    WorkingMemoryCompiled,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EvidenceRef {
    pub trace_id: String,
    pub event_id: String,
    pub session_id: String,
    #[serde(default)]
    pub tile_id: Option<String>,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub source_type: Option<String>,
    #[serde(default)]
    pub source_id: Option<String>,
    #[serde(default)]
    pub source_label: Option<String>,
    #[serde(default)]
    pub excerpt: Option<String>,
    #[serde(default)]
    pub speaker_role: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceEvent {
    pub id: String,
    pub event_type: TraceEventType,
    pub created_at: DateTime<Utc>,
    pub payload: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionTrace {
    pub id: String,
    pub session_id: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[serde(default)]
    pub events: Vec<TraceEvent>,
}

impl SessionTrace {
    pub fn new(session_id: &str) -> Self {
        let now = Utc::now();
        Self {
            id: session_id.to_string(),
            session_id: session_id.to_string(),
            created_at: now,
            updated_at: now,
            events: Vec::new(),
        }
    }
}

/// One change of a statement's dates. The history is never rewritten.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ValidityChange {
    /// When Grafyn learned it.
    pub recorded_at: DateTime<Utc>,
    #[serde(default)]
    pub valid_from: Option<DateTime<Utc>>,
    #[serde(default)]
    pub valid_until: Option<DateTime<Utc>>,
    /// The user said it ended. `valid_until` stays empty when they do not know when.
    #[serde(default)]
    pub ended: bool,
    #[serde(default)]
    pub replaced_by: Option<String>,
    /// Why the user changed their mind, word for word. The app never writes one.
    #[serde(default)]
    pub why: Option<String>,
    /// The user only took the line out of the setup form. That can be a corrected typo, so it
    /// is no change of mind and stays out of the export.
    #[serde(default)]
    pub removed_from_setup: bool,
}

/// When a statement was true in the user's life. An empty date is an unknown one: never fill
/// it with the time of an import.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Validity {
    #[serde(default)]
    pub valid_from: Option<DateTime<Utc>>,
    /// The first moment it was no longer true.
    #[serde(default)]
    pub valid_until: Option<DateTime<Utc>>,
    #[serde(default)]
    pub validity_history: Vec<ValidityChange>,
}

impl Validity {
    pub fn last(&self) -> Option<&ValidityChange> {
        self.validity_history.last()
    }

    pub fn last_recorded_at(&self) -> Option<DateTime<Utc>> {
        self.last().map(|change| change.recorded_at)
    }

    pub fn replaced_by(&self) -> Option<&str> {
        self.last()?.replaced_by.as_deref()
    }

    /// When Grafyn learned that it ended. A reason added later does not move this.
    pub fn end_recorded_at(&self) -> Option<DateTime<Utc>> {
        let ended = self.validity_history.iter().rev();
        let first = ended.take_while(|change| change.ended).last();
        first.map(|change| change.recorded_at)
    }

    pub fn has_ended(&self, now: DateTime<Utc>) -> bool {
        match self.valid_until {
            Some(until) => until <= now,
            None => self.last().is_some_and(|change| change.ended),
        }
    }

    /// The user gave it an end, which can still be ahead.
    pub fn has_end(&self) -> bool {
        self.valid_until.is_some() || self.last().is_some_and(|change| change.ended)
    }

    pub fn was_removed_from_setup(&self) -> bool {
        self.last().is_some_and(|change| change.removed_from_setup)
    }

    /// True now. A statement without dates is.
    pub fn is_current(&self, now: DateTime<Utc>) -> bool {
        self.valid_from.is_none_or(|from| from <= now) && !self.has_ended(now)
    }

    pub fn apply(&mut self, change: ValidityChange) {
        self.valid_from = change.valid_from;
        self.valid_until = change.valid_until;
        self.validity_history.push(change);
    }
}

/// What the user says about a statement: a user record or a Constitution item.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StatementChange {
    /// Sets the start date. Opens an ended statement again.
    StillTrue {
        #[serde(default)]
        valid_from: Option<DateTime<Utc>>,
    },
    NoLongerTrue {
        #[serde(default)]
        valid_until: Option<DateTime<Utc>>,
        #[serde(default)]
        why: Option<String>,
    },
    /// By `new_text`, or by the statement `statement_id`.
    Replaced {
        #[serde(default)]
        changed_on: Option<DateTime<Utc>>,
        #[serde(default)]
        why: Option<String>,
        #[serde(default)]
        new_text: Option<String>,
        #[serde(default)]
        statement_id: Option<String>,
    },
}

/// What the user used to think, what they think now, and why.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BeliefChange {
    pub old_id: String,
    pub old_text: String,
    pub new_id: Option<String>,
    pub new_text: Option<String>,
    /// Whether the new statement is still true.
    pub new_is_current: bool,
    pub changed_on: Option<DateTime<Utc>>,
    pub recorded_at: DateTime<Utc>,
    pub why: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserRecord {
    pub id: String,
    pub kind: UserRecordKind,
    pub content: String,
    #[serde(default)]
    pub evidence_refs: Vec<EvidenceRef>,
    #[serde(default = "default_record_confidence")]
    pub confidence: f32,
    #[serde(default)]
    pub origin: RecordOrigin,
    pub promotion_state: PromotionState,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[serde(flatten)]
    pub validity: Validity,
    #[serde(default)]
    pub links: Vec<RecordLink>,
    #[serde(default)]
    pub metadata: HashMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserRecordCreate {
    pub kind: UserRecordKind,
    pub content: String,
    #[serde(default)]
    pub evidence_refs: Vec<EvidenceRef>,
    #[serde(default = "default_record_confidence")]
    pub confidence: f32,
    #[serde(default)]
    pub origin: RecordOrigin,
    #[serde(default)]
    pub promotion_state: Option<PromotionState>,
    #[serde(default)]
    pub valid_from: Option<DateTime<Utc>>,
    #[serde(default)]
    pub valid_until: Option<DateTime<Utc>>,
    #[serde(default)]
    pub links: Vec<RecordLink>,
    #[serde(default)]
    pub metadata: HashMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UserRecordUpdate {
    pub content: Option<String>,
    pub confidence: Option<f32>,
    pub promotion_state: Option<PromotionState>,
    pub links: Option<Vec<RecordLink>>,
    pub metadata: Option<HashMap<String, serde_json::Value>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ResolvedEvidenceRef {
    pub trace_id: String,
    pub event_id: String,
    pub session_id: String,
    #[serde(default)]
    pub tile_id: Option<String>,
    #[serde(default)]
    pub model_id: Option<String>,
    /// `None`, like `created_at`, when the evidence is a vault note and not a trace event.
    #[serde(default)]
    pub event_type: Option<TraceEventType>,
    #[serde(default)]
    pub created_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub prompt_excerpt: Option<String>,
    #[serde(default)]
    pub response_excerpt: Option<String>,
    #[serde(default)]
    pub model_name: Option<String>,
    #[serde(default)]
    pub source_type: Option<String>,
    #[serde(default)]
    pub source_id: Option<String>,
    #[serde(default)]
    pub source_label: Option<String>,
    #[serde(default)]
    pub excerpt: Option<String>,
    #[serde(default)]
    pub speaker_role: Option<String>,
    #[serde(default)]
    pub payload: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TwinReviewRecord {
    pub record: UserRecord,
    pub has_ended: bool,
    /// How many other statements have the same text and change with it.
    pub copies: usize,
    pub evidence_count: usize,
    #[serde(default)]
    pub latest_evidence: Option<ResolvedEvidenceRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TwinContextRecord {
    pub id: String,
    pub kind: UserRecordKind,
    pub content: String,
    pub confidence: f32,
    pub promotion_state: PromotionState,
    pub evidence_count: usize,
    #[serde(default)]
    pub source_label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CanvasFeedbackType {
    Accept,
    Reject,
    Ranking,
    Correction,
    Insight,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CanvasResponseRef {
    pub tile_id: String,
    pub model_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CanvasFeedbackRequest {
    pub feedback_type: CanvasFeedbackType,
    #[serde(default)]
    pub response: Option<CanvasResponseRef>,
    #[serde(default)]
    pub ranked_responses: Vec<CanvasResponseRef>,
    #[serde(default)]
    pub kind: Option<UserRecordKind>,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub rationale: Option<String>,
    #[serde(default = "default_record_confidence")]
    pub confidence: f32,
    #[serde(default)]
    pub links: Vec<RecordLink>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CanvasFeedbackResult {
    pub trace_event_id: String,
    #[serde(default)]
    pub created_record_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PrimitiveDecisionAssessment {
    #[serde(default)]
    pub stakes: Option<String>,
    #[serde(default)]
    pub reversibility: Option<String>,
    #[serde(default)]
    pub time_horizon: Option<String>,
    #[serde(default)]
    pub uncertainty: Option<String>,
    #[serde(default)]
    pub agency: Option<String>,
    #[serde(default)]
    pub value_tension: Option<String>,
    #[serde(default)]
    pub constraint_pressure: Option<String>,
    #[serde(default)]
    pub taste_aesthetic_pull: Option<String>,
    #[serde(default)]
    pub somatic_signal: Option<String>,
    #[serde(default)]
    pub action_gap_risk: Option<String>,
    #[serde(default)]
    pub outcome_feedback: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecisionEpisode {
    pub id: String,
    pub session_id: String,
    pub tile_id: String,
    pub decision: String,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub stakes: Option<String>,
    #[serde(default)]
    pub initial_leaning: Option<String>,
    #[serde(default)]
    pub selected_response: Option<CanvasResponseRef>,
    #[serde(default)]
    pub chosen_option: Option<String>,
    /// Why the user chose it, in their own words.
    #[serde(default)]
    pub choice_reason: Option<String>,
    #[serde(default)]
    pub confidence: Option<f32>,
    #[serde(default)]
    pub review_date: Option<String>,
    #[serde(default)]
    pub outcome: Option<String>,
    #[serde(default)]
    pub regret_score: Option<u8>,
    #[serde(default)]
    pub lesson: Option<String>,
    #[serde(default)]
    pub missed_something: Option<String>,
    #[serde(default)]
    pub primitive_assessment: PrimitiveDecisionAssessment,
    #[serde(default)]
    pub twin_prediction: Option<TwinPrediction>,
    /// Comparator predictions sealed at the same moment as the primary, each
    /// tagged with `variant`. Export-only; never used in-app. Same secrecy
    /// rule as `twin_prediction`.
    #[serde(default)]
    pub shadow_predictions: Vec<TwinPrediction>,
    #[serde(default)]
    pub prediction_status: Option<String>,
    #[serde(default)]
    pub agreement: Option<bool>,
    #[serde(default)]
    pub correction_note: Option<String>,
    #[serde(default)]
    pub context_version: Option<String>,
    #[serde(default)]
    pub outcome_recorded_at: Option<DateTime<Utc>>,
    /// When the first visible canvas answer on this decision tile finished
    /// streaming (any context mode). This is the answer the user saw, not the
    /// hidden sealed prediction.
    #[serde(default)]
    pub twin_answer_rendered_at: Option<DateTime<Utc>>,
    /// Stamped when `chosen_option` is first recorded: `Some(rendered < choice)`
    /// when the render time is known, otherwise `None` (unknown, never false).
    #[serde(default)]
    pub twin_answer_visible_before_choice: Option<bool>,
    /// Episode id this decision deliberately repeats (test-retest ceiling).
    #[serde(default)]
    pub repeat_of: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl DecisionEpisode {
    /// Secrecy rule for IPC: while no choice is recorded, strip the primary
    /// and every shadow prediction. Returns whether a primary was hidden.
    pub fn redact_sealed_predictions(&mut self) -> bool {
        if self.chosen_option.is_some() {
            return false;
        }
        self.shadow_predictions.clear();
        self.twin_prediction.take().is_some()
    }
}

/// Parser output for a twin prediction before it is sealed into storage.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TwinPredictionDraft {
    pub predicted_option: String,
    #[serde(default)]
    pub matched_option_index: Option<usize>,
    #[serde(default)]
    pub confidence: Option<f32>,
    #[serde(default)]
    pub rationale: Option<String>,
    pub parse_mode: String,
    /// One probability per option, in displayed order, exactly as the model
    /// stated them (not renormalized). `None` unless valid JSON output.
    #[serde(default)]
    pub option_probabilities: Option<Vec<f32>>,
}

/// A sealed twin prediction. `sealed_at` is stamped when the prediction is
/// persisted; it must never be shown through UI, IPC, or export while the
/// episode's `chosen_option` is unset.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TwinPrediction {
    pub predicted_option: String,
    #[serde(default)]
    pub matched_option_index: Option<usize>,
    #[serde(default)]
    pub confidence: Option<f32>,
    #[serde(default)]
    pub rationale: Option<String>,
    pub parse_mode: String,
    pub model_id: String,
    pub context_version: String,
    pub sealed_at: DateTime<Utc>,
    #[serde(default)]
    pub option_probabilities: Option<Vec<f32>>,
    /// Exact user-message text sent for the sealed call.
    #[serde(default)]
    pub elicitation_prompt: Option<String>,
    /// Temperature asked for in the sealed request. Some models, mostly those that
    /// always think, ignore it.
    #[serde(default)]
    pub temperature: Option<f32>,
    /// Hash of the decision + options frozen at seal (see `sealed_payload_hash`).
    #[serde(default)]
    pub sealed_payload_hash: Option<String>,
    /// Comparator label (`no_context`, `reasoning_on`); `None` for the primary.
    #[serde(default)]
    pub variant: Option<String>,
    /// Reasoning effort the model accepted. `None` when it takes no effort and
    /// ran with its own default, or when the provider has no such setting (Ollama).
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    /// Ids of the cases, notes, records, Constitution items and action gaps in the sealed
    /// system prompt. Empty on comparators: `reasoning_on` reuses the primary's context.
    #[serde(default)]
    pub context_refs: Vec<String>,
    /// Set only in an export, where this prediction's text was removed for privacy.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub text_withheld: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecisionEpisodeCreate {
    pub id: String,
    pub session_id: String,
    pub tile_id: String,
    pub decision: String,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub stakes: Option<String>,
    #[serde(default)]
    pub initial_leaning: Option<String>,
    #[serde(default)]
    pub review_date: Option<String>,
    #[serde(default)]
    pub primitive_assessment: PrimitiveDecisionAssessment,
    #[serde(default)]
    pub context_version: Option<String>,
    #[serde(default)]
    pub repeat_of: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DecisionOutcomeUpdate {
    #[serde(default)]
    pub selected_response: Option<CanvasResponseRef>,
    #[serde(default)]
    pub chosen_option: Option<String>,
    #[serde(default)]
    pub choice_reason: Option<String>,
    #[serde(default)]
    pub confidence: Option<f32>,
    #[serde(default)]
    pub review_date: Option<String>,
    #[serde(default)]
    pub outcome: Option<String>,
    #[serde(default)]
    pub regret_score: Option<u8>,
    #[serde(default)]
    pub lesson: Option<String>,
    #[serde(default)]
    pub missed_something: Option<String>,
    #[serde(default)]
    pub primitive_assessment: Option<PrimitiveDecisionAssessment>,
    #[serde(default)]
    pub correction_note: Option<String>,
}

/// A passage as it was written, never reworded. A model's answer is cut at its end, with "...".
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CaseQuote {
    pub text: String,
    /// Who wrote it. `None` is the user.
    #[serde(default)]
    pub speaker: Option<String>,
    /// In a ranking of answers to several questions: the index in `situation` of the one that
    /// this answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<usize>,
}

/// What the user clicked. The text of what they picked is a model's, not theirs.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RecordedPick {
    DebateSide,
    MatchesMe,
    NotMe,
    Ranking,
}

/// A click with the reason the user typed, on its way to a `LearnedCase`.
#[derive(Debug, Clone)]
pub struct RecordedChoice {
    pub pick: RecordedPick,
    pub situation: Vec<CaseQuote>,
    pub options: Vec<CaseQuote>,
    pub picked: Vec<CaseQuote>,
    pub reason: String,
    pub session_id: String,
    /// The tiles whose answers the case shows.
    pub tile_ids: Vec<String>,
    pub event: TraceEvent,
    pub local_only: bool,
}

/// A past choice with the user's own reason. It counts for the twin once the user approves it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LearnedCase {
    pub id: String,
    pub state: PromotionState,
    pub pick: RecordedPick,
    #[serde(default)]
    pub situation: Vec<CaseQuote>,
    #[serde(default)]
    pub options: Vec<CaseQuote>,
    /// Best first in a ranking. Empty when no debate side convinced the user.
    #[serde(default)]
    pub picked: Vec<CaseQuote>,
    #[serde(default)]
    pub reasons: Vec<CaseQuote>,
    pub decided_at: DateTime<Utc>,
    pub session_id: String,
    /// The tiles whose answers the case is about.
    #[serde(default)]
    pub tile_ids: Vec<String>,
    pub event_id: String,
    /// The chat has answers from Ollama, so this never goes to OpenRouter.
    pub local_only: bool,
    pub found_by: String,
    /// Ids of what the answers can repeat: the twin sources in their prompts, their own tiles
    /// or debate, and what these follow. `None` when not known.
    #[serde(default)]
    pub context_refs: Option<Vec<String>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// When the user gave it its present state. `None` while it waits for review.
    #[serde(default)]
    pub reviewed_at: Option<DateTime<Utc>>,
}

/// A learned case as the workspace gets it.
#[derive(Debug, Clone, Serialize)]
pub struct ShownCase {
    #[serde(flatten)]
    pub case: LearnedCase,
    /// Privacy keeps it out of prompts and the export.
    pub is_hidden: bool,
    /// `None` when the chat was deleted.
    pub source_title: Option<String>,
}

/// A past choice for a twin prompt.
#[derive(Debug, Clone)]
pub enum PastCase {
    Decision(Box<DecisionEpisode>),
    Learned(Box<LearnedCase>),
}

impl PastCase {
    pub fn id(&self) -> &str {
        match self {
            Self::Decision(episode) => &episode.id,
            Self::Learned(case) => &case.id,
        }
    }
}

/// What a twin prompt is for, and so what it must leave out.
#[derive(Debug, Clone, Copy, Default)]
pub struct PromptTarget<'a> {
    /// The decision being answered: what the user chose there gives the answer away.
    pub episode_id: Option<&'a str>,
    /// The chat of a decision prompt: its cases can give the answer away too.
    pub session_id: Option<&'a str>,
    /// The prompt goes to Ollama. Otherwise cases from local chats stay out.
    pub runs_locally: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecisionEvidenceSource {
    pub source_type: String,
    pub id: String,
    pub label: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DecisionEvidencePacket {
    #[serde(default)]
    pub selected_sources: Vec<DecisionEvidenceSource>,
    #[serde(default)]
    pub excluded_private_count: usize,
    #[serde(default)]
    pub excluded_rejected_count: usize,
    #[serde(default)]
    pub excluded_no_train_count: usize,
    #[serde(default)]
    pub created_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReflectionCard {
    pub id: String,
    pub decision_episode_id: String,
    pub session_id: String,
    pub tile_id: String,
    pub model_id: String,
    pub content: String,
    #[serde(default)]
    pub cited_note_ids: Vec<String>,
    #[serde(default)]
    pub cited_user_record_ids: Vec<String>,
    #[serde(default)]
    pub cited_constitution_item_ids: Vec<String>,
    #[serde(default)]
    pub cited_action_gap_ids: Vec<String>,
    #[serde(default)]
    pub evidence_packet: DecisionEvidencePacket,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReflectionCardCreate {
    pub decision_episode_id: String,
    pub session_id: String,
    pub tile_id: String,
    pub model_id: String,
    pub content: String,
    #[serde(default)]
    pub cited_note_ids: Vec<String>,
    #[serde(default)]
    pub cited_user_record_ids: Vec<String>,
    #[serde(default)]
    pub cited_constitution_item_ids: Vec<String>,
    #[serde(default)]
    pub cited_action_gap_ids: Vec<String>,
    #[serde(default)]
    pub evidence_packet: Option<DecisionEvidencePacket>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecisionEpisodeWithReflections {
    pub episode: DecisionEpisode,
    #[serde(default)]
    pub reflection_cards: Vec<ReflectionCard>,
    #[serde(default)]
    pub feedback_events: Vec<TraceEvent>,
    #[serde(default)]
    pub prediction_sealed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ConstitutionStatus {
    #[default]
    Candidate,
    Active,
    Softened,
    NotMe,
    Private,
    NoTrain,
    Rejected,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConstitutionItem {
    pub id: String,
    pub claim: String,
    pub dimension: String,
    #[serde(default)]
    pub scope: Vec<String>,
    #[serde(default = "default_record_confidence")]
    pub priority: f32,
    #[serde(default = "default_record_confidence")]
    pub confidence: f32,
    #[serde(default)]
    pub status: ConstitutionStatus,
    #[serde(default)]
    pub evidence_refs: Vec<EvidenceRef>,
    #[serde(default)]
    pub tensions: Vec<String>,
    #[serde(default)]
    pub linked_record_ids: Vec<String>,
    #[serde(default)]
    pub source: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[serde(flatten)]
    pub validity: Validity,
}

/// A Constitution item as the workspace gets it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShownConstitutionItem {
    #[serde(flatten)]
    pub item: ConstitutionItem,
    pub has_ended: bool,
    /// How many other statements have the same text and change with it.
    pub copies: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConstitutionItemCreate {
    pub claim: String,
    pub dimension: String,
    #[serde(default)]
    pub scope: Vec<String>,
    #[serde(default = "default_record_confidence")]
    pub priority: f32,
    #[serde(default = "default_record_confidence")]
    pub confidence: f32,
    #[serde(default)]
    pub status: ConstitutionStatus,
    #[serde(default)]
    pub evidence_refs: Vec<EvidenceRef>,
    #[serde(default)]
    pub tensions: Vec<String>,
    #[serde(default)]
    pub linked_record_ids: Vec<String>,
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionGap {
    pub id: String,
    pub stated_value: String,
    pub revealed_behavior: String,
    #[serde(default)]
    pub driver_hypothesis: Option<String>,
    #[serde(default)]
    pub somatic_taste_signal: Option<String>,
    pub decision_risk: String,
    #[serde(default)]
    pub evidence_refs: Vec<EvidenceRef>,
    #[serde(default)]
    pub linked_record_ids: Vec<String>,
    #[serde(default = "default_record_confidence")]
    pub confidence: f32,
    #[serde(default)]
    pub status: ConstitutionStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionGapCreate {
    pub stated_value: String,
    pub revealed_behavior: String,
    #[serde(default)]
    pub driver_hypothesis: Option<String>,
    #[serde(default)]
    pub somatic_taste_signal: Option<String>,
    pub decision_risk: String,
    #[serde(default)]
    pub evidence_refs: Vec<EvidenceRef>,
    #[serde(default)]
    pub linked_record_ids: Vec<String>,
    #[serde(default = "default_record_confidence")]
    pub confidence: f32,
    #[serde(default)]
    pub status: ConstitutionStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConstitutionReviewRequest {
    pub action: MemoryDigestAction,
    #[serde(default)]
    pub rationale: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ConstitutionSetup {
    #[serde(default)]
    pub twin_name: Option<String>,
    #[serde(default)]
    pub twin_role: Option<String>,
    #[serde(default)]
    pub source_boundaries: Vec<String>,
    #[serde(default)]
    pub values: Vec<String>,
    #[serde(default)]
    pub tastes: Vec<String>,
    #[serde(default)]
    pub constraints: Vec<String>,
    #[serde(default)]
    pub somatic_cues: Vec<String>,
    #[serde(default)]
    pub action_tendencies: Vec<String>,
    #[serde(default)]
    pub updated_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConstitutionInferenceSummary {
    pub scanned_records: usize,
    pub scanned_decisions: usize,
    pub created_constitution_items: usize,
    pub created_action_gaps: usize,
    #[serde(default)]
    pub scanned_behavior_events: usize,
    #[serde(default)]
    pub scanned_notes: usize,
    #[serde(default)]
    pub scanned_interviews: usize,
    #[serde(default)]
    pub auto_active_items: usize,
    #[serde(default)]
    pub review_candidate_items: usize,
    #[serde(default)]
    pub skipped_domain_claims: usize,
    #[serde(default)]
    pub extracted_research_findings: usize,
    #[serde(default)]
    pub pruned_stale_constitution_items: usize,
    #[serde(default)]
    pub pruned_stale_records: usize,
    pub generated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum MemoryDigestState {
    #[default]
    Pending,
    Kept,
    Softened,
    NotMe,
    Private,
    NoTrain,
    Rejected,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MemoryDigestAction {
    Keep,
    Soften,
    NotMe,
    Private,
    NoTrain,
    Reject,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryDigestItem {
    pub id: String,
    pub pattern: String,
    pub evidence_count: usize,
    pub confidence: f32,
    pub trigger_reason: String,
    #[serde(default)]
    pub latest_evidence: Option<ResolvedEvidenceRef>,
    #[serde(default)]
    pub record_ids: Vec<String>,
    #[serde(default)]
    pub state: MemoryDigestState,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryDigestReviewRequest {
    pub action: MemoryDigestAction,
    #[serde(default)]
    pub rationale: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TwinExportRequest {
    #[serde(default)]
    pub eval_percentage: Option<u8>,
    #[serde(default)]
    pub holdout_percentage: Option<u8>,
    #[serde(default)]
    pub bundle_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportFileSummary {
    pub path: String,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportBundle {
    pub output_dir: String,
    pub train: ExportFileSummary,
    pub eval: ExportFileSummary,
    pub holdout: ExportFileSummary,
    pub approved_user_records: ExportFileSummary,
    pub candidate_user_records: ExportFileSummary,
    pub rejected_user_records: ExportFileSummary,
    pub belief_changes: ExportFileSummary,
    pub learned_cases: ExportFileSummary,
    pub decision_mirror_benchmark: ExportFileSummary,
    pub constitution_items: ExportFileSummary,
    pub action_gaps: ExportFileSummary,
    pub decision_episodes: ExportFileSummary,
    pub feedback_events: ExportFileSummary,
    pub manifest_path: String,
    pub included_records: usize,
    pub excluded_records: usize,
}

pub fn default_record_confidence() -> f32 {
    0.8
}
