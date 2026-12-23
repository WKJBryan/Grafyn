# Start and end dates for twin records

Status: approved by the owner on 2026-12-22 and built. Two independent reviews then found 25 and 18 problems; this text describes the rules after their fixes. This is Phase 4 of `TWIN_ACCURACY_ROADMAP.md`, reduced to the smallest version that works end to end.

Written against commit `34fc8aa` (PR #152, since merged as `0f89ea0`). "What the code does today" describes that commit, before this change.

## Outcome

When the owner changes their mind, the old statement is closed, not overwritten. The twin treats only what is true now as current, and sees an old statement only as the past, next to the reason it changed. The old statement stays visible as history, and an old prediction keeps what was known when it was made. Each change also keeps the owner's reason, because the reason shows how they think.

"Statement" below means a User Record or a Constitution item.

## What the code does today

| Finding | Where | Why it matters |
|---|---|---|
| `valid_from` and `valid_until` exist on User Records. Nothing fills them, and no prompt reads them. | `models/twin.rs`, `services/twin/records.rs` | The fields can be used as they are. |
| An empty `valid_until` cannot say "it ended, I don't know when". | `models/twin.rs` | One more piece of data is needed. |
| Constitution items are copies of records, or come from notes and Setup lines. They have no dates. | `services/twin/constitution.rs` | Closing only the record leaves its copy in the prompt. |
| Removing a line in Setup deletes its Constitution item. | `remove_dropped_setup_items` | That is overwriting: the history is gone, and old predictions name an id that no longer exists. |
| `hidden_ids` decides what the twin may not see. `private_ids` decides what may not leave the PC. | `services/twin/constitution.rs` | Closed statements go into the first and never touch the second. |
| "Run Constitution" makes an item again when the existing one is hidden. | `blocks_same_text` | Without a rule, a closed item made from a note comes back. |
| Past decisions are in the prompt without a date, with the instruction to weigh them above records. | `format_decision_case`, `build_twin_context_prompt` | An old decision can overrule a new statement. |
| No screen or command creates a record from typed text. | `commands/twin.rs` | "Replace" needs one. |
| Nothing asks why a statement changed. `RecordLink` holds only a type and an id. | `models/twin.rs` | Without the reason, a change shows what happened and not the thinking. |

## Design

### 1. Two kinds of time

- **True from / true until:** when it was true in the owner's life. These are the existing `valid_from` and `valid_until`, also added to Constitution items.
- **Recorded:** when Grafyn learned it. `created_at` already says this for the statement itself. Each later change of dates adds one entry to a new list, `validity_history`, which is never rewritten:

```rust
pub struct ValidityChange {
    pub recorded_at: DateTime<Utc>,
    pub valid_from: Option<DateTime<Utc>>,
    pub valid_until: Option<DateTime<Utc>>,
    /// The owner said it ended. `valid_until` stays empty when they don't know when.
    pub ended: bool,
    pub replaced_by: Option<String>,
    /// The owner's own words. Empty when they gave no reason; the app never writes one.
    pub why: Option<String>,
    /// The owner only took the line out of Setup, without "Changed…".
    pub removed_from_setup: bool,
}
```

A statement is true now when its start is unknown or has passed, and its end has not passed. With an unknown end date, the last entry's `ended` decides. One function in `models/twin.rs` answers this, and everything else calls it.

An end date is the first day it was no longer true. In a replacement, one date is the end of the old statement and the start of the new one.

A date is stored as the owner's local midnight in UTC. The form shows it in the PC's current zone, and sends a day that was not touched back as the stored moment, so saving a reason in another zone does not shift the day.

### 2. Unknown dates and old records

- An empty date means unknown and is stored as unknown. No import, creation or "today" date is ever filled in for it.
- Records from before this change have no dates and no history. They stay valid.
- The screen shows "Start unknown" next to "Saved 3 Nov 2026", so the two cannot be confused.

### 3. In the Twin Workspace

One new button, **Changed…**, on each User Record and Constitution card. It opens a small form with three choices:

- **Still true:** set or correct the start date. On a closed statement it opens it again. The form says that this takes away the end date, the reason and the replacement.
- **No longer true:** with an optional end date.
- **Replaced:** type the new text or pick a record or Constitution item that is true now, with an optional date of change. One that has not started yet can only be picked with a date, or the owner would have no view until it starts. For the same reason the date of a saved, planned replacement cannot be cleared. Typed text that an open statement already has uses that statement, so saving again after a failed save makes nothing twice. The new statement gets a `supersedes` link to the old one and counts as endorsed, because the owner said it.

**No longer true** and **Replaced** also ask "What changed your mind?". The answer is stored word for word. It can stay empty and be added later, and Grafyn never fills in a reason of its own. Adding a reason to a saved change, or saving the same change again, changes nothing else: not the new statement, its dates or its state, and no Setup line. Only a corrected day of the change also moves the start of the new statement.

Nothing closes without Save. Grafyn shows dates and never closes or replaces a statement because another is newer.

The record filter gets a **No longer true** choice. Closed records appear there with their dates, reason, state and replacement, and leave the other lists and the review count. Closed Constitution items move to a collapsed History section in their tab, with the same review buttons as open ones. The review buttons of a card are hidden while its form is open, because a review can move the card and lose the typed text.

### 4. Copies follow

- One Save covers every exact copy: records with the same text and the Constitution items made from them. The form says how many. Opening again covers the same group. Statements without an end are one group, also one that has not started yet. Statements that got their end in the same change, also one still ahead, are another. The number in the form follows the same groups.
- An action gap gets no dates, because it describes one event. It is hidden when all records it came from are closed or rejected, as happens for rejected ones today.
- Closing a statement also takes every Setup line with its text out of Setup, in any of the five lists, and a replacement swaps the line. Removing a line in Setup closes the item with an unknown end date and no longer deletes it. Correcting a typo there therefore leaves the old wording in History. A replacement that already has a planned end is not put in Setup. A new line whose text is an open statement elsewhere, for example one picked from another list, takes over its dates.
- "Run Constitution" makes nothing again from a note that has the text of a closed or private statement, and does not delete closed statements whose note is gone. A new record with the same text, or a line typed again in Setup, counts as true now, except when a review of the old item (Private, No Train, Reject) keeps it out. A line that a replacement put in Setup follows that replacement: once the owner rejects it or makes it private, saving Setup with the line unchanged does not bring it back. Typing the line again does, and so does Keep or Soften on its principle while that has no end, not even a planned one; this also takes back the rejection of the record.

### 5. Privacy

- Closing never changes a statement's state. A closed Private or No Train record keeps hiding itself and its copies, because `private_ids` does not look at dates.
- The rule is about the text. While a statement with a text is Private or No Train, open or closed, no other statement with that text is in a prompt or the export, whether it came from a record, a note, Setup or a replacement. Setup and "Run Constitution" make no new item for such a text. A private action gap counts the same way for the sentence it was made from. One exception: a private record that Grafyn wrote itself (a fixed sentence of older versions, a ranking) does not hide the owner's own record or principle with the same words. A ranking and its changes are only hidden by its own mark, because every ranking with the same order has the same text. One case is different: a principle that older versions made from a ranking can end in the same change, and when it is private, that change is left out.
- If the old statement is covered by `private_ids`, a typed replacement starts as Private, or No Train if the old one was. Otherwise the new text could reveal the old. A picked record that is not already Private or No Train is changed the same way. This happens once: when the same change is saved again, the state the owner gave the new statement since then stays.
- A typed replacement with a text that is private somewhere else starts Private.
- The export drops `supersedes` links and `replaced_by` ids that point to a private statement.
- A reason can quote both statements. If either is covered by `private_ids`, or any private statement has its text, the reason and the whole change row stay out of the export and the prompt. Here a private fixed sentence counts too: when it closes together with the owner's own statement, both store the same reason.

### 6. Prompts and sealed predictions

- Closed and not-yet-started statements join `hidden_ids`. That one place covers records, Constitution items, gaps and sealed predictions. The memory digest skips them too.
- The set of records in a prompt changes, so `TWIN_CONTEXT_VERSION` moves to `ctx-v4-belief-dates`, and the harness can keep old and new predictions apart.
- A sealed prediction stores the ids of what it saw. A replacement is a new record and no text is edited, so an old id always leads to the old text.
- Each past decision in the prompt gets the date it was recorded, and the prompt says that a newer statement may reflect a change of mind but is not right merely because it is newer.
- Grafyn trains no model, so its own twin learns from a change only if the prompt shows it. A new section, "How I changed my mind", holds at most three changes that fit the question and have a reason, written as "I used to think …. Now I think …, because …", or "I no longer think that, because …" when nothing replaced it. The old text is in the prompt only there, as the past, never as a current record or principle.
- A change without a reason does not appear there. Changes with a private or rejected statement on either side are left out, and so are changes whose old text is true again. When the new text is true again in another statement, the prompt says "Now I think" and not "Then I thought".
- The ids of the statements shown go into `context_refs`, so a prediction's text is still withheld if one becomes private later. The section shares the existing token budget and is part of `ctx-v4`.

### 7. Export, `bundle_schema_version: 7`

- User Record and Constitution rows carry `valid_from`, `valid_until`, `is_current` and `validity_history`.
- To know what Grafyn knew at time T, the harness reads the history entries with `recorded_at` up to T. No entry means valid with unknown dates.
- Closed records stay in `approved_user_records.jsonl` and in their own `train`, `eval` or `holdout` file, with `is_current: false`. No record ever moves between those files. A training tool must read `is_current`, or it learns old beliefs as current ones; the manifest says so and counts them.
- A new file, `belief_changes.jsonl`, holds the teaching examples. One row is one change: the old text, the new text if there is one, when it changed, when Grafyn first learned that it ended (a reason added later does not move this), and `why`. A change without a reason has `why: null`, so the harness can leave it out.
- A change row names its `split`: `holdout` if either statement, or any exported record with the text of either, is in holdout, else `eval` if one is, else `train`. Otherwise a training row could give away a held-out belief. For the same reason `why` is only in this file and never on the record rows.
- Exact copies give one row, not one each. Changes of rejected statements are left out, but a copy that is not rejected keeps the row. `excluded_counts.belief_changes` counts only what is left out for privacy.
- A line only taken out of Setup, without **Changed…**, is not a change of mind: it can be a corrected typo. It stays in History, is in no export file, and the manifest counts it in `excluded_counts.removed_setup_lines`. If the line had itself replaced an older statement, the row of that change keeps the old text and the reason, and names no new statement. Giving it a reason with **Changed…** makes it a change like any other.
- The manifest has `local_utc_offset`, the PC's UTC offset at the time of the export, because the dates are local midnights in UTC.

## Tests

1. A closed record is never in a prompt as a current record or principle, and is in History.
2. The same for its Constitution copy, an exact duplicate, and a gap made only from it.
3. An unknown start or end stays empty after save, reload and export.
4. A record file from before this change loads, is valid and is in prompts.
5. Replace closes the old statement, links the new one and uses one date for both.
6. A prediction sealed before a change keeps its text and ids. The export shows the change with a later `recorded_at`.
7. A closed Private record hides exactly what it hid before, in prompts and export. Its replacement starts Private, and no id of it leaves through a link.
8. "Run Constitution" does not bring back a closed item from a note. Removing a Setup line closes its item.
9. A future end date keeps the statement valid until that day. An end before the start is refused.
10. The reason is stored and exported word for word, an empty one stays empty, and it is on no record row.
11. A change row takes the stricter split of its two statements, and no record changes its split when it is closed.
12. A change with a private statement on either side has no row and leaks no reason.
13. "How I changed my mind" shows a closed statement with its reason, with or without a replacement. It leaves out changes without a reason and any with a private or rejected statement. The ids shown are in `context_refs`.
14. Frontend: the form sends empty dates and an empty reason as empty, and closed records leave the review count.
15. After any order of creating, marking private (also through an action gap), closing, replacing, reopening, saving Setup, running Constitution and reloading, no private text and no reason for a change from or to it is in a prompt or an export file.

Then all suites, and clippy for both feature sets. The real app is not started.

## Left out

- Automatic "these two disagree" suggestions with a model, and the change to `find_contradictions`. The learning project will suggest replacements, and this gives it the button to point at.
- `last_confirmed_at`: endorsing already stores its time in `promotion_history`.
- Dates less exact than a day. Someone who knows only "2024" leaves the field empty.
- A "Changed…" button on digest cards, because one card can stand for several records.

## Limits to know

- If the file of a private record is damaged, and no Constitution item or action gap was made from it, its text is unknown. A Setup line with the same text is then no longer hidden.
- A change teaches the thinking only when the owner writes the reason. Changes saved without one show only what changed.
- Vault notes that state the old belief can still be found and quoted. Notes have no true-until date, and this project does not add one.
- Dates on past decisions help the model weigh them. They do not guarantee it.

## Order of work

1. PR #152 is merged.
2. The learning project (`Teach the twin from your real words`) says whether User Records, Constitution items and Action Gaps become one type. If yes, that merge comes first and the dates are added once. If no, the dates come first, so new records can fill `valid_from` from their source. The owner decided on 2026-12-22: dates first.
3. The two projects are not built at the same time. Both change `models/twin.rs`, `records.rs`, `constitution.rs`, `digest.rs`, `export.rs` and the Memory and Constitution tabs.
