# Start and end dates for twin records

Status: the owner approved the Changed form (type or pick), dates on Constitution items, and dates on past decisions on 2026-12-22. Open: whether closed records stay in the training files (section 7). Nothing is built. This is Phase 4 of `TWIN_ACCURACY_ROADMAP.md`, reduced to the smallest version that works end to end.

Written against commit `34fc8aa` (PR #152), which is not merged yet. All file references are to that commit.

## Outcome

When the owner changes their mind, the old statement is closed, not overwritten. The twin uses only what is true now. The old statement stays visible as history, and an old prediction keeps what was known when it was made.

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
}
```

A statement is true now when its start is unknown or has passed, and its end has not passed. With an unknown end date, the last entry's `ended` decides. One function in `models/twin.rs` answers this, and everything else calls it.

An end date is the first day it was no longer true. In a replacement, one date is the end of the old statement and the start of the new one.

### 2. Unknown dates and old records

- An empty date means unknown and is stored as unknown. No import, creation or "today" date is ever filled in for it.
- Records from before this change have no dates and no history. They stay valid.
- The screen shows "Start unknown" next to "Saved 3 Nov 2026", so the two cannot be confused.

### 3. In the Twin Workspace

One new button, **Changed…**, on each User Record and Constitution card. It opens a small form with three choices:

- **Still true:** set or correct the start date. On a closed statement it opens it again.
- **No longer true:** with an optional end date.
- **Replaced:** type the new text or pick an existing record, with an optional date of change. The new statement gets a `supersedes` link to the old one and counts as endorsed, because the owner said it.

Nothing closes without Save. Grafyn shows dates and never closes or replaces a statement because another is newer.

The record filter gets a **No longer true** choice. Closed records appear there with their dates, state and replacement, and leave the other lists and the review count. Closed Constitution items move to a collapsed History section in their tab.

### 4. Copies follow

- One Save covers every exact copy: records with the same text and the Constitution items made from them. The form says how many. Opening again covers the same group.
- An action gap gets no dates, because it describes one event. It is hidden when all records it came from are closed or rejected, as happens for rejected ones today.
- Closing an item that came from Setup also takes its line out of Setup, and a replacement swaps the line. Removing a line in Setup closes the item with an unknown end date and no longer deletes it. Correcting a typo there therefore leaves the old wording in History.
- "Run Constitution" does not make a closed item again from a note, and does not delete closed statements whose note is gone. A new record with the same text, or a line typed again in Setup, counts as true now.

### 5. Privacy

- Closing never changes a statement's state. A closed Private or No Train record keeps hiding itself and its copies, because `private_ids` does not look at dates.
- If the old statement is covered by `private_ids`, a typed replacement starts as Private, or No Train if the old one was. Otherwise the new text could reveal the old. A picked record that is not already Private or No Train is changed the same way.
- The export drops `supersedes` links and `replaced_by` ids that point to a private statement.

### 6. Prompts and sealed predictions

- Closed and not-yet-started statements join `hidden_ids`. That one place covers records, Constitution items, gaps and sealed predictions. The memory digest skips them too.
- The set of records in a prompt changes, so `TWIN_CONTEXT_VERSION` moves to `ctx-v4`, and the harness can keep old and new predictions apart.
- A sealed prediction stores the ids of what it saw. A replacement is a new record and no text is edited, so an old id always leads to the old text.
- Each past decision in the prompt gets the date it was recorded, and the prompt says that a newer statement may reflect a change of mind but is not right merely because it is newer.

### 7. Export, `bundle_schema_version: 7`

- User Record and Constitution rows carry `valid_from`, `valid_until`, `is_current` and `validity_history`.
- To know what Grafyn knew at time T, the harness reads the history entries with `recorded_at` up to T. No entry means valid with unknown dates.
- Proposed, not decided: closed records stay in `approved_user_records.jsonl` with their dates, and are left out of `train`, `eval` and `holdout`. The manifest counts them. A training run that ignores dates then cannot learn an old belief as a current one.

## Tests

1. A closed record is in no prompt, and is in History.
2. The same for its Constitution copy, an exact duplicate, and a gap made only from it.
3. An unknown start or end stays empty after save, reload and export.
4. A record file from before this change loads, is valid and is in prompts.
5. Replace closes the old statement, links the new one and uses one date for both.
6. A prediction sealed before a change keeps its text and ids. The export shows the change with a later `recorded_at`.
7. A closed Private record hides exactly what it hid before, in prompts and export. Its replacement starts Private, and no id of it leaves through a link.
8. "Run Constitution" does not bring back a closed item from a note. Removing a Setup line closes its item.
9. A future end date keeps the statement valid until that day. An end before the start is refused.
10. Frontend: the form sends empty dates as empty, and closed records leave the review count.

Then all suites, and clippy for both feature sets. The real app is not started.

## Left out

- Automatic "these two disagree" suggestions with a model, and the change to `find_contradictions`. The learning project will suggest replacements, and this gives it the button to point at.
- `last_confirmed_at`: endorsing already stores its time in `promotion_history`.
- Dates less exact than a day. Someone who knows only "2024" leaves the field empty.
- A "Changed…" button on digest cards, because one card can stand for several records.

## Limits to know

- Vault notes that state the old belief can still be found and quoted. Notes have no true-until date, and this project does not add one.
- Dates on past decisions help the model weigh them. They do not guarantee it.

## Order of work

1. PR #152 is merged.
2. The learning project (`Teach the twin from your real words`) says whether User Records, Constitution items and Action Gaps become one type. If yes, that merge comes first and the dates are added once. If no, the dates come first, so new records can fill `valid_from` from their source.
3. The two projects are not built at the same time. Both change `models/twin.rs`, `records.rs`, `constitution.rs`, `digest.rs`, `export.rs` and the Memory and Constitution tabs.
