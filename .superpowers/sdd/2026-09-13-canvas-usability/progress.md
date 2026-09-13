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
- Fresh Bryan core is running; Bryan targeted, remaining serial persona runs, final clean release verification and native comparison report remain pending.

No installed update or harness merge is included.
