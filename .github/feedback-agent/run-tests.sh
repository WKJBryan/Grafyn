#!/usr/bin/env bash
# Test runner for the feedback agent. The workflow copies this file outside the
# checkout (so the agent cannot edit it) and exposes it as $FEEDBACK_AGENT_TEST.
# Tests run with the model API key removed from their environment.
#
#   run-tests.sh rust   [cargo test filter]
#   run-tests.sh vitest <frontend-relative spec path>
set -euo pipefail

repo="${FEEDBACK_AGENT_REPO:?FEEDBACK_AGENT_REPO must point at the checkout}"
kind="${1:-}"
shift || true

clean_env=(env -u ANTHROPIC_API_KEY -u CLAUDE_CODE_OAUTH_TOKEN -u GITHUB_TOKEN -u ACTIONS_RUNTIME_TOKEN -u ACTIONS_ID_TOKEN_REQUEST_TOKEN)

case "$kind" in
  rust)
    filter="${1:-}"
    if [[ -n "$filter" && ! "$filter" =~ ^[A-Za-z0-9_:]+$ ]]; then
      echo "rust filter must match [A-Za-z0-9_:]+" >&2
      exit 2
    fi
    cd "$repo/frontend/src-tauri"
    exec timeout 1500 "${clean_env[@]}" cargo test --quiet ${filter:+"$filter"}
    ;;
  vitest)
    spec="${1:?spec path required}"
    if [[ ! "$spec" =~ ^src/[A-Za-z0-9_./-]+\.spec\.js$ || "$spec" == *..* ]]; then
      echo "spec must be a frontend-relative path like src/__tests__/unit/x.spec.js" >&2
      exit 2
    fi
    cd "$repo/frontend"
    exec timeout 600 "${clean_env[@]}" npx vitest run "$spec"
    ;;
  *)
    echo "usage: run-tests.sh rust [filter] | vitest <spec>" >&2
    exit 2
    ;;
esac
