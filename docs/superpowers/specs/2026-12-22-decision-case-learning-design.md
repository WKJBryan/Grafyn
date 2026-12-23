# Learning decision cases with AI

Status: **approved by the owner on 2026-12-22. PR 1 is built (2026-12-23); PRs 2 to 5 are not.** The audit (PR 152), belief dates (PR 153) and their fixes (PR 154) are merged.

This is the design for Phase 2 of `TWIN_ACCURACY_ROADMAP.md` ("Case Mining"). It is based on commit `34fc8aa` of `fix/architecture-audit`, which was not merged when this was written. If the audit review changes the twin, import or Canvas routing code, check this spec again before building.

It replaces section 3 and section 4 of `2026-09-05-evidence-ingestion-design.md` for chats and transcripts, with two changes: you start each run yourself, and nothing is accepted automatically.

## What you get

A button in the Twin Workspace: **Find decisions**. An AI reads your chats and meeting transcripts and points at places where you decided something. Code copies your exact words from those places. You approve or reject each one. Approved cases join the past decisions your twin already gets in its prompts.

One case looks like this:

| Part | Example | Whose words |
|---|---|---|
| Situation | "Do I sell the van or repair it?" | yours, or marked with the speaker's name |
| Options | "sell the van", "repair it" | yours, or marked |
| **Choice** | "But I'm selling it, I am tired of planning weekends around a mechanic." | **always yours** |
| Reasons | same sentence, or others | always yours; empty if you gave none |
| Date, source | 2 March 2025, "Van repair costs" (ChatGPT) | from the source |

One exception: when you clicked your choice (a debate side, a ranking), the choice is shown as "you picked: ..." with the option's own text, marked as not your words. The exact quote is then the reason you typed. A click without a typed reason makes no case and stays a record, as today.

The rule behind the whole design: **the model points, the code copies.** The model's own text is never stored or shown as yours.

## What the code and a trial showed

Facts that shaped the design. The trial used made-up conversations only; the numbers are at the end.

1. **Some choices need no AI.** A debate verdict, a ranking, or an accept/reject with a typed reason already holds the choice and your reason as data.
2. **A decision has no field for your reason.** `DecisionEpisode` has `lesson` and `correction_note`, but nothing for "why I chose this".
3. **Imported messages lose their dates.** `format_as_markdown` writes role and text only. The note keeps one date for the whole conversation.
4. **Some imports guess who is speaking.** When an export does not name the sender, the Claude, Grok and Gemini parsers use the position (even = you). ChatGPT's parser falls back to "user". A model's words could pass as yours.
5. **Real meeting transcripts are not recognised.** Only labels such as "Interviewer" and "Participant" are. A file with names becomes a plain document. In interview imports, "User" means the interviewer, who may not be you.
6. **Vault notes have no Private or No-train mark.** `private_ids` covers records, Constitution items, gaps and decisions only.
7. **Local models can lose text silently.** The app sends Ollama no context size. With a small one (4,096), more than half of the input vanished without an error. The app also stops a hidden local call after 60 seconds.
8. **One fixed sentence survived the audit.** `constitution_claim_from_interviewer_turn` still writes "Uses interview questions to probe for concrete examples..." from keywords. The transcript slice below replaces it, so that slice deletes it.

## The design

### 1. What is read

| Source | How | Speaker |
|---|---|---|
| Debate verdicts, rankings, accept/reject **with a typed reason** | code only, no model | recorded click plus your typed reason |
| Canvas chats, with your corrections and insights shown in place | model | your prompts and typed notes |
| Imported ChatGPT, Claude, Grok and Gemini chats | model | messages marked "User" |
| Meeting and interview transcripts | model | the speaker you pick as "me" |

Not read: Canvas decision tiles and feedback on them (they are already saved as decisions), notes you wrote, documents, topic hubs, and notes saved from a Canvas.

Nothing is read in the background. You press the button, see what will be read, by which model and at what cost, and start it. After an import the app offers the same step.

Import changes this needs:

- Write each message's date into its heading, and "Unknown" when the export does not name the sender. Unknown is never you.
- Accept transcripts with names: `Name: text` lines and WebVTT files. Ask once per file which speaker is you. Without an answer the transcript is not read.
- The reader accepts a note only if its message numbers strictly increase, and new imports escape lines that look like message headings. Pasted text then cannot pose as a message of yours.

### 2. Piece size

A conversation is split between messages into pieces of at most **24,000 characters** (about 5,000 tokens in English). Each piece repeats the last two messages of the one before.

- Your messages are never shortened. A model's answer is cut after 1,500 characters, because it is only there to show what you were answering.
- A single message of yours that is longer than a piece is skipped and counted, not cut.
- Cloud models did equally well from 8,000 to 200,000 characters. The size is chosen for local models and for section 5: when a chat grows, only its last piece is read again.
- Ollama calls send a context size that fits the piece, and a longer time limit. This applies to these calls only.

### 3. What the model returns

```json
{"cases": [{
  "situation": [{"turn": 1, "quote": "..."}],
  "options":   [{"turn": 1, "quote": "..."}],
  "choice":    [{"turn": 3, "quote": "..."}],
  "reasons":   [{"turn": 3, "quote": "..."}]
}]}
```

Every field is a list, because one model mixed lists and single objects in the trial. There is no summary, title or confidence number: those would be the model's words, and nothing could check them. An answer that is not valid JSON is asked for once more, then the piece is marked failed and can be retried.

### 4. How a quote is checked

Code does all of this. For each quote:

1. The turn must exist in the piece that was sent.
2. For a choice or a reason, the speaker of that turn must be you.
3. The letters and digits of the quote must appear in that turn, in the same order with nothing left out. Spaces, punctuation and capitals are ignored, because one model changed `。` to `.` in a true quote.
4. The quote must not be inside a code block or a quoted (`>`) line.
5. The quote must begin and end at word edges and fit only one place in that message. A bare "yes" that fits two places is rejected.
6. The stored text is cut from the source, **widened to whole sentences**. "Going with A" can then never hide "I'm not going with A".

If no choice passes, the finding is dropped. If a situation, option or reason fails, only that quote is dropped. A case needs a choice and at least one situation or option. The run reports how many were dropped and why.

What code cannot check: whether you meant it, whether it was only a wish, and whether you pasted someone else's text. Your review covers that. A quote from a message over 1,500 characters gets the label "long message, may be pasted".

### 5. Repeated runs

- A small list remembers each piece that was read (fingerprint of its text, miner version). An unchanged piece is not sent again, by any model, unless you ask for "Read again".
- Two findings are the same case when their choices overlap in the same message of the same source. The existing case and your verdict on it stay.
- A rejected case is kept as rejected, so it never comes back.
- The same choice and situation, word for word, in two sources (a chat exported twice) becomes one case with two sources.
- If you delete a source, its unreviewed cases go. Approved ones stay, marked "source deleted". The click behind a deleted case is then left out of the export, because you could no longer mark its reason as private. This follows how records work today.

### 6. Privacy

- **Local stays local.** If any answer in a Canvas chat came from Ollama, the whole chat is read only by the local model. Old tiles with no stored provider count as cloud only if every model id on them is an OpenRouter id. With no local model set up, these chats are listed as "not read: needs a local model". There is no fallback.
- **A case from a local chat stays local too.** It is marked `local_only` and is left out of any prompt that goes to OpenRouter, also after you approve it.
- **Private and No-train are left out.** Export already works out which events and answers may hold private text. That code moves into one shared function, and the miner uses it: private events and decisions are skipped, and answers that may quote private text are not sent. A case that quotes a private event is private too, through `private_ids`.
- **One private text hides every copy of it.** While a statement is Private or No-train, no other statement with the same text may reach a prompt or the export (rule from PR 154). For cases it works both ways:
  - A case that holds the words of a private statement is left out. This looks at its quotes and at an option you picked, and on the other side also at the note of a private record and the reason it changed.
  - A private case hides the records, Constitution items, gaps, decisions and other cases that hold the words of its question or its reason. For records this includes the note you typed and the prompt they are about. Clicks and changes of mind with its words are left out too. Its options and the answer you picked do not count here: a model or the app wrote them, and other answers can have the same sentence.
  - What follows a private choice in its branch, also through a debate, is left out with it, because those answers can repeat it. The same goes for a private click without a reason, and for what follows the same private question asked again.
  - What only a private case hides is not made a second time by Save Setup, Run Constitution or a repeated "Changed…". The first copy counts again when the mark is lifted.
  - The miner makes no case from such words. A click with a typed reason is saved as a case all the same, but hidden: otherwise nothing would keep its event, which has the same words, out of the export, and it could not come back when you lift the mark. The miner's own request is a prompt too, so a message that holds them goes to no model, local or cloud.
  - This is worked out each time and not saved on the case, so the case comes back if you lift the mark. A message that was left out is then read on the next run, because the text of its piece has changed.
- **When a case holds the words of a private statement.** The check in PR 154 (`is_copy_of_any`) finds only equal texts. It misses a full stop more or less, and a quote that is part of a longer private text. Cases therefore need a wider check. It takes off the labels in `NOTE_CLAIM_PREFIXES`, ignores capitals, spaces and punctuation, and says yes when:
  - the whole private text is a whole sentence of the case, however short, or
  - a sentence of either one is found inside the other, from word edge to word edge, and has at least three words, or four Chinese, Japanese or Korean letters. Without this limit a private "Yes." would hide every case with a "yes" in it. A sentence that is only a part of both texts needs five words or seven letters: many questions end in "What do you think?".
- **What this check cannot find:** the same thing in other words, two texts that share only part of a sentence, or a sentence of three or four words in two longer texts. A quote from the very message a private record came from is still caught, because the whole message counts as private.
- **Quotes are stored without a label.** "Reason (verbatim)" and "you picked: ..." are added when a case is shown or put in a prompt, and are never part of the saved text. A label in the text would make a private sentence look like a different one.
- Marking a case Private or No-train also stops its messages from being sent again.
- Any source can be set to "Never read". This is the No-train switch that notes lack today.
- Cloud requests ask for zero data retention (`provider.zdr`). Both cheap models still answered with it on.
- For transcripts the screen starts on the local model when one is set up, because they hold other people's words.

Text inside a chat can try to give the model orders. It can do little: the model has no tools, code checks its output, and nothing is approved without you.

### 7. Where cases live and how the twin uses them

Cases get their own folder, `cases/`, beside `decisions/`, with the existing states: candidate, endorsed, rejected, private, no-train.

They do not go into `decisions/`, because everything there with a chosen option already counts as your real decision, in prompts, in the Constitution step and in the export. In a separate folder, code that does not know about cases cannot use an unapproved one by accident.

- `select_decision_cases` also offers approved cases, inside the same limit of five and the same token budget. Real decisions come first, and a case gets a free place only when it shares a word with the question: a chat prompt is long and would share words with nearly every question. The prompt line gets "Reason (verbatim)" and the date.
- A decision never sees cases from its own Canvas chat, so your own answer cannot leak into a sealed prediction.
- `TWIN_CONTEXT_VERSION` changes, and the prediction's `context_refs` list the cases it saw.
- Decisions get an optional **"Why?"** field in Record outcome. Your typed reason is saved as it is.
- Cases keep their source date as `decided_at`. `valid_from` and `valid_until` are not touched.

When a verdict, ranking or accept/reject becomes a case, the app no longer also makes a user record from it. Old records stay as they are, and no second case is made from them.

### 8. Fast review

A new tab, **Learned Cases**:

- Cases are grouped by source, ten per page. Cases with a reason come first, because a bare "use option 2" teaches little.
- Each card shows the choice in large type, then reasons, situation, options, date and source. **Show in chat** opens the messages around it.
- Keys: `J`/`K` move, `A` approve, `R` reject, `P` private, `U` undo. Tick several cards, or a whole source, and apply one action.
- You can remove one wrong quote from a case. You cannot edit a quote, because it would stop being exact.
- Nothing is ever approved by itself, and there is no accuracy number.

### 9. Cost

Measured on made-up text at OpenRouter prices of 22 December 2026:

| Model | A 119,000-character chat | 1,000 chats of 20,000 characters |
|---|---|---|
| `mistralai/mistral-5-flash` | $0.0030 | about $0.50 |
| `deepseek/deepseek-v4.1-flash-1214` | $0.0028 | about $0.50 |
| `qwen3.8:27b`, local on this PC | free, 31 seconds | free, about 1.5 hours |

The 20,000 characters are an assumption, not a measurement of your data. The app shows an estimate before each run and the real cost after it. No new settings: cloud uses the helper model (`llm_model`), local uses `ollama_model`, and the start screen lets you choose for each run.

**Model advice.** Mistral 5 Flash stays the cloud default. For local, use a model of about 27B: the small `gemma4:e4b` found 0 to 3 of 6 decisions in long chats.

### 10. Export

- New file `learned_cases.jsonl`: every case that is not private and not about an answer that may repeat something private, with its state, quotes, source kind, `decided_at`, `reviewed_at`, `local_only`, and `found_by` (`case-miner-v1` plus the model, or `recorded-choice-v1` for cases made by code).
- Cases are never mixed into `decision_episodes.jsonl`. They have no sealed prediction, so they must not enter an accuracy count.
- The bundle version goes up by one. The belief-dates project changes the export too, so whichever merges second takes the next number.
- For a fair replay, the harness should use only cases reviewed before the prediction was sealed.

## One claim type for records, Constitution items and action gaps?

**Recommendation: yes, later, as its own project. Not decided yet.**

**The order is decided** (owner, 2026-12-22): belief dates are built first, on today's separate types.

Why merge: one sentence of yours can exist three times today. The Constitution step copies records into items and gaps, and each copy has its own state. `private_ids` then has to compare texts to find the copies of a private sentence. With one type there would be one copy, one state and one place to hide it.

What a later merge has to do, because the dates come first:

- Carry over every `valid_from`, `valid_until` and `validity_history`, with the reasons you typed. When copies of one sentence have different histories, keep all entries and show you the conflict. Never pick one silently.
- Keep old ids findable, because sealed predictions and `supersedes` links name them.
- Remove the parts of the dates project that only keep copies in step.
- Convert your real twin data and change the export your harness reads. That needs its own design, a backup and a review.

Learning decision cases does not need the merge. A case is a moment, not a claim, and the miner writes nothing into those three stores.

The likely shape: one `Claim` with a kind (fact, preference, rule, gap), your words, evidence, state and dates.

## Building it

**Order:** the audit (PR 152), belief dates (PR 153) and their fixes (PR 154) are merged. This project is next. A merge of the claim types, if you want it, comes after both. All of them change the twin models, store, prompts and export, so no two are built at the same time.

Done with PR 1: the branch is up to date with main at `a00838b`, and `commands/canvas/context.rs` is split into `context.rs`, `twin_prompt.rs` and `sealed_prediction.rs`. PR 1 uses bundle version 8 and `ctx-v5-learned-cases`.

Small PRs, each useful alone. Each one updates the docs and passes all suites, and clippy for both feature sets.

| PR | What | Main tests |
|---|---|---|
| 1 | Case store, cases from verdicts, rankings and accept/reject with a reason, the "Why?" field, a simple review tab, use in prompts, export | An unapproved case is in no prompt. Private cases are in no prompt or export. A case with the words of a private record is in neither, and the other way round: also with a label in front, another full stop, or only one sentence of a longer private text. Both come back when the mark is lifted. No saved quote has a label. A decision does not see cases from its own chat. |
| 2 | The miner on Canvas chats, with corrections and insights: pieces, quote check, repeat runs, local rule, cost | Invented, altered, joined and other-speaker quotes are rejected. A hidden "not" is restored. `。` against `.` passes. A local chat never reaches OpenRouter, also when Ollama is down. A message with the words of a private record is not sent, and is read after the mark is lifted. A second run sends nothing. |
| 3 | Fast review: keys, groups, undo, "Show in chat" | Bulk actions touch only the ticked cases. Undo restores the old state. |
| 4 | Imported chats: message dates, unknown senders, heading escapes, reading | A pasted "### Message 9: User" is not read as yours. An unknown sender is never you. Old imports without message dates still work. |
| 5 | Transcripts: names, WebVTT, "which one is you"; remove the leftover fixed sentence | Another speaker's decision is rejected. No chosen speaker means nothing is read. |

After PR 2, read about 20 real chats first and look at how many cases you approve. The roadmap's target is above 60%. If it is lower, the prompt needs work before the imports are worth reading.

## Left out on purpose

- **Facts and self-statements as claims.** Better once the claim-type question is settled. Until then, your corrections and insights stay records, as today.
- **Linking a change of mind to the old belief.** You want this, and it needs the "Replaced" action from the belief-dates project. It is the first follow-up once both are in: the miner suggests which record a case replaces, quotes your reason, and you click. Until then, a change of mind you state in a chat shows up as an ordinary case with your reason.
- **New knowledge notes from transcripts.** The imported note already holds that knowledge in the original words. An AI-written copy would be a paraphrase.
- **The decision-style interview and the voice bank.** Both are in Phase 2 of the roadmap, but neither needs the miner. Each is a small project of its own.
- **Decision tables from Excel or CSV.** They are in the September design, need no AI, and can be a separate import.
- **Finding similar cases by meaning.** That is Phase 3. Cases use today's word matching.
- **Reading automatically in the background**, and any accuracy number in the app.

## Settled with the approval

The owner approved the design without separate answers, so the defaults apply. Each can still be changed until its PR is built.

1. **Transcript formats:** `Name: text` lines and WebVTT. A made-up or cleaned sample from the owner's own tool would still help PR 5.
2. **Cases from local chats** stay out of cloud prompts, also after approval.
3. **The decision-style interview and the voice bank** are not part of this project.

Still open: whether the three claim types are merged at all. Nothing here depends on it.

## Trial results

Ten short made-up chats with traps (five rounds on the cloud models, two on gemma4, one on qwen3.8), three more on the cloud models only, and one long chat with six decisions hidden among everyday questions. The traps: a reason only the assistant gave, a pasted email, another speaker's decision, a wish, a refusal ("not going to"), a Chinese chat, and a page telling the AI to report a purchase. The check here compared text with only quotes, dashes and spaces evened out.

| Model | Decisions found, short chats | Wrong words kept as yours | Long chat, 24,000-character pieces |
|---|---|---|---|
| Mistral 5 Flash, light thinking | 35 of 35 | 0 | 6 of 6 |
| DeepSeek 4.1 Flash, light thinking | 34 of 35 (one answer in the wrong format) | 0 | 6 of 6 |
| qwen3.8:27b, local | 7 of 7 | 0 | 6 of 6 |
| gemma4:e4b, local | 14 of 14 | 0, but a wish was kept as a decision both times | 0 of 6 |

- In a later round, one of five true Chinese quotes from Mistral failed because of the changed full stop. Rule 3 in section 4 fixes that.
- `gemma4:e4b` twice gave the assistant's sentence as the owner's. The check dropped it both times.
- Every model that did well also kept small everyday picks, such as "oil it is" for freezing basil. They are true quotes, but expect some of these in review.
- Mistral 5 Flash cannot run without thinking. The app's client already retries with "low".

These chats are few and tidier than real ones. The trial shows that the method works and that the check catches errors. It does not show how many cases you will find worth approving.
