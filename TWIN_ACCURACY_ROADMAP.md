# Twin Accuracy Roadmap: Path to ≥80% Decision Agreement

> **Rewritten 2026-06-11, superseding the 2026-06-10 draft.** The first draft organized the twin around a human-memory metaphor (core memory, consolidation, belief decay). That metaphor was dropped after a first-principles review: human memory architecture solves *biological* constraints (4-chunk working memory, lossy reconstructive storage, values stored in synapses) that an LLM does not share. The human metaphor survives only in the product UI ("my twin remembers…"); the machine underneath is specified below.
>
> **Amended same day after design review:** (1) two-axis data model — evidence *about the person* vs knowledge the person *reasons with*, mapped onto the two tier systems Grafyn already has; (2) constitution-with-receipts — constitution items are evidence-backed indexes rendered with their verbatim grounding excerpts, never evidence-replacing summaries; (3) the twin is **predictive-only** — an "aspirational twin" (who the user endorses being) was considered and rejected as unfalsifiable: it produces no ground-truth labels, so it cannot be benchmarked or improved. Advisor mode remains plain decision support, makes no fidelity claim, and is not benchmarked.

This document complements `TWIN_RAG_SPEC.md` (what the twin is) by defining **how accuracy is created, measured, and improved**.

## The Problem, Stated Precisely

The twin is a frozen LLM. Its weights cannot be changed (no model training — out of scope for this product, full stop). Therefore:

> **The entire twin problem is context construction: build the context string that maximizes the probability the model outputs what the user would output, given a new situation.**

Every mechanism in this roadmap is justified by its contribution to that objective — not by resemblance to human cognition.

## Success Criterion

**Decision agreement:** the twin predicts the user's choice *before* the user reveals it. Accuracy = % of decisions where the sealed prediction matches the actual choice, supplemented by holdout replay of past rankings and feedback. Target: **≥80%**, claimed only when the 95% confidence-interval lower bound clears 70% — and interpreted relative to the user's own measured self-consistency (see Statistical Honesty).

**Scoring is external by design (owner decision, 2026-06-10).** The app captures and exports; all scoring, replay, calibration, and dashboards live in the owner's external evaluation harness. No eval UX is imposed on public-repo users. In-app scope: sealed prediction capture, outcome capture, and export.

## The Error Budget

Every wrong prediction has exactly one of four root causes. Each phase attacks a specific row; the external harness attributes misses to rows so effort goes where the errors are.

| Error source | What it looks like | Lever |
|---|---|---|
| **Coverage** | The relevant case/value/fact was never captured | Phase 2 case mining, Phase 5 targeted acquisition |
| **Retrieval** | It was captured but not selected into context | Phase 3 situation-similarity search |
| **Conditioning** | It was in context but the model's own priors won anyway | Context-policy variants (catalog below), procedural scaffold, model selection |
| **Irreducible** | User's hidden state (mood, unrecorded info) and self-inconsistency | Nothing — this is the ceiling. Measure it, don't chase it |

## Current-State Assessment (verified against code)

| # | Finding | Where |
|---|---------|-------|
| 1 | **In-app agreement is a per-episode boolean, not a score.** When a sealed prediction and a `chosen_option` both exist, the seal is not voided, and `sealed_at` is at or before `outcome_recorded_at`, `update_decision_outcome` sets `episode.agreement` from `compute_agreement`. The decision row shows that boolean as "Matched my choice" or "Missed". Export splits are written for an external harness; the app does not score them. | `services/twin/decisions/mod.rs` (`update_decision_outcome`), `services/twin/decisions/prediction.rs` (`compute_agreement`), `frontend/src/components/twin/DecisionRow.vue`, `services/twin/export.rs` |
| 2 | **Past decisions are retrieved, lexically.** `build_twin_context_prompt` always writes `## Past Decision Cases` from `select_decision_cases` (up to 5). The prompt tells the model to weight those cases above abstracted records. A query with no keyword overlap still includes the two most recent decided episodes; a learned case needs a shared word. An empty selection writes a placeholder line. | `commands/canvas/twin_prompt.rs` (`build_twin_context_prompt`, `MAX_TWIN_CASE_CONTEXT`), `services/twin/decisions/mirror.rs` (`select_decision_cases`) |
| 3 | **Retrieval is purely lexical.** Tantivy BM25 plus keyword overlap. `SimilarityProvider` is implemented as sparse TF cosine (`encode` and `similarity`). The unimplemented upgrade named in `services/similarity.rs` is `EmbeddingProvider`. There is no embeddings endpoint, so "Should I take the Denver job?" cannot retrieve "I value proximity to family over salary" by meaning alone. | `services/search.rs`, `services/twin/records.rs` (`twin_record_relevance`), `services/similarity.rs`, `services/ollama.rs` |
| 4 | **Only clicks with a typed reason are learned from.** They become learned cases (`services/twin/cases.rs`), which count after approval. No model reads chats yet. The 13 fixed sentences of `local-signal-v1` ("uses debate", "prefers structured answers") are removed. One that an older version wrote counts only if the user endorsed it. Corrections and what the user decided inside a chat are not mined. | `services/twin/records.rs` (`is_fixed_sentence`, `cache_record`), excerpts in `services/twin/shared.rs` (`EXCERPT_MAX_CHARS`) |
| 5 | **Approved records are capped by relevance, then by a token budget.** `select_context_records` keeps at most 12 relevance-matched endorsed records. When none match, it keeps at most 3 confidence-ranked records. Candidate records are included only when relevance is greater than 0, and at most 8 of them. `apply_twin_context_budget` then fills 4000 tokens, cases first, and can drop selected cases and records, so the prompt can contain fewer than those caps. | `services/twin/records.rs` (`select_context_records`), `commands/canvas/twin_prompt.rs` (`apply_twin_context_budget`, `TWIN_CONTEXT_TOKEN_BUDGET`) |
| 6 | **Temporal validity was unmodeled** (records and Constitution items have it since Phase 4; notes do not). `valid_from`/`valid_until` existed but were never populated; `RecordLink "supersedes"` was never created by product code. Still open: recency decay conflates "old" with "no longer true". | `models/twin.rs` (RecordLink), recency decay in `services/retrieval/priority.rs` |
| 7 | **A decision with at least two options seals a prediction before the outcome.** `streaming.rs` spawns `run_sealed_twin_prediction` when `options.len() >= 2`. `attach_prediction` drops a prediction that arrives after `chosen_option` is already set. Canvas feedback controls are still an active capture path. Case mining is not built. | `commands/canvas/streaming.rs` (spawn when `options.len() >= 2`), `commands/canvas/sealed_prediction.rs` (`run_sealed_twin_prediction`), `services/twin/decisions/mod.rs` (`attach_prediction`) |

**Constraints honored throughout:** desktop-only, local-first (no hosted backend), context-construction only (no model training), records marked `rejected`/`private`/`no_train` are never used, OpenRouter for cloud + Ollama for local, scoring external.

---

## Target Architecture

### The two axes

Every decision depends on two distinct inputs, and Grafyn already has a separate, mature trust ladder for each. They were built for different features and must now be deliberately composed:

| Input to a decision | What it is | Existing pipeline | Trust ladder |
|---|---|---|---|
| **Person-model** — values, procedure, past choices | Evidence *about* the user | Twin records / cases / constitution | `Candidate → Endorsed`, by the user only (PromotionState) |
| **Knowledge base** — domain expertise, settled facts about the world | Knowledge the user reasons *with* | Vault notes | `draft → evidence → canonical` (note status) |

This classification matters because misrouting destroys signal: a frequently-quoted article is not weak *identity* evidence — it is strong *domain knowledge* with a salience signal attached. A CV is not curated self-presentation to be distrusted — it is a fact source (roles, skills, domains) for the knowledge axis. A person with deep domain expertise decides differently *because of what they know*; a twin with perfect values but missing the user's knowledge fails exactly where the user's expertise is the deciding factor. Both axes are benchmarked by the same single metric — decision agreement — via `context_version` A/B in the external harness.

### Components

Six data structures plus one policy, replacing the memory-tier model:

### A. Decision case library — the center of gravity
Structured episodes: situation, options, the user's choice, **verbatim rationale**, outcome, regret. `DecisionEpisode` already is this struct; it becomes the primary retrieval target instead of a log. Rationale for centrality: a verbatim demonstration conditions the LLM on the user's values *and* reasoning procedure simultaneously (in-context learning is the model's strongest native mechanism), and **two episodes can never contradict each other** — only generalizations extracted from them can. Cases natively express context-dependent preferences that abstracted claims force into false conflicts.

### B. Constitution — evidence-backed index, rendered with receipts
Explicit value rules, ranked, **induced from behavioral evidence** (transcripts, prompts, decision rationales) as well as guided setup — not free-form self-report. Job: tie-breaking and out-of-distribution coverage when no case is near. Always in context **because it is small and globally applicable** — not because it is "core memory." Hard cap (~10-15 items in twin context).

**The receipts rule:** evidence-backing fixes *bias* (rules grounded in what the user did, not what they wish), but not *underdetermination* — the induction step still discards the weights, thresholds, and exceptions, which live only in the raw moments. So the constitution is an **index over its evidence, never a replacement for it**: every item keeps mandatory evidence links, and at context-assembly time each included item is rendered together with 1-2 of its verbatim grounding excerpts (the transcript moment, the actual prompt, the decision rationale). Rule + receipts. An LLM holding only the rule reinvents the weights with *its* priors; the excerpts carry the user's.

### C. Procedural scaffold — how the user decides, as instructions
A one-time short interview capturing the user's decision *procedure*: speed (gut-first vs deliberate), risk posture, satisficer vs maximizer, who they consult, instant-rejection criteria. Rendered as explicit reasoning instructions in the twin prompt ("First reject any option violating X. Decide quickly; don't enumerate exhaustively. Weight downside 2:1."). This directly counters the LLM's assistant-default reasoning style — the largest *conditioning*-row error source. Lives alongside `ConstitutionSetup`; small build, outsized effect.

### D. Bitemporal fact store
Facts about the user's world (job, family, location, constraints) with validity intervals — wire the dormant `valid_from`/`valid_until`. A changed fact is a *versioning* event (end-date the old row), not a "belief conflict." Add `last_confirmed_at`: re-confirmation resets the staleness clock. Recency decay is demoted to tiebreaker only.

### E. Knowledge base — the vault, status-weighted
The user's domain expertise is a first-class twin input, served by the existing vault and its `draft → evidence → canonical` ladder. **Canonical = settled knowledge the user has verified and stands behind** — the twin reasons from it the way the user would, so it gets the strongest retrieval boost into twin context (the priority-scoring status boosts already exist; twin context assembly must lean on them hard). Evidence-status notes surface with lower weight; drafts barely at all. Every note the user promotes to canonical is them telling the twin "this is part of how I see the world" — the existing curation workflow becomes direct accuracy leverage. **Reference-frequency salience:** sources the user repeatedly quotes or cites in prompts/transcripts get a retrieval boost and a promote-to-canonical suggestion — what someone quotes constantly is functionally part of their reasoning apparatus.

### F. Voice exemplar bank — Simulation mode only
Verbatim snippets of the user's writing/speech, tagged by register (meeting, chat, written). Decision accuracy and stylistic mimicry are different objectives with different payloads; Advisor/decision context spends zero tokens on voice, Simulation retrieves register-matched exemplars. Distilled style *descriptions* are not a substitute — distillation destroys voice.

### G. Selection policy — budgeted, relevance-ranked context assembly
Given a decision, fill a hard token budget by expected information value: **nearest cases first** (they dominate), then applicable constitution rules with their receipts, then procedural scaffold, then relevant facts, then status-weighted knowledge, then voice exemplars if simulating. Every assembled context is tagged `context_version`. No tier has unconditional inclusion rights except the (capped) constitution and scaffold.

**The eval loop is the learning algorithm.** With frozen weights, the system cannot improve by accumulating data alone — it improves by hill-climbing the selection policy against sealed-prediction outcomes. Phase 1 is not "measurement infrastructure"; it is the twin's optimizer. Every technique below is a policy variant the external harness can A/B on identical replayed episodes.

---

## Conditioning Techniques Beyond Cases (catalog)

Brainstormed alternatives/complements to plain case retrieval. Each is a context-policy or inference-policy variant — cheap to prototype, measurable via replay, adoptable only if it moves agreement. Ordered by expected value:

| # | Technique | Mechanism | Why it might work | Cost / risk |
|---|---|---|---|---|
| 1 | **Contrastive pairs (negative exemplars)** | Show chosen-vs-rejected, Matches-Me vs Not-Me side by side: "In situation S, I chose A **not** B because…" | Preference pairs carry far more signal than positive examples alone; they sharpen the decision boundary. **The data already exists** — ranking events, debate winners, Not-Me labels are captured today and currently unused in context. | Near zero — context formatting only |
| 2 | **Correction bank (error-driven exemplars)** | Store every twin miss with the user's actual choice + explanation; retrieve as "lessons" when similar situations recur: "Last time you predicted X; I chose Y because…" | Highest-information exemplars in existence — they mark exactly where the model's priors override the user. Generated automatically by the Phase 1 loop as a free byproduct. | Near zero once Phase 1 ships |
| 3 | **Frame-then-decide (two-step inference)** | Step 1: "Rewrite this decision as {user} would frame it to themselves — what they'd consider salient, what they'd ignore." Step 2: decide from the reframed problem. | People differ more in how they *frame* decisions than in how they solve framed ones; framing is where assistant-default reasoning does the most damage. | 2× inference cost on decision tiles |
| 4 | **Generate-then-rank (best-of-N selection)** | Generate N candidate decisions/answers; score each by similarity to the user's past choices and voice (embeddings + nearest cases); emit the best. | Converts the problem from "generate like the user" (hard) to "recognize which output is most like the user" (easier — discrimination beats generation). | N× inference cost; needs Phase 3 embeddings |
| 5 | **Critic pass (twin self-check)** | After drafting, a second call checks the draft against the constitution and nearest cases: "Would {user} actually say this? What would they object to?" Revise once. | Catches constitution violations and prior bleed-through cheaply; mirrors how rubric-checking improves LLM outputs generally. | 2× inference cost; can overcorrect toward rules |
| 6 | **Ensemble vote across context samples** | Run the sealed prediction k times with different retrieved-case subsets; majority vote, disagreement = low confidence. | Averages out retrieval noise; the disagreement signal is a free, well-calibrated confidence estimate. | k× inference cost; reserve for sealed predictions only |
| 7 | **Persona narrative (user-authored)** | A first-person "how I am" page the user writes/edits directly — narrative, not trait list — included in Simulation context. | User-authored narrative beats machine-extracted trait lists for persona fidelity; also the cheapest user-facing trust lever ("the twin runs on what I wrote about myself"). | One editor view; staleness — pair with `last_confirmed_at` |
| 8 | **Model selection as a fitted parameter** | The external harness scores agreement per base model (already multi-model via Canvas/Ollama) and the user adopts the model whose priors fight them least. | Different base models have measurably different reasoning priors; picking the closest one is free accuracy with zero in-app work. | None in-app — export already carries `model_id` |
| 9 | **Trait-vector calibration** | Forced-choice psychometric items → structured scores (risk tolerance, deliberation speed) as compact prompt parameters. | Weak alone (labels invite stereotyped role-play) but a cheap complement to the procedural scaffold; doubles as Phase 5 interview content. | Low; least promising standalone |

**Adoption rule:** none of these ships on faith. Each enters as a `context_version` variant, gets replayed on identical holdout episodes externally, and is kept only if the agreement delta clears noise. Items 1-2 are near-free and should be in the first wave; 3-6 trade inference cost for accuracy and are worth testing once a baseline exists; 7-9 are cheap complements.

---

## Phase 0 — Context Assembly Hygiene (2-3 days, alongside Phase 1)

**Objective:** raise signal-to-noise in twin prompts so the Phase 1 baseline isn't artificially depressed. (Justification is attention dilution and lost-in-the-middle — not a "core memory" tier.)

- **Done.** Endorsed records go through `select_context_records` (relevance, then the caps in row 5). Active constitution items are still eligible when relevance is 0, capped at 8 (`select_constitution_context`). There is no procedural scaffold yet.
- **Done.** `apply_twin_context_budget` fills `TWIN_CONTEXT_TOKEN_BUDGET` (4000) in order: cases, constitution, approved records, candidates, action gaps, evidence notes.
- **Done.** `build_twin_context_prompt` writes `## Past Decision Cases` from `select_decision_cases`. Lexical matching is still the matcher.
- **Remaining.** Assemblies carry one constant, `TWIN_CONTEXT_VERSION`, not a per-policy variant. Serial-position placement beyond "cases first" is not a separate pass.

**Measured by:** external harness, segmented by `context_version`.

## Phase 1 — Sealed Predictions + Export (1.5-2 wk) — the optimizer loop

**Objective:** every Decision tile produces a sealed, falsifiable twin prediction stored alongside the user's actual choice; exports make all policy variants externally comparable. This phase is the twin's improvement engine, not just its scoreboard: with frozen weights, the system learns *only* by varying the context policy and selecting what wins.

**Landed in the tree:** a decision with at least two options seals `predicted_option` before the outcome (`run_sealed_twin_prediction`). `compute_agreement` writes `episode.agreement` once `chosen_option` exists. The export is `bundle_schema_version: 8`. **Still open:** using those outcomes to hill-climb the selection policy. A correction note is stored on the episode and printed when that case is later selected; it is not its own retrieval index.

### Sealed prediction in the Decision Mirror lifecycle

Current flow: tile marked Decision → `record_decision_episode` → models answer → user later records outcome via `DecisionOutcomeUpdate`. Insert:

1. When a Decision tile runs, fire one hidden LLM call (twin context + decision + `options[]`) returning strict JSON: `{"predicted_option", "option_index", "confidence", "option_probabilities", "rationale"}` — the per-option probability vector is stored exactly as the model stated it (never renormalized), so the external harness can compute proper scores (Brier/log) and calibration curves.
2. **Do not display it.** Store immediately; UI shows a locked badge ("Twin has sealed a prediction").
3. When the user records `chosen_option` (existing path), the backend computes agreement and reveals prediction + rationale. The reveal moment also feeds the **correction bank** (technique #2): on a miss, one optional free-text line — "why was the twin wrong?" — becomes a retrievable lesson exemplar.

**Storage** — extend `DecisionEpisode` with an optional, `#[serde(default)]` struct (existing JSON store migrates for free):

```rust
twin_prediction: Option<TwinPrediction> {
    predicted_option, matched_option_index, confidence,
    option_probabilities,          // full vector, as stated, never renormalized
    rationale, model_id, context_version, sealed_at,
    elicitation_prompt, temperature,  // exact reproduction metadata
    sealed_payload_hash,           // decision+options frozen at seal (FNV-1a)
}
agreement: Option<bool>   // computed when chosen_option is set; never for voided seals
// On DecisionEpisode: twin_answer_rendered_at, twin_answer_visible_before_choice
// (anchoring control), repeat_of (test-retest ceiling link).
```

**Freeze rule (implemented):** any post-seal change to `decision`/`options` fails the stored hash check, sets `prediction_status: "voided"` (kept for audit, never scored) and emits a `TwinPredictionVoided` trace event.

**Predicted-option parsing fallback chain:** strict JSON → normalized string match against `options[]` → (after Phase 3) embedding similarity → one-tap manual adjudication, counted but tagged.

**Integrity rules:**
- `sealed_at` must precede the `chosen_option` write timestamp, or the episode is excluded from accuracy.
- Capture `initial_leaning` before responses render (field exists) and export the **influence rate** — % of episodes where the final choice converged toward the twin's prediction away from the leaning — as the leakage control.

### Export obligations (scoring happens externally)

The app must ensure exports include: sealed predictions with `context_version` + `model_id`, decision outcomes, full ranking/feedback trace payloads (the contrastive-pair raw material), correction-bank entries, and the existing train/eval/holdout splits — all under the `rejected`/`private`/`no_train` filter. As of `bundle_schema_version: 3`, prediction rows also carry `option_probabilities`, `elicitation_prompt`, `temperature`, and `sealed_payload_hash` (post-outcome only — the pre-outcome stub stays non-revealing), and episode rows carry `twin_answer_rendered_at`, `twin_answer_visible_before_choice`, `repeat_of`, and a `prediction_status` of `"voided"` for payload-drifted seals the harness must exclude. `bundle_schema_version: 4` adds `shadow_predictions` on episode rows (comparator predictions sealed at the same moment as the primary, variants `no_context` — same request with no system prompt — and `reasoning_on` — the primary request with reasoning effort `medium`, or `high` for a model that refuses `medium`, OpenRouter only; written only when the `twin_shadow_predictions_enabled` setting is on, and stubbed pre-outcome like the primary) plus `variant` (`null` for the primary) and `reasoning_effort` on every prediction. `reasoning_effort` is what the model accepted: `none`, or `low` for a model that always thinks, or `null` when it takes no effort and ran with its own default (also `null` on Ollama). `no_context` runs with the primary's effort. `temperature` is the value asked for; some models, mostly those that always think, ignore it. `bundle_schema_version: 5` adds `context_refs` on the primary prediction (ids of the notes, records, and cases in its prompt). When a prediction may quote something the user has made private since, it exports with `text_withheld: true`, `rationale: null`, and an empty `predicted_option` if `matched_option_index` is null: score from `matched_option_index`. The `no_context` comparator is never blanked. Feedback events keep their rankings but lose the answer text and reasons in the same case. `excluded_counts` in the manifest has the number of dropped records (`private_or_no_train`), `constitution_items`, `action_gaps`, `reflection_cards`, `decision_episodes` and `feedback_events`, of unreadable record files (`damaged_records`, whose copies are withheld too), and of blanked `prediction_texts` and `feedback_texts`. `bundle_schema_version: 6` drops `config` from benchmark lines, `scores` from reflection cards, and `weight` and `config_snapshot` from their evidence packets. Approved, train, eval and holdout records are only those the user endorsed: `auto_promoted` no longer occurs, and the unendorsed fixed sentences of older versions, with their unreviewed Constitution copies, are in no record or Constitution file. Old reflection cards and predictions still quote them (an old card's source type can be `approved_record`), because that is what the model saw then. Predictions sealed under an older `context_version` than `ctx-v3-no-leaning` could see the user's own leaning, so the harness should not mix them with later ones. `bundle_schema_version: 7` adds `valid_from`, `valid_until`, `validity_history` and `is_current` to user records and Constitution items. To know what Grafyn knew at time T, read the history entries with `recorded_at` up to T; no entry means true with unknown dates. Ended records stay in their train, eval or holdout file, and the manifest counts them in `ended_user_records`: a reader must check `is_current`, or it learns old beliefs as current ones. `belief_changes.jsonl` has one row per change of mind: `old_id`, `old_text`, `new_id` and `new_text` (null when nothing replaced it, or when the new line was only taken out of Setup later), `new_is_current`, `changed_on` (null when unknown), `recorded_at`, `why` in the user's own words (null when they gave none), and `split`, the strictest split of the two statements and of every exported record with the text of either. `why` is in no other file, because it can give away a held-out statement. A change is left out when a statement with the old or the new text is private or No Train (for a ranking only its own mark counts), or when the statement on either side is rejected (a copy that is not rejected keeps the row). `excluded_counts.belief_changes` counts only the first kind. `valid_from`, `valid_until` and `changed_on` are the user's local midnight written in UTC, so in a zone ahead of UTC the UTC day is the day before: convert with `local_utc_offset` from the manifest before reading a day. That is the offset of the PC at the time of the export, so a date from the other half of a daylight-saving year, or typed in another zone, can be off by the difference. A line that was only taken out of Setup, without **Changed…**, is in no file, because that can be a corrected typo; `excluded_counts.removed_setup_lines` counts these. `context_refs` can now also name both sides of a change of mind. The prompts were `ctx-v4-belief-dates` then. `bundle_schema_version: 8` adds `learned_cases.jsonl` and `choice_reason` on decision episodes. A learned case is a choice the user clicked in a chat, not on a Decision tile, with a reason they typed: `state`, `pick`, `situation`, `options`, `picked`, `reasons`, `decided_at`, `reviewed_at`, `local_only`, `found_by` (`recorded-choice-v1`), `tile_ids` (the tiles whose answers it is about) and `context_refs` (what those answers can repeat: twin sources and the tiles they follow; null when not known). Quotes with a `speaker` are not the user's words. When a ranking covers several questions, `question` on each picked answer is the index of its question in `situation`. Every state but private and No Train is in the file, so check `state`; a case about an answer that may repeat something private is not. Cases have no sealed prediction and must not enter an accuracy count; for a fair replay use only endorsed ones with `reviewed_at` before `sealed_at`, leave out those with the `session_id` of the decision's own chat, and leave out `local_only` ones when the model is on OpenRouter, as the app does. Such a click makes no user record any more, and the click of a rejected case, or of one deleted with its chat, is not in the feedback events. `excluded_counts.learned_cases` counts all that were left out for privacy. Prompt, `models_added` and `response_regenerated` events name their twin sources. `context_refs` of a prediction can name learned cases. The prompts are `ctx-v5-learned-cases` from here on. The external harness owns: top-1 agreement, Kendall tau on ranking replay, Matches-Me label agreement, Wilson CIs, calibration curves, per-model and per-`context_version` breakdowns, and A/B replay of every conditioning technique in the catalog.

### Statistical honesty

- Binomial 95% CI half-widths near 80% true accuracy: N=25 → ±16pp, N=50 → ±11pp, N=100 → ±8pp. **80% is indistinguishable from 70% until N≈100-130 scored decisions.** Replay inflates effective N; Phase 5 micro-decisions count as episodes.
- **The ceiling problem:** agreement is scored against a person who is only ~70-90% consistent with themselves on repeated preference elicitation. The external harness should occasionally replay disguised repeat items to estimate the user's own test-retest consistency — that number, not 100%, is the ceiling the twin is chasing. If self-consistency is 85%, sustained 80% agreement is near-optimal performance.

## Phase 2 — Case Mining + Procedural Scaffold (2-3 wk) — largest expected accuracy lift

**Status (2026-12-23):** the design is in `docs/superpowers/specs/2026-12-22-decision-case-learning-design.md` and replaces the bullets below where they differ. Built: the case store, cases from recorded clicks, simple review, use in prompts, export. Not built: reading chats and transcripts with a model, bulk review.

**Objective:** grow the case library and capture the decision procedure. **This phase mines *cases*, not claims.** The prior draft centered on extracting abstracted Fact/Preference/ReasoningPattern claims; that inherited human memory's compression habit on a substrate whose greatest strength is learning from verbatim examples. Abstractions also manufacture contradictions the underlying episodes don't have — keeping claims minimal shrinks Phase 4's workload at the source.

- New `services/twin_miner.rs`: batched background LLM extraction over imports (chat exports, **meeting transcripts** — strong sources of real decisions), trace events, and conversations → structured **decision cases** `{situation, options[], choice, verbatim_rationale, date, source_refs[]}` stored as `DecisionEpisode`-compatible records. The verbatim rationale is preserved, never paraphrased.
- **Two-axis router:** every extracted piece is classified onto one of the two axes and sent down the corresponding existing pipeline. *About-you* → twin pipeline (cases, constitution candidates with evidence links, facts), enters as `Candidate` behind the review gate. *Knowledge* → vault pipeline as normal notes (`draft → evidence → canonical`), wikilinked and hub-clustered like any other note. One transcript yields both: "chose vendor A over B because of lead-time risk" → case; "vendor B's lead times run 6-8 weeks" → knowledge note. CVs, articles the user appears in, and quoted/recurring reading material route primarily to the **knowledge** axis (fact sources + salience), not the identity axis.
- **Evidence-class weighting** for about-you claims — miner confidence scales by how *revealed* (vs performed) the source is: revealed choices (decisions with outcomes, debate winners, user edits) > spontaneous transcript utterances > Canvas prompts (strong for deliberative criteria and values, zero for interpersonal style — people perform less impression management toward an AI, but prompting register carries no social behavior) > everything else. Self-descriptions and quoted material are weak *identity* evidence on their own; their proper home is the knowledge axis or as receipts under a constitution item.
- **Secondary output only:** durable facts (→ bitemporal fact store) and explicit self-statements in the user's own words (→ constitution candidates). No machine-paraphrased preference claims as a primary product.
- All mined items enter as `Candidate` behind the existing review gate with mandatory evidence links; provenance tag (`case-miner-v1`) so the harness attributes accuracy by source. Ollama-only mining mode for privacy. Dedupe before insert.
- **Procedural scaffold interview:** one-time, ~10 forced-choice + short-answer items on decision style (speed, risk posture, rejection criteria, who they consult); rendered into the always-on scaffold section of the twin prompt. Re-confirmable (resets `last_confirmed_at`).
- **Voice exemplar bank:** during mining, flag high-signal verbatim snippets and tag by register (meeting/chat/written); Simulation mode retrieves register-matched exemplars instead of style descriptions.
- **Bulk review** in `TwinReviewView.vue`: multi-select, accept/reject-all, keyboard shortcuts, grouping — mining multiplies candidate volume and per-item review will not survive it.

**Measured by:** external replay delta before/after the mining backlog; acceptance rate of mined cases (target >60%).

## Phase 3 — Situation-Similarity Retrieval (1.5-2 wk)

**Objective:** the right cases surface for new situations. The primary index is the **case library** — "what did this person choose in the most similar past situations?" is the single highest-value retrieval question in the system. Notes/chunks are the secondary index.

- Add `EmbeddingProvider`, the unimplemented upgrade named in `services/similarity.rs`. `SimilarityProvider` today is sparse TF cosine (`encode` and `similarity`); `encode_batch` is not on the trait. Extend `services/ollama.rs` with `/api/embeddings` (default `nomic-embed-text`). Local-only embedding keeps privacy trivial.
- Embed: **decision cases (situation + options text)** first; then chunks, records, constitution items, correction-bank entries, voice exemplars.
- Vector store: flat sidecar table `(id, kind, model, content_hash, dim, vec_blob)`; brute-force cosine is fine at desktop scale; no ANN dependency.
- Hybrid scoring `score = α·norm(BM25) + (1-α)·cosine` (α ≈ 0.4) for case selection and chunk retrieval; replaces keyword-overlap in twin context assembly.
- **Graph-neighbor expansion:** when a case or note is selected, optionally pull 1-hop linked neighbors (typed-link weighted, budget-capped) — the mechanism already exists for notes via `graph_hop_depth`; extend neighbor *content* inclusion to twin context and traverse `RecordLink` edges the same way.
- **Status-weighted knowledge retrieval into twin context:** the priority-scoring status boosts already exist — twin context assembly applies them so canonical notes dominate the knowledge slots, evidence-status notes surface lower, drafts barely at all (Architecture E).
- **Reference-frequency salience:** count how often a note/source is referenced in prompts, transcripts, and conversations; high counts add a retrieval boost term to the existing priority scoring and trigger a promote-to-canonical suggestion. A counter plus a boost term — not a new system.
- **Constitution receipts at assembly time:** each included constitution item is rendered with 1-2 of its linked verbatim evidence excerpts (Architecture B); the excerpt lookup rides the same retrieval infrastructure.
- Lazy + background indexing keyed by content hash; if Ollama is absent, degrade to lexical and tag the mode into `context_version`.

**Measured by:** external A/B — identical replayed episodes, lexical vs hybrid case retrieval.

## Phase 4 — Temporal Validity (1 wk, shrunk from the prior draft)

**Landed in the tree:** the user can close or replace a user record or Constitution item, with an optional date and their own reason. Prompts use only what is true now, plus up to three fitting changes of mind with their reason. The export carries both kinds of time and `belief_changes.jsonl`. Design: `docs/superpowers/specs/2026-12-22-twin-record-dates-design.md`. **Still open:** `last_confirmed_at`, suggestions for statements that disagree, `find_contradictions`, and dates on vault notes.

**Objective:** the twin reasons from the user's *current* world. The prior draft planned semantic belief-revision machinery; most of that workload was self-inflicted by claim over-abstraction and disappears with case-first Phase 2. What remains:

- **Bitemporal facts:** populate `valid_from`/`valid_until`; a changed fact end-dates the old row (versioning, not conflict). Context assembly uses only currently-valid facts; add `last_confirmed_at`, reset on re-confirmation.
- **Rare genuine conflicts** (value drift between explicit self-statements): flag via embedding similarity + cheap LLM verifier; resolve via review cards — **newer supersedes** (creates the `supersedes` `RecordLink`), **both true / context-dependent**, **older still correct**. Time is a *prior* favoring the newer statement, never an auto-verdict; no silent supersession.
- Context assembly: exclude superseded records; annotate unresolved conflicts explicitly rather than silently picking one.
- Rewire `find_contradictions` (`services/retrieval/contradictions.rs`) to the same path.

**Measured by:** external replay delta; miss-tagging at reveal ("twin used outdated info").

## Phase 5 — Targeted Case Acquisition (2 wk)

**Objective:** fill empty regions of case-space — the precise meaning of "information gain" here is *ask where the case library has no neighbors*. Each answer is simultaneously a context exemplar and an eval point (sealed prediction first → grows N).

Anti-fatigue mechanics are first-class requirements, not polish:

- **Single capped inbox:** all elicitation (interview items, conflict cards, mined-case review) flows through one queue, hard-capped (~5 items/day surfaced). The system may *generate* more; it may not *show* more.
- **Forced-choice only** for elicitation — no free-text essays; optional one-line rationale.
- **Earn-the-right-to-ask:** an item enters the queue only if its expected information gain clears a bar (no nearby cases, or the harness shows a weak domain). No generic "tell me about yourself" items, ever.
- **Auto-expiry:** stale candidates and unanswered items expire silently; an old queue is a guilt list, not a dataset.
- **Warm-moment piggybacking:** post-decision reveal is the one moment users tolerate one extra question ("would you decide the same way for a smaller amount?") — one item max, skippable.
- Decision UX: structured option chips on Decision tiles (the main parse-failure source); pending-reveal reminders.
- Passive signals (low-creep, already in-app): debate-winner choice, copy/export of one response over another, **user edits to twin output** (an edit is a free correction-bank entry). Skip dwell-time/keystroke tracking.

**Measured by:** external coverage maps (case density per domain) and agreement trend in previously-weak domains; queue answer-rate (>70% target — below that, the gain bar is too low).

---

## Risk Register

| Risk | Mitigation |
|------|------------|
| **Small-N noise** | Wilson CI always reported externally; replay multiplies effective N; micro-decisions count; success claimed only when CI lower bound > 70% |
| **Ceiling misread** — chasing 80% when user self-consistency is lower | External harness estimates test-retest consistency via disguised repeats; target interpreted relative to it |
| **Prediction leakage** — twin's visible answer influences the choice | Sealed predictions; `initial_leaning` captured pre-answer; influence rate exported as honesty metric |
| **Prior bleed-through** — model reasons like an assistant, not the user | Procedural scaffold; demonstrations-over-declarations; frame-then-decide and critic-pass variants; per-model agreement comparison externally |
| **Structured-output failures** (esp. local models) | Parsing fallback chain → one-tap adjudication; option chips |
| **Mined-case hallucination** | Candidate-gated review, mandatory evidence links, verbatim-rationale requirement (paraphrase is a rejection criterion), acceptance-rate monitoring |
| **Privacy regressions** | `rejected`/`private`/`no_train` enforced at four choke points: miner input, embedding store, context assembly, export |
| **Ollama absent** | Every path degrades to current lexical/heuristic behavior; mode tagged into `context_version` |
| **Elicitation fatigue** | Capped inbox, auto-expiry, forced-choice, information-gain bar, warm-moment placement |
| **Distribution shift** — replay scores history, not future | Replay treated as regression detector; live sealed predictions remain the headline metric |

## Sequencing Summary

| Phase | Theme | Effort | Primary impact (error-budget row) |
|-------|-------|--------|------------------------------------|
| 0 | Context hygiene, case-first prompt shape, versioning | 2-3 days | Conditioning (S/N) + baseline integrity |
| 1 | Sealed predictions, correction bank, export | 1.5-2 wk | Creates the optimizer loop |
| 2 | Case mining, two-axis router, procedural scaffold, voice bank, bulk review | 2-3 wk | Coverage — largest expected lift |
| 3 | Case-similarity embeddings, graph-neighbor expansion, status-weighted knowledge + receipts | 1.5-2 wk | Retrieval |
| 4 | Bitemporal facts, rare-conflict resolution | 1 wk | Coverage (staleness) |
| 5 | Targeted acquisition, anti-fatigue elicitation | 2 wk | Coverage in empty case-space + raises N |

Conditioning-catalog variants (contrastive pairs, frame-then-decide, generate-then-rank, critic pass, ensemble) slot in *after Phase 1* as `context_version` experiments at any point — they are policy changes, not infrastructure. Total ≈ 8-11 person-weeks. The 80% target becomes statistically defensible once ~100+ sealed episodes accumulate; external replay gives a directional read within weeks of Phase 1.

## Critical Files

- `frontend/src-tauri/src/models/twin.rs` — `DecisionEpisode` extension (`TwinPrediction`), `RecordLink`, `valid_from`/`valid_until`, export models
- `frontend/src-tauri/src/services/twin/records.rs` — `twin_record_relevance`, `select_context_records`, `is_fixed_sentence`
- `frontend/src-tauri/src/services/twin/export.rs` — JSONL export splits
- `frontend/src-tauri/src/services/twin/decisions/mirror.rs` — `select_decision_cases`
- `frontend/src-tauri/src/services/twin_miner.rs` — planned case mining from imports and traces; not in the tree
- `frontend/src-tauri/src/commands/canvas/twin_prompt.rs` — `build_twin_context_prompt` (selection policy lives here)
- `frontend/src-tauri/src/services/similarity.rs` — TF-IDF `SimilarityProvider` (`encode`, `similarity`). `EmbeddingProvider` is not implemented.
- `frontend/src-tauri/src/services/ollama.rs` — chat, streaming chat, model list, and status. No embeddings endpoint.
- `frontend/src-tauri/src/services/retrieval/mod.rs` — graph-neighbor expansion for notes
- `frontend/src-tauri/src/services/retrieval/priority.rs` — status and recency boosts. A reference-frequency salience term is not implemented.
- `frontend/src/views/TwinReviewView.vue` — workspace shell (overview, decisions, review, setup, config, guide). No capped inbox, bulk review, or conflict cards.
- `frontend/src-tauri/src/commands/canvas/streaming.rs` — spawns `run_sealed_twin_prediction` when a decision has at least two options
- `frontend/src-tauri/src/services/twin/decisions/mod.rs` — `update_decision_outcome`, `attach_prediction`
