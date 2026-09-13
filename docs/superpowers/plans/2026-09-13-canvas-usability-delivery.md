# Canvas usability candidate delivery

The approved six-stage implementation is integrated in the isolated `codex/canvas-usability` worktree. **Native acceptance is incomplete.** The candidate is retained for review; the installed release was not updated.

Product freeze: `1ffe7ec25abc0a5c7278829ecb07a2257ef07a75`, based on `fb1cee8`. Windows candidate SHA-256: `9409C30C69F76CB994498D58EA2387CEC86E841DC15472E914984070682EBB7F`. Product source did not change between panel runs; subsequent delivery edits are documentation only.

## Implemented

- Separate provider/context routing and an asynchronously synchronized installed-Ollama model picker, with inherited explicit choices and no automatic cloud fallback.
- Prepared request snapshots, actual context receipts, retrieval status and stale-request protection.
- Shared docked/expanded reading, comparison and branch composition, plus consistent stored card geometry.
- Vault-scoped working notes with authored/transcript separation, update/copy intent and revision/provenance checks.
- Explicit one-model synthesis artifacts with selected-source references and editable insertion review.
- Session-scoped reader/viewport saves, dirty leave guards and first-prompt description prefill.

Shared backend contracts are grouped in `ea62581`; frontend model/context controls, reader, working notes, synthesis review and integration follow in `b6afec9`, `4d9419e`, `19f1d26`, `41882c4` and `6943521`. The full suites validate the integrated candidate, not each intermediate commit independently. [Implementation map and logs](../../../e2e/test-results/canvas-usability-2026-09-13/implementation-delivery.md).

## Verification and observed outcome

Vitest **473/473 across 38 files** and Rust **344/344** passed. Frontend/desktop builds, MCP feature check, file-size/whitespace checks and clean release verification passed. Non-fixing lint has zero errors and 93 warnings. Release verification covers eight Cargo graphs/four target manifests, not four native platform builds.

Native control passed in root and a fresh agent. Operator smoke exercised local generation, branching, comparison, authored-note preservation on transcript refresh, saving and reopening. Later final-build checks verified restart restoration and asynchronous installed-model alias addition/removal. Exact download/refresh latency is unmeasured.

Eleven original persona missions were attempted. Bryan, Mira and Elena completed core and targeted missions: **six completed missions**. Arun core/targeted and Theo targeted/200 stopped at native-tool boundaries. Theo core's initial capture-mismatch claim was disproved by inspection of identical saved images; its corrected status is an evaluator error with an incomplete mission. Four prepared retry profiles were never launched after the persistent 200-node capture obstruction stopped native testing. Failed attempts are retained, not converted into product failures or successes.

The completed core runs produced useful qualified decisions and next actions, then saved and resumed them. Recurring friction remains in below-fold Branch Send, finding new results, comparison selection labels, raw source identifiers and authored conclusions inserted after transcripts. Arun source-inspection acceptance and Theo continuation/large-session acceptance are unestablished. Fixture storage integrity does not establish native readability or performance.

## Reports and remaining work

- [Full native comparison and actual run table](../../../e2e/test-results/canvas-usability-2026-09-13/native-comparison-report.md)
- [Six-stage acceptance map](../../../e2e/test-results/canvas-usability-2026-09-13/acceptance-coverage.md)
- [Ranked focused follow-ups](../../../e2e/test-results/canvas-usability-2026-09-13/ranked-follow-ups.md)
- [Independent integrity review](../../../e2e/test-results/canvas-usability-2026-09-13/independent-integrity-review.md)
- [Native click-map index](../../../e2e/test-results/canvas-usability-2026-09-13/evidence-index.html)
- [Retained sessions and working notes](../../../e2e/test-results/canvas-usability-2026-09-13/retained-sessions.md)

The review identifies a new missing-note recovery UI path that cannot succeed and an inherited background-debate completion handler that can replace the selected session after navigation. A specific mixed-vault context-read interval during store replacement remains an untested risk, not a demonstrated leak. These findings remain open; passing tests do not erase them.

## Preservation and cost

There were 14 visible completed local responses, including two operator responses, all qwen3.5:9b with persisted context receipts. Candidate app paid requests/spend: **zero / US$0**. Auxiliary local inference, total tokens and electricity are unmeasured. The prior baseline conservative bound was US$1.30, leaving US$1.70 of the original US$3 allowance unused.

The installed executable/settings are byte-identical to before receipts; the original vault remains KingWang. Real note contents were not opened or hashed. All 31 original model names/digests match after removal of the owned temporary alias. The isolated candidate was closed after actor release, while installed Grafyn remains running. Synthetic sessions, working notes, unrun fixture copies and failed-run receipts remain under `e2e/test-results/canvas-usability-2026-09-13` as local evaluation artifacts. [Preservation](../../../e2e/test-results/canvas-usability-2026-09-13/preservation-after.json), [model inventory](../../../e2e/test-results/canvas-usability-2026-09-13/model-preservation-final.json), [cost audit](../../../e2e/test-results/canvas-usability-2026-09-13/retained-storage-and-cost.json).

No merge, push, harness merge or installed update is included. Stable native capture/input and the unresolved acceptance/integrity work are required before installed delivery.
