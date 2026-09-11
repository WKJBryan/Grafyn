# Three-tree port onto companion-first

**Date:** 2026-09-11
**Status:** proposed; waiting on owner review before implementation
**Decision owner:** Bryan
**Shipped baseline:** Grafyn `v0.4.0` on `origin/main` (`6ef0787`)

## Outcome

Land one future Grafyn that has all three local lines of work, without a git merge of the three histories:

1. **Public `v0.4.0` canvas** — branch-keyed working memory, loose-talk debate, chair recap, reply-from-debate-node.
2. **`codex/companion-first`** — Tauri 2 desktop + Android companion, governed Twin event spine, local E2EE sync foundation.
3. **`codex/twin-evidence` uncommitted stack** — evidence workspace, source-attributed import, local embeddings, goals, sealed prediction ledger, repair tool.

The public product stays a local-first desktop (and Android companion). Twin accuracy dashboards stay out of the normal app. The Twin Eval Lab remains an optional sidecar behind the existing `twin-eval-lab` Cargo feature.

## Why not merge the branches

| Tree | Tip | Runtime | Canvas memory | Evidence workspace | Companion / Android |
|---|---|---|---|---|---|
| `origin/main` (`v0.4.0`) | `6ef0787` | Tauri 1.8 | yes (`working_memory.rs`) | no | no |
| `codex/companion-first` | `98768ea` | Tauri 2.11 | no | no (only `EvidenceDrawer.vue`) | yes |
| `codex/twin-evidence` | `a3c9243` + dirty tree | Tauri 1.8 | no | yes, uncommitted | no |

Companion-first already rewrote canvas (`context/twin_history.rs`, `prediction_terminality.rs`, linear companion canvas, debate behind `#[cfg(desktop)]`) **without** branch memory. Evidence rewrote import, Twin Workspace, graph, and Ollama **without** that canvas work. Git would collide Tauri 1 vs 2, two canvas designs, and two Twin UIs.

Companion-first is **~40 commits / 349 files / +143k lines** on top of the old twin-eval merge. Evidence is **uncommitted**. Neither contains `v0.4.0` working memory.

## Locked decisions

1. **Trunk is `codex/companion-first`.** Port other work onto it. Do not `git merge` `origin/main` or `codex/twin-evidence` into it.
2. **Never merge companion-first to `main` until canvas memory is ported.** Merging it first would delete `working_memory.rs` and regress `v0.4.0`.
3. **Order:** snapshot evidence → integration worktree from companion-first → port canvas memory → port evidence → PR to `main`.
4. **Twin Eval Lab stays feature-gated.** Companion-first already uses `#[cfg(feature = "twin-eval-lab")]` and `npm run tauri:lab --features twin-eval-lab`. Default desktop/Android builds do not enable it. Do not port extra lab UI from the evidence tree unless a later task needs it.
5. **Evidence and import stay desktop-only.** Follow companion-first: `import` is `#[cfg(not(any(target_os = "android", target_os = "ios")))]`; Android command registration stays the compact Capture / Recall / Twin / linear Canvas set.
6. **Playtested canvas protocol is source of truth for the port,** not companion-first's older debate.rs:
   - Follow-up memory comes only from the response branch being replied to.
   - Debate is the mixing exception: round 1 parallel on the original snapshot; later rounds hear prior speeches.
   - Loose-talk rounds (no UNDERSTAND/THINK/POSITION skeleton).
   - Chair recap is a separate cheap non-participant speech; Reply from the debate node uses that recap.
   - Default `max_rounds` is 2.
   - Twin records / Constitution stay review-gated.
7. **Evidence binding decisions stay as in the evidence progress log:** explicit target mapping; tentative interpretations are not endorsements; `embeddinggemma` requires an explicit setup action; prediction comparisons freeze model identity; no in-app accuracy dashboard.

## Approaches considered

| Approach | Benefit | Cost |
|---|---|---|
| Git-merge all three onto `main` | Fast to type | Unmergeable Tauri/canvas/Twin collisions; high chance of silent canvas regression |
| Port companion + evidence onto Tauri 1 `main` | Keeps `v0.4.0` canvas files | Throws away the Tauri 2 / Android / event-spine work; would have to redo it |
| **Recommended: companion-first trunk, surgical ports** | Destination architecture kept; `v0.4.0` behavior replayed onto its canvas split; evidence lands on Tauri 2 allowlists | Manual ports; two stacked PRs |

## Integration worktree

Create `.worktrees/integrate-companion` on branch `feat/integrate-companion` from `codex/companion-first` (`98768ea`). All ports happen there. Do not implement on local `main` (it still points at twin-eval) or on `origin/main` (Tauri 1).

Before any port, **commit the twin-evidence dirty tree** onto `codex/twin-evidence` (or a snapshot branch `snapshot/twin-evidence-2026-09-11`) so the source of the evidence port is immutable. That commit is local until evidence is ported; it is not a PR onto `main`.

## Phase map

### Phase 0 — Freeze sources

- Tag/note `origin/main` = `v0.4.0` (`6ef0787`) as the canvas-memory donor.
- Commit twin-evidence uncommitted files. Do not include `.grafyn-private/`, model binaries, or repair manifests.
- Leave `codex/companion-first` as the trunk tip.

### Phase 1 — Canvas memory onto companion-first

Donor: `origin/main` files, replayed onto companion-first paths.

**Must port (behavior):**

- `frontend/src-tauri/src/commands/canvas/working_memory.rs` (does not exist on companion-first; add the module next to existing `prediction_terminality.rs`)
- `frontend/src-tauri/src/models/canvas.rs` fields: `CanvasSession.working_memory`, `branch_memories`, `PromptTile.parent_debate_id`, `PromptRequest.parent_debate_id`, `Debate.recap` / `recap_updated_at`
- `frontend/src-tauri/src/services/canvas_store.rs` persist/update helpers
- `frontend/src-tauri/src/commands/canvas/{context,streaming,debate,session,mod}.rs` call sites
- Frontend: `CanvasContainer.vue` (`handleDebateReply` / `parentDebateId`), `DebateNode.vue` recap preview + Reply, `stores/canvas.js` (`startDebate` default `maxRounds` 2, `DebateRecapUpdated`)
- Tests from `v0.4.0`: canvas Rust tests + DebateNode / canvas store / CanvasContainer specs

**Must not clobber (companion-first already owns):**

- `commands/canvas/context/twin_history.rs`
- `prediction_terminality.rs`
- `#[cfg(desktop)]` on debate
- linear companion canvas views (`CanvasCompanionView.vue`, `ResponsiveCanvasView.vue`)
- image generation dialog
- governed mutation / authority tickets used by canvas commands

Port method: copy `working_memory.rs`, then replay each donor hunk onto companion-first files by behavior (branch key `{tile_id}::{model_id}`, compact = recap + last two parent turns, pins always included, query rewrite from branch terms). Do not copy `v0.4.0` `debate.rs` or `streaming.rs` wholesale over companion-first.

Android linear canvas does not get multi-model debate. Branch memory applies to desktop spatial canvas and to any companion follow-up that already has `parent_tile_id` / `parent_model_id`.

### Phase 2 — Evidence onto companion-first (after Phase 1 is green)

Donor: committed `codex/twin-evidence` snapshot.

**Port as new modules (do not smash existing twin/import):**

- `frontend/src-tauri/src/services/evidence/` (storage, jobs, embeddings, discovery, assessment, context, paths, models)
- `frontend/src-tauri/src/services/evidence_bridge.rs`, `evidence_prediction.rs`, `evidence_repair.rs`
- `frontend/src-tauri/src/commands/evidence.rs`
- `frontend/src-tauri/src/evidence_maintenance.rs` + `grafyn-evidence-maintenance` bin (desktop/MCP feature set only)
- Import: `services/import/decision_table.rs`, `file.rs`, source-content helper; desktop + MCP import paths
- Frontend: `components/twin/Evidence*.vue`, `stores/evidence.js`, `api/evidence.js`, graph helpers, TwinReviewView wiring
- Tests listed in the evidence progress log (workspace, graph, predictions, scope, import)

**Companion-first adaptation required:**

- Register evidence commands only on the **desktop** invoke handler in `lib.rs`, never on the Android compact handler.
- Route note writes through companion-first `commit_note_write` / mutation coordinator / vault authority tickets. Evidence must not bypass governed events.
- Keep `embedding.rs` loopback-only Ollama contract (`embeddinggemma:latest`, 768 dims, explicit setup).
- Do not enable `twin-eval-lab` to make evidence tests pass.

### Phase 3 — Land on `main`

Two PRs, not one:

1. **`feat/integrate-companion`** — companion-first + ported canvas memory. This is the Tauri 2 cut. CI must include existing companion-first tests plus `v0.4.0` canvas memory/debate tests.
2. **`feat/evidence-workspace`** — evidence port, based on PR 1. Desktop-only commands, MCP import, maintenance binary.

Do not squash the companion-first history into the canvas-memory port in a way that hides the Tauri 2 migration. The canvas-memory port may be one commit on top of companion-first; evidence is a second PR.

Version: this is **not** a `0.4.x` patch. Cut **`0.5.0`** after PR 1 if Android/Tauri 2 ships without evidence, or **`0.5.0` then `0.6.0`** if evidence follows. Do not jump to `1.0` unless the owner asks.

## Hard constraints (copied into the plan)

- Tauri v1 Ubuntu 22.04 rules do **not** apply to companion-first. Follow companion-first's Tauri 2 CI.
- Source files stay under the 2,500-line CI tripwire; prefer companion-first's split-module pattern.
- New note writes go through `commit_note_write` / `commit_note_delete` and `write_atomic`.
- Lock order: `knowledge_store` before `vault_optimizer`.
- No hosted relay, billing, pairing, or recovery service.
- No in-app Twin accuracy dashboard.
- Secrets never in settings, events, exports, logs, or relay payloads.
- File-size and capability allowlists are review blockers.

## Success criteria

Phase 1 is done when, on the integration worktree:

- `cargo test` covering `canvas::` includes branch-memory and debate-recap tests from `v0.4.0`, plus companion-first prediction/twin-history tests.
- Frontend DebateNode / canvas store tests from `v0.4.0` pass.
- Desktop debate still exists; Android still has no debate commands.
- Default build does not enable `twin-eval-lab`.

Phase 2 is done when:

- Evidence frontend tests and Rust evidence/import tests from the snapshot pass on Tauri 2.
- Android invoke list still has no evidence/import/maintenance commands.
- Repair tool builds with `--no-default-features --features mcp --bin grafyn-evidence-maintenance`.

Phase 3 is done when both PRs are on `main` and a release script cut follows the existing prepare → merge → tag flow.

## Explicit non-goals

- Git-merging the three branches.
- Re-doing companion-first on Tauri 1.
- Shipping twin-eval as a product tab.
- NPU/Windows ML embeddings.
- Production sync relay.
- Mixing evidence predictions into canvas chair recap.
- Resetting local `main` / deleting `codex/companion-first` or `codex/twin-evidence` until the owner asks.
