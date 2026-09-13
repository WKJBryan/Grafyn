# Canvas backend verification ledger

## Retrieval failure reproduced before the fix

The real Tantivy index, priority scorer, graph index and retrieval service were exercised against an isolated one-note vault. The note title was `Kestrel Budget`; its body was `The opal staircase constraint limits the design to twelve modules.`

| Query | Actual score | Pre-fix Canvas decision |
| --- | ---: | --- |
| `Kestrel Budget` | 0.63290066 | WeakTopScore |
| `opal staircase constraint` | 0.949351 | WeakTopScore |

Both search results had the `keyword match` reason and the correct target note, but the fixed Canvas gate rejected them below 5.0. The regression tests first failed with those results. The general threshold remains 5.0. A narrow exception admits a matching title or a contiguous complete query phrase with at least two meaningful tokens and twelve token characters, still requiring a real keyword match. Low-score loose overlap, a short common phrase, and graph-only results remain rejected in tests.

Tests: `commands::canvas::context::context_regression_tests` in `frontend/src-tauri/src/commands/canvas/context_regression_tests.rs`.

## Context and working-note checks

- Prepared requests inherit the parent runtime before routing, capture exact messages/system prompt, and consume the snapshot once. Changed prompt, model, parent, synthesis sources, session memory, vault, endpoint, and expiry reject consumption.
- Receipts record the actual compiled memory, selected note text, excerpt/truncation information, and runtime destination. Twin evidence receipts are derived after the evidence budget selection. Response receipts are optional for legacy data and attached independently to newly generated responses.
- Synthesis includes selected completed responses and their own full recorded context: source notes, compiled memory, system prompt and conversation messages. It rejects stale response IDs, multiple models, and personal decision-record prompts.
- Working notes use one vault-scoped session link, protected transcript markers, revision-checked authored saves, provenance-based recovery after partial persistence, and idempotent copy requests. Writes use KnowledgeStore atomic persistence and the existing note-indexing chokepoint.
- Desktop testing exposed a serialization feature difference: Tauri enables `serde_json/preserve_order`, making unsorted HashMap-derived revision tokens unstable after disk reads. Canonical recursive object-key sorting fixed three false revision conflicts. The regression includes repeated fresh reads and nested frontmatter key ordering.

Final desktop verification: `cargo test --bin grafyn --color never` passed **344 tests**, with zero failures or ignored tests. The full log is `frontend/src-tauri/target/canvas-backend-rust-tests.log` (local build artifact). The final set includes immutable Ollama endpoint snapshots, direct-send vault/destination checks, and queued auxiliary writes that cannot reach a replacement Twin vault. Focused prior results were Canvas command tests 70 passed, isolated app path tests 3 passed, and desktop working-note tests 17 passed. The desktop candidate build also passed, with four existing dead-code warnings. These checks do not substitute for native user-interface acceptance or concurrent external-process filesystem locking.
