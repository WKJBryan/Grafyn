# Three-tree port Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan phase-by-phase. Steps use checkbox (`- [ ]`) syntax for tracking. Write a bite-sized TDD task list for the phase you are about to execute; do not implement Phase 2 while Phase 1 is red.

**Goal:** Put `v0.4.0` canvas working memory and the twin-evidence workspace onto the companion-first Tauri 2 trunk, then land that on `main` without git-merging the three histories.

**Architecture:** Companion-first is the trunk. Snapshot the dirty evidence tree, create `.worktrees/integrate-companion` from `codex/companion-first`, surgically replay canvas memory onto companion canvas modules, then port evidence as desktop-only modules through the mutation coordinator. Two PRs to `main`.

**Tech Stack:** Rust 2021, Tauri 2.11, Vue 3, Pinia, Vitest, Tantivy, petgraph, local Ollama embeddings (`embeddinggemma`), existing OpenRouter canvas streaming.

**Spec:** `docs/superpowers/specs/2026-09-11-three-tree-port-design.md`

## Global Constraints

- Trunk is `codex/companion-first` at `98768ea`. Do not `git merge` `origin/main` or `codex/twin-evidence`.
- Never merge companion-first to `main` until Phase 1 canvas memory is green on that trunk.
- Donor for canvas memory is `origin/main` / tag `v0.4.0` (`6ef0787`).
- Donor for evidence is a committed snapshot of `.worktrees/twin-evidence`, not the dirty worktree.
- Default Cargo features must not include `twin-eval-lab`. Lab stays `npm run tauri:lab`.
- Debate commands stay `#[cfg(desktop)]`. Evidence/import/maintenance stay off the Android invoke handler.
- Playtested debate protocol: branch-keyed memory, loose-talk rounds, chair recap as non-participant, Reply uses recap, default `max_rounds` 2, Twin review-gated.
- Note writes go through companion-first `commit_note_write` / mutation coordinator / `write_atomic`.
- Lock order: `knowledge_store` before `vault_optimizer`.
- CI file-size tripwire 2,500 lines. No in-app accuracy dashboard. No hosted relay.

**Worktree:** `.worktrees/integrate-companion` on `feat/integrate-companion`.

**Do not use:** local `main` (still twin-eval), `.worktrees/release-v0.4.0` (docs/tag only), or `.worktrees/companion-first` as the edit target (keep that worktree as the clean trunk snapshot).

---

### Task 0: Freeze the evidence donor

**Files:**
- Commit in `.worktrees/twin-evidence` on `codex/twin-evidence` or `snapshot/twin-evidence-2026-09-11`
- Include: `frontend/src-tauri/src/services/evidence/**`, `evidence_bridge.rs`, `evidence_prediction/**`, `evidence_repair.rs`, `commands/evidence.rs`, `evidence_maintenance.rs`, import `decision_table.rs` / `file.rs` / `source_content.rs`, frontend Evidence* Vue/store/api/tests, docs `evidence-maintenance.md` and `local-embedding-runtime.md`
- Exclude: `.grafyn-private/`, `twin-eval-models/`, repair manifests, `node_modules`, `target/`

**Interfaces:**
- Consumes: current dirty worktree
- Produces: a single git commit SHA the later evidence port can `git show` from

- [ ] **Step 1: Inventory the dirty tree**

Run from repo root:

```powershell
git -C .worktrees/twin-evidence status --porcelain
```

Expected: the modified import/twin/canvas/ollama files plus untracked `services/evidence/**` and `components/twin/Evidence*.vue` listed in the spec. No `origin/main` canvas `working_memory.rs`.

- [ ] **Step 2: Commit the snapshot**

```powershell
git -C .worktrees/twin-evidence checkout -B snapshot/twin-evidence-2026-09-11
git -C .worktrees/twin-evidence add -A
git -C .worktrees/twin-evidence reset HEAD -- .grafyn-private twin-eval-models
git -C .worktrees/twin-evidence commit -m "snapshot: twin-evidence workspace, import, embeddings, and repair tool"
```

Do not push this branch.

- [ ] **Step 3: Record the SHA in the integration notes**

```powershell
git -C .worktrees/twin-evidence rev-parse HEAD
```

Paste the SHA into the Phase 2 kickoff. Stop if the commit includes vault data or model weights.

---

### Task 1: Create the integration worktree

**Files:**
- Create worktree: `.worktrees/integrate-companion`
- Branch: `feat/integrate-companion` from `codex/companion-first` (`98768ea`)

**Interfaces:**
- Consumes: `codex/companion-first`
- Produces: a clean Tauri 2 tree to port into

- [ ] **Step 1: Add the worktree**

```powershell
git fetch origin
git worktree add .worktrees/integrate-companion -b feat/integrate-companion 98768ea
```

- [ ] **Step 2: Confirm the trunk is companion-first, not v0.4.0**

```powershell
git -C .worktrees/integrate-companion log -1 --oneline
git -C .worktrees/integrate-companion ls-files frontend/src-tauri/src/commands/canvas/working_memory.rs
git -C .worktrees/integrate-companion grep -n "version = \"=2.11.5\"" frontend/src-tauri/Cargo.toml
```

Expected: tip `98768ea`; `working_memory.rs` **absent**; Tauri `=2.11.5`.

- [ ] **Step 3: Baseline tests on the trunk**

From `.worktrees/integrate-companion/frontend`:

```powershell
npm ci
npm run test:run
cd src-tauri
# sidecar + dist stubs per companion-first HOW_TO_RUN.md
cargo test -- --test-threads=4
```

Record failures. Do not “fix” companion-first baselines by deleting tests. Phase 1 must keep this suite green plus add canvas-memory tests.

---

### Task 2: Port canvas working memory onto companion-first

**Files:**
- Create: `frontend/src-tauri/src/commands/canvas/working_memory.rs` (copy from `v0.4.0`, then fix imports for companion-first `AppState` / authority tickets)
- Modify: `frontend/src-tauri/src/commands/canvas/mod.rs` — add `mod working_memory;` keep `prediction_terminality` and `#[cfg(desktop)]` debate
- Modify: `frontend/src-tauri/src/models/canvas.rs` — add `working_memory`, `branch_memories`, `parent_debate_id`, recap fields using the `v0.4.0` serde defaults
- Modify: `frontend/src-tauri/src/services/canvas_store.rs` — persist helpers from `v0.4.0`
- Modify: `frontend/src-tauri/src/commands/canvas/context.rs` — call `build_canvas_messages` / `compose_system_prompt` / branch-key lookup; do not delete `context/twin_history.rs`
- Modify: `frontend/src-tauri/src/commands/canvas/streaming.rs` — parent-model branch memory on follow-up; no session-wide prefix when `parent_model_id` is set
- Modify: `frontend/src-tauri/src/commands/canvas/debate.rs` — loose-talk builders, chair synthesis after last persist, `DebateRecapUpdated`; keep desktop cfg
- Modify: frontend `CanvasContainer.vue`, `DebateNode.vue`, `stores/canvas.js` as in `v0.4.0`
- Test: copy `v0.4.0` canvas working-memory / debate tests; keep companion-first `context_prediction_tests.rs` and `twin_history` tests

**Interfaces:**
- Consumes: `v0.4.0` `working_memory.rs` public functions `build_canvas_messages`, `compose_system_prompt`, `format_working_memory_for_prompt`, branch key `{tile_id}::{model_id}`
- Produces: desktop follow-ups that prefix only the parent branch recap; debate chair recap on `Debate.recap`; `PromptRequest.parent_debate_id`

- [ ] **Step 1: Add `working_memory.rs` without replacing companion canvas**

Copy the file from tag `v0.4.0`. Register it in `mod.rs` **in addition to** `prediction_terminality`. Compile.

```powershell
git -C .worktrees/integrate-companion show v0.4.0:frontend/src-tauri/src/commands/canvas/working_memory.rs > .worktrees/integrate-companion/frontend/src-tauri/src/commands/canvas/working_memory.rs
```

If `v0.4.0` is not fetched: `git fetch origin tag v0.4.0`.

- [ ] **Step 2: Replay model fields**

Port the `CanvasSession` / `PromptTile` / `PromptRequest` / `Debate` fields from `v0.4.0` `models/canvas.rs` with the same `#[serde(default)]` so old companion sessions still load.

- [ ] **Step 3: Replay call sites by behavior, not by file copy**

For each of `context.rs`, `streaming.rs`, `debate.rs` on companion-first, apply the `v0.4.0` working-memory/debate-recap hunks. Reject any hunk that removes `twin_history`, prediction terminality, image generation, or authority tickets.

- [ ] **Step 4: Frontend recap + Reply**

Port DebateNode recap preview, `handleDebateReply`, `parentDebateId`, `DebateRecapUpdated`, default `maxRounds` 2. Linear companion canvas must still compile; it may ignore debate Reply.

- [ ] **Step 5: Verify**

```powershell
cd .worktrees/integrate-companion/frontend
npm run test:run -- src/__tests__/unit/components/DebateNode.spec.js src/__tests__/unit/stores/canvas.spec.js
cd src-tauri
cargo test canvas:: -- --test-threads=4
```

Expected: `v0.4.0` branch-memory and recap tests pass; companion-first canvas prediction tests still pass; Android debate module still cfg-gated.

- [ ] **Step 6: Commit on `feat/integrate-companion`**

```powershell
git -C .worktrees/integrate-companion commit -m "feat: port v0.4.0 branch memory and chair recap onto companion canvas"
```

---

### Task 3: Port evidence onto the integration trunk

**Files:**
- Create from snapshot SHA (Task 0): evidence services, commands, maintenance bin, decision-table import, Evidence* frontend
- Modify: companion-first `lib.rs` **desktop** command list only; `commands/mod.rs`; `services/mod.rs`; TwinReviewView to mount EvidenceWorkspace; import command/MCP; graph components if the snapshot’s relationship overlay is required
- Do not copy snapshot `twin_eval.rs` / `lab.html` over companion-first’s feature-gated lab
- Do not register evidence commands in the Android handler

**Interfaces:**
- Consumes: snapshot SHA; companion-first `commit_note_write`, mutation coordinator, `TwinStore`
- Produces: desktop Evidence Workspace + `grafyn-evidence-maintenance`; Android unchanged

- [ ] **Step 1: Start a child branch**

```powershell
git -C .worktrees/integrate-companion checkout -b feat/evidence-workspace
```

Keep `feat/integrate-companion` as the canvas-memory PR branch.

- [ ] **Step 2: Checkout evidence modules from the snapshot**

Use `git checkout <snapshot-sha> -- <paths>` for the create-list in the spec. Then fix compile errors against Tauri 2 (`tauri::Emitter`, `State`, desktop cfg) instead of copying `main.rs` from the snapshot.

- [ ] **Step 3: Wire writes through governed note chokepoints**

Every evidence-derived note create/update/delete must call companion-first `commit_note_write` / `commit_note_delete`. Grep the ported evidence/import code for raw `write_atomic` or `fs::write` on vault notes and reroute.

- [ ] **Step 4: Verify desktop vs Android**

```powershell
cd .worktrees/integrate-companion/frontend
npm run test:run -- src/__tests__/unit/components/EvidenceWorkspace.spec.js src/__tests__/unit/evidenceGraph.spec.js src/__tests__/unit/evidencePredictions.spec.js
cd src-tauri
cargo test evidence -- --test-threads=4
cargo test --no-default-features --features mcp --bin grafyn-evidence-maintenance
```

Also grep the Android invoke list in `lib.rs` and fail the task if `evidence`, `import`, or `twin_eval` commands appear there.

- [ ] **Step 5: Commit**

```powershell
git -C .worktrees/integrate-companion commit -m "feat: port evidence workspace onto companion-first desktop"
```

---

### Task 4: Open stacked PRs onto `main`

**Files:** none locally except PR bodies

- [ ] **Step 1: PR A — companion + canvas memory**

Push `feat/integrate-companion` (include Task 1 baseline + Task 2). Base: `main`. Title: `feat: Tauri 2 companion trunk with v0.4.0 canvas memory`.

CI: companion-first Tauri 2 workflow, not Ubuntu-22.04-only Tauri 1 jobs, unless the workflow file is part of this PR.

- [ ] **Step 2: PR B — evidence**

Push `feat/evidence-workspace` after PR A is merged (or stacked onto A). Title: `feat: evidence workspace on companion desktop`.

- [ ] **Step 3: Release**

After PR A: `npm run release:prepare -- 0.5.0` on a release branch from the new `main`. After PR B: `0.6.0` unless the owner wants one combined cut. Never tag before the version-bump PR is merged.

---

## Self-review

- Spec coverage: freeze, worktree, canvas port, evidence port, stacked PRs, twin-eval gate, Android allowlist, debate protocol, no git-merge — each has a task.
- No wholesale file copies of `debate.rs` / `streaming.rs` / `main.rs`.
- Types: branch key `{tile_id}::{model_id}`, `parent_debate_id`, `Debate.recap`, `twin-eval-lab` feature name match companion-first `Cargo.toml`.
