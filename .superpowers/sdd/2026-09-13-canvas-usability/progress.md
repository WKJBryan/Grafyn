# Canvas usability implementation ledger

Plan: docs/superpowers/plans/2026-09-13-canvas-usability.md
Base: fb1cee8. Isolated branch: codex/canvas-usability.

- Setup complete. Shared dependencies/cached compiler output only; installed binary and real vault untouched.
- Baseline focused frontend check: 124 tests passed before changes.
- Stages 1–6 are integrated: runtime picker/routing, prepared context, reader/geometry, durable working notes, explicit synthesis, and session-scoped resume/dirty guards.
- Real isolated retrieval fixtures reproduced exact-title/unique-phrase filtering; a narrow keyword exception now passes regression coverage.
- Full frontend suite: 473 tests / 38 files passed. Frontend build passed. Non-fixing lint: zero errors, 93 warnings. File-size and whitespace checks passed.
- Final full Rust suite: 344 passed, including direct-send vault checks, immutable Ollama destinations, and in-flight auxiliary Twin-write vault guards. Desktop candidate build passed.
- Debug-only GRAFYN_TEST_ROOT isolates config/data/vault/WebView and credentials. Native capture/physical-right primary navigation passed in root and a fresh agent.
- Operator smoke passed: two local qwen3.5:9b generations, Read, branch, Compare, edited insertion, working-note save, manual writing preserved on transcript update, and leave/reopen. Evidence: e2e/test-results/canvas-usability-2026-09-13/operator/operator-smoke-agent/result.json.
- Native observations led to toolbar wrapping, selected-model visibility, checkbox sizing, and button styling fixes before the persona panel. Rebuilt candidate SHA256: 9409C30C69F76CB994498D58EA2387CEC86E841DC15472E914984070682EBB7F. Native restart restored the linked authored note, reader and 68% viewport. A temporary Ollama alias appeared and became selectable without reopening; removal marked it unavailable with search retained. Alias was removed and original model inventory verified.
- Theo fixtures ready: byte-identical original 16-node copy and a separate deterministic 200-node fixture, zero geometry overlaps/invalid links. Fixture responses are labelled as synthetic setup, not generated evidence.
- Six reviewable implementation commits recorded through 6943521. Shared backend contracts are grouped first; frontend controls, reader, notes, synthesis review and session integration follow. The automated suites validate the integrated candidate.
- Clean release verification passed eight Cargo graphs across four target manifests; MCP feature check passed. Product source remained frozen at 1ffe7ec throughout the panel.
- Eleven original persona missions were attempted: Bryan/Mira/Elena core and targeted completed (six); Arun core/targeted and Theo targeted/200 stopped at native-tool boundaries; Theo core was corrected to an evaluator error after image/hash audit disproved its capture-mismatch claim. Four prepared supplemental retries were not run after the persistent Theo200 capture obstruction closed native testing. Full native acceptance remains incomplete.
- Final evidence: e2e/test-results/canvas-usability-2026-09-13/native-comparison-report.md, individual reports, 224 state-specific coordinate click maps and 538 native image files. Operator audit retains two early receipt issues; Mira core retains disclosed overwritten settling samples. Interpretation accuracy is audited separately from file existence.
- Fourteen visible local responses completed, all with context receipts; candidate app paid spending was zero. Original 31 Ollama model names/digests, installed executable/settings and all 215 frozen product source files match preservation receipts. The isolated candidate was closed; installed Grafyn remains running. Real note contents were not opened or hashed.
- Final delivery summary: docs/superpowers/plans/2026-09-13-canvas-usability-delivery.md. Recurring reader/note friction and source-review recovery/session defects remain explicit follow-ups; no full-native-pass claim is made.

No installed update or harness merge is included.
