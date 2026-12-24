# Grafyn Native RAG Twin Spec

## Summary

Grafyn's first native twin is a Canvas context mode, not a newly trained model. It combines a configured Twin Identity, the existing vault retrieval pipeline, reviewed Constitution items, and reviewed twin records so a selected model can answer with the user's notes, preferences, reasoning patterns, and explicit negative boundaries in view.

This milestone ships the usable RAG twin path with first-person Simulation. It does not add personality tests, a local model runtime, or scratch training.

## Current Capture Layer

Stage 1 already captures explicit and passive evidence:

- Canvas feedback: accept, reject, correction, ranking, and captured insight.
- Canvas behavior: branching, model comparison, debate, regeneration, note export, and think-harder flows.
- Notes behavior: note creation/update and canonical promotion.
- User records from feedback and interview notes: `fact`, `preference`, and `reasoning_pattern`. Canvas and notes behavior is stored as trace events; no record is made from it.
- Review states: `candidate`, `endorsed`, `rejected`, `private`, and `no_train`.

Approved and candidate records are stored separately from rejected records during export. Rejected records are negative evidence for future pipelines, not live personalization context.

## Native RAG Twin Architecture

Twin Mode lives inside Canvas as `context_mode: "twin"` and reuses the existing model execution path.

Context assembly:

- Require Twin Identity name and role/context before Simulation mode can run.
- Inject Twin Identity before Constitution so the model has a first-person operating identity before it receives priors and evidence.
- Retrieve relevant vault notes/chunks through Grafyn's existing retrieval service.
- Include approved twin records: `endorsed` only. Records that older versions approved by themselves (`auto_promoted`) load as `candidate`. The fixed sentences older versions wrote (`local-signal-v1`) are left out of prompts, review and the exported records unless the user endorsed them; their files stay on disk, and old reflection cards and predictions still quote them. A Constitution item copied only from such left-out sentences is left out too, also an Active one, unless the user reviewed the item itself.
- Include candidate records only when locally relevant to the prompt.
- Include approved learned cases next to decided decisions, at most five together. The decisions come first; a case takes a place they leave free, and only when it shares a word with the prompt. A case is a choice the user clicked in a chat (debate side, ranking, Matches Me, Not Me) with a reason they typed; on a Decision tile it stays a record. Leave out cases that are not approved, cases from a chat with local answers when the prompt goes to OpenRouter, and, for a decision, cases from its own chat.
- Leave out a case that holds the words of a private or `no_train` statement, also with other punctuation or as one sentence of a longer text, and a case about an answer that may repeat something private. A private or `no_train` case hides every statement, decision and case that holds the words of its question or its reason, for a decision in its question, its "Why?", its other notes, and options of three or more words. One word, such as "No." or "Money", counts only when it is the whole text, and not in the notes of a decision. The action gap made from a hidden decision is hidden too.
- Leave out what follows something private in its branch, also through a debate or below the same private question asked again (not a short one such as "What do you think?"): cases, and verdicts that are records, because their text quotes the debate. In a chat from before learned cases, only the direct link is known: a verdict on an answer that came from something private stays, and the export replaces its text.
- Decisions have no such rule about local answers: a decision made in a chat with Ollama answers, with its "Why?", can be in a prompt that goes to OpenRouter, as before learned cases.
- Exclude `rejected`, `private`, and `no_train` records from live answer context, together with every Constitution item and action gap copied from them. Marking such a copy `private` or `no_train` hides its source record too, until the copy is taken out of that state. The rule is about the text: while a record or Constitution item is `private` or `no_train`, open or ended, every other one with the same text is hidden too, wherever it came from. A private action gap counts the same way for the sentence it was made from. One exception: a private record that Grafyn wrote itself (a fixed sentence or a ranking) hides no other record or Constitution item that only has the same words. A ranking is only hidden by its own mark or that of a copy made from it.
- Exclude records and Constitution items that have ended or have not started yet. A statement with unknown dates counts as true.
- Include at most three changes of mind that fit the prompt and have the user's own reason. The old text appears only there, as the past. Leave out a change whose old text is true again. Leave out a change from or to a private text too, also when only a private fixed sentence has that text, because statements that close together share one reason. A ranking shares its reason with nothing, so only its own mark counts.
- Store used note ids and twin record ids on the prompt tile and trace event. The ids of both sides of each change of mind are on the trace event and in the `context_refs` of a sealed prediction, not on the tile.

The model receives a system prompt with separated sections:

- `Twin Identity`
- `Past Decision Cases` (decisions and approved learned cases), each with the day it was recorded and the reason in the user's words when there is one. A model's words carry its name
- `How I Changed My Mind`, only when a change is selected
- `Reviewed Constitution`
- `Action Gap Risks`
- `Relevant Evidence`
- `Approved User Records`
- `Tentative Candidate Records`
- `Answer Instructions`

Candidate records are labeled as unreviewed hypotheses and must not be treated as facts.

## Answer Modes

Twin Mode supports two answer modes:

- `advisor`: decision-support mode. It uses reviewed memory to help the user reason, while separating grounded evidence from recommendation.
- `simulation`: first-person configured twin voice. It says `I am {twin_name}`, reasons from the configured role/context, and continues the documented reasoning pattern using selected evidence and reviewed Constitution.

Advisor stays a decision-support assistant. Simulation maximizes mimicry in the model-facing prompt; the app UI and docs disclose that it is a configured twin simulation.

## UI and Review

Twin Mode prompt context includes:

- Twin Identity
- past decisions
- changes of mind
- reviewed Constitution
- action gaps
- notes
- approved twin records
- tentative candidate twin records

Twin Review remains the place to endorse, reject, private, or no-train records. Canvas feedback continues to feed the evidence loop after each answer. A click with a typed reason waits in **Learned Cases** instead.

**Changed…** on a record or Constitution item says that it is still true, no longer true, or replaced, with an optional date and the user's own reason. The old statement moves to history and is never overwritten. A newer statement never closes an older one by itself.

## Decision Ledger Follow-Up

Better decisions require outcome feedback, not only personalization. The next milestone should add a structured decision ledger:

- decision
- options
- chosen option
- rejected options
- assumptions
- expected outcome
- confidence
- review date
- actual outcome
- lesson learned

That loop makes calibration and decision-quality analysis possible.

## Scratch-Trained Model Discussion

Training a language model from random initialization only on one person's data is not this milestone. One person's data is usually too small to train language ability or general reasoning from scratch.

More realistic later components:

- a personal retriever trained on Grafyn data
- a preference/ranking model from accept/reject/rank/correct feedback
- local embedding or clustering over notes and traces
- a decision-pattern classifier
- a small adapter on top of a general base model

The v1 twin should therefore be Twin Identity plus native RAG and reviewed behavioral records. Scratch-trained personal models remain a research path after the data contract and decision/outcome records are stable.
