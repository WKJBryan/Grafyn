# Integrated Canvas Usability Implementation Plan

User-approved implementation, 2026-09-13. Goal: capture → compare → branch → inspect evidence → synthesize → save → resume. Bryan is primary acceptance. Baseline: fb1cee8 / installed 0.4.1, preserved unchanged.

## Contracts

- One reading workspace with resizable dock and expanded overlay; manual synthesis plus explicit optional AI draft.
- One working note per session per vault, user-authored region preserved on transcript refresh; explicit Save a copy.
- Provider independent of context. Only installed Ollama models selectable. Poll every 3 seconds while open/visible, refresh on focus, no overlapping requests, discard obsolete endpoint/request results; preserve valid selection/search/scroll, distinguish disconnection from empty list. No silent replacement of removed selected model.
- Persist explicit runtime; branches/regeneration inherit it, with deliberate override. Local does not require API key, web search, or cloud auxiliary requests. Remember last explicit provider/models; first use prefers configured Ollama, else available configured API model. Never silent cloud fallback.
- Review context shows exact included material/destination; prepared snapshot consumed on send. Edits/vault changes invalidate snapshot. Persist receipt; old sessions say Not recorded. Distinguish no match, filtered, error, not requested. Pinned search must suppress stale results.
- Reader defaults dock for Read, expanded for two-response Compare. Dock starts440px, clamps to available space, expands when too small. Shared scroll/composer state, existing sanitized Markdown. Branch composer in workspace. Correct card bounds/placement/Arrange; do not globally move user-positioned cards. Explicit Fit all/Actual size/Focus selected.
- Working note uses managed transcript markers and authored content, persistent vault-scoped link, revision conflict checks, retry recovery, atomic/indexed writes. Legacy exports untouched, no title-based linking. Reuse NoteEditor in workspace; Notes editor also resizable/expandable.
- Draft synthesis uses selected completed responses/questions/recorded sources, one explicit generation, stable source references, ordinary Canvas artifact; no personal decision records. Structured evidence/disagreement/assumptions/conclusion/questions/actions; reference validity is not truth verification. Explicit insertion preserves authored text.
- Persist viewport/active response/reader mode/width/scroll, session-keyed pending saves and flush before switch, clamp restore, ignore deleted/stale references. Preserve dirty drafts across presentation changes; leaving offers save/discard/stay. Prefill first empty prompt from description, never auto-send/overwrite. Resume entry indicates active branch.
- Additive serde-defaulted runtime/receipts/source refs/reader state/note links, no bulk migration. Focused modules, no unrelated refactors. All writes use existing atomic and commit_note_write paths. Update CLAUDE.md.

## Stages and verification

1. Runtime/picker: test async changes, errors, focus/staleness, local routing and auxiliary privacy.
2. Context: test exact/unique retrieval, errors/zero/filtered, exact prepared snapshots, stale/vault changes, pinned search.
3. Reader/layout: test long text/tables, resize, dock/expand/focus/branch, non-overlap and preserved unrelated positions.
4. Working notes: test repeats, authored/managed changes, missing note, concurrent changes, vault isolation and partial-failure retries.
5. Synthesis: test explicit one-model generation, source scope/references, draft insertion and no personal record writes.
6. Resume/onboarding: test rapid switching/deletion/pending saves/dirty drafts/first prompt/model choice.

Each stage has focused tests and reviewable commits. Final Vitest/Rust suites, build, non-fixing lint, file-size checks and release verify. Native gate in parent/fresh agent, operator local generation/branch/save/reopen, Bryan first then frozen panel serially, separate200-node fixture plus original16-node continuity comparison. Synthetic isolated app data only. Preserve installed binary/real vault/baseline/unrelated untracked files. Any paid requests bounded within remaining authorized allowance. Candidate/report delivered without updating installed release.
