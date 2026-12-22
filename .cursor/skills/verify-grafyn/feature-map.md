# Grafyn feature map

Grafyn is a local-first desktop app. A person writes markdown notes, searches and links them, compares models on a canvas, imports chats and documents, and reviews twin evidence. The same vault is also exposed to MCP clients through the `grafyn-mcp` binary. This map is the user-facing surface and the invariants a change has to keep.

Data lives in two directories the user picks (defaults `~/Documents/Grafyn/vault` for notes and a `data/` directory for indexes, canvas sessions, and twin files). Verification must use a fresh temp pair and leave the real directories untouched.

## Notes (`/`)

The home screen is the vault, with the graph in the center.

- Header: search (`Search notes...`), **Canvas**, **Twin**, Settings, and **+ New Note**.
- The left sidebar is a tree: Canvas Exports, a folder per first tag, Uncategorized, and Atomic Notes, plus a tag filter. Choosing a row opens the editor overlay on the right. Save and Delete live in that overlay. Delete asks for confirmation. **Earlier versions** appears there only when a later canvas save has changed the note; it shows the older texts by date, read-only.
- **+ New Note** opens a blank `draft` in that overlay. Tags are edited there. Status is `draft`, `evidence`, or `canonical`.
- The graph draws `[[wikilinks]]`. A typed link is written `[[Target Title]] (supports)`. The nine relations are `related`, `supports`, `contradicts`, `expands`, `questions`, `answers`, `example`, `part_of`, and `untyped` (a bare wikilink).
- With no note open, the right sidebar is the link-suggestion inbox. With a note open, it shows backlinks.
- Settings is where the vault path, OpenRouter key, Ollama, and the Claude Desktop MCP snippet are changed. **Import Content** opens `/import`. **Send Feedback** opens the feedback dialog.

Invariants:

- A note is a markdown file with YAML frontmatter (`note_id`, `title`, `status`, `tags`, timestamps). The body is the part the user typed.
- Writes land through an atomic temp-file rename. A finished save leaves no `*.tmp-*` file beside the note.
- An editor save indexes search, chunks, the link graph, and link discovery before it returns. Topic-hub sync is scheduled 750 ms later (`commit_note_write_deferred`). When that task runs, it still calls `sync_topic_hubs` over the whole vault.
- Status strings outside `draft`, `evidence`, and `canonical` are rejected by the MCP tools and do not change the file.
- Wikilink targets resolve by note title. `[[Harbor Note]] (supports)` is an outgoing `supports` edge. The backlink stored on the target uses the reverse relation: `supports` reverses to `related`, `questions` reverses to `answers`, `contradicts` stays `contradicts`.
- A wikilink inside a fenced or inline code span does not create an edge, even when a note with that title exists.
- Full-text search (Tantivy) and graph-aware recall see a note after it is saved, and stop returning it after it is deleted. The markdown file is gone too.
- The desktop app holds the search writer while it runs. `grafyn-mcp` searches read-only and takes the writer only for the length of a save, so an open `grafyn-mcp` never blocks the app or another `grafyn-mcp`.

## Import (`/import`)

Settings → **Import Content**. The same file types exist as the MCP tool `import_conversation`.

- ChatGPT, Claude, Grok, and Gemini exports are detected from their JSON shape. A labeled transcript (`Interviewer:` / `Participant:`, and the same family of speaker labels) is detected from those labels. DOCX and PDF are split into section notes.
- Imported notes are status `evidence`. Provenance is `source`, `source_id`, `created_via`, and `migration_source`. `created_via` and `migration_source` depend on the path:
  - Desktop chat export (ChatGPT, Claude, Grok, Gemini): `migration_source: import`, `created_via: import`. `source` is the platform name. (`commands/import.rs`, `apply_conversation_import`)
  - Desktop labeled transcript: `migration_source: import`, `created_via: interview_import`. `source` is `interview`. (`commands/import.rs`, when `platform == "interview"`)
  - Desktop DOCX/PDF: `migration_source: content_import` and `created_via: content_import`. `source` is `document`. (`commands/import.rs` `apply_document_import`; `created_via` comes from `services/import/document.rs` `base_metadata`)
  - MCP conversation JSON, including a labeled transcript (`detect_platform` returns `interview`, so this is the conversation branch): `migration_source: mcp-import` and `created_via: mcp-import`. (`headless.rs` `chat_drafts` and `write_imported_notes`; `mcp_tools.rs` `import_conversation` delegates to `GrafynCore::import_conversation`)
  - MCP DOCX/PDF: `migration_source: mcp-import`, and `created_via` stays `content_import` from `base_metadata`. (`headless.rs` `document_drafts` copies document metadata; `write_imported_notes` sets only `migration_source`)

The live check uses a tiny ChatGPT `conversations.json`. It does not need a network call.

## Canvas (`/canvas`, `/canvas/:id`)

- Empty state: **Create your first canvas**. A session has a title, a prompt tile, and one response node per model.
- The user can branch, add models, regenerate, and pin notes. The prompt dialog starts on context mode **None**. **Vault Notes** retrieves notes (keyword search boosted by the link graph) and keeps pinned notes in the prompt. **Twin** adds reviewed records and relevant candidate records, disclosed as tentative. `context_mode=none` sends the prompt with no vault retrieval.
- A debate starts from two or more selected responses. The chair is the configured model (`llm_model`, or `ollama_model` on the Ollama route) and is not a participant. If that string is empty, the chair is the first participant (`resolve_chair_model`). Speakers go one at a time: each turn names an opponent, quotes one claim, and attacks or concedes it, ending with a `POSITION: held|moved|conceded` line. It stops when one side is left, when nobody moved for a full round (from round 2), or at the round cap (default 4, max 6). The chair writes a recap and does not pick a winner. The user records which side convinced them. A follow-up from that node parents on the debate and injects the recap.
- Sessions are stored under the data directory. **Save as Note** writes the canvas to one note in the vault, with the date of each prompt, answer and debate. Saving again updates the canvas part of that note and keeps the user's title, status, tags and own text.
- Web search is not a manual checkbox. When smart web search is on, a hint in the prompt dialog says whether this prompt will search. The choice is stored on the prompt and replayed on regenerate.

Live model calls spend an OpenRouter or Ollama account. The verification run does not send one. Canvas behavior is covered by frontend unit tests and, on a machine that can compile Tauri, `cargo test`. Debate parsing and the stopping rule are pure functions in `services/debate.rs` (`cargo test services::debate::tests`).

## Twin (`/twin`)

The workspace title is **Twin Workspace**. Tabs:

| Group | Tabs |
| --- | --- |
| (no heading) | Overview |
| Work | Decisions |
| Review | Memory Review, Constitution, Action Gaps |
| Configure | Setup |
| Help | Guide |

Header action: **Run Constitution**. **Export Benchmark** is on the Overview tab. Notes and Canvas link back to the other surfaces. This Guide tab is the twin walkthrough. Home has no guide.

Invariants (enforced in the Rust twin store, not by the MCP note tools):

- Records marked `rejected`, `private`, or `no_train` stay out of live answers. Rejected records remain exportable negative evidence.
- Candidate records may be used only when they are relevant, and the prompt discloses them as tentative.
- The canvas prompt defaults to Simulation. Simulation requires a Twin Identity (name and role) before it can run. Advisor is the decision-support mode and does not speak as the twin.
- The app records and exports twin evidence. A decision row shows whether that episode's sealed prediction matched the recorded choice ("Matched my choice" or "Missed"). The app does not score a set of episodes or show an eval dashboard.
- An export bundle is JSONL the user trains on elsewhere.

A change to those rules needs the Rust tests. The MCP live check does not open `/twin`.

## Feedback

Settings → **Send Feedback**. The dialog takes a bug, a feature request, or a general note, then shows the exact GitHub issue body before it is posted. App version, OS, and redacted recent logs are attached by default and can be turned off. Reports that cannot reach GitHub wait in an offline queue and retry. The worker caps submissions at 5 per install per day and 20 per IP per day. A triage workflow can open draft pull requests from those issues; it has no schedule, and a manual run defaults to a dry run.

The MCP live check does not send feedback. Posting spends a GitHub token.

## MCP (`grafyn-mcp`)

Claude Desktop launches this binary over stdio. Settings generates the snippet: `grafyn-mcp --vault <path> --data <path>`.

Tools the server advertises:

`list_notes`, `get_note`, `create_note`, `update_note`, `delete_note`, `search_notes`, `get_backlinks`, `get_outgoing`, `recall_relevant`, `search_chunks`, `import_conversation`.

`search_chunks` and chunk-level `recall_relevant` need the chunk index the desktop app builds. A vault that has only been touched by `grafyn-mcp` answers `search_chunks` with an error that the chunk index is not available. Note-level search, recall, and the link graph still work.

The protocol is newline-delimited JSON-RPC. The server's current protocol version is `2025-03-26`. Logs go to stderr. Stdout is the protocol. `serverInfo` names `grafyn` and the package version.

## What the live check covers

The script in this skill drives a real `grafyn-mcp` process through the note, search, graph, import, status, delete, and read-only-index flows above. The graph layout, the editor, Canvas streaming, debate model calls, the Twin Workspace, and feedback need the extra suites named in `SKILL.md`.
