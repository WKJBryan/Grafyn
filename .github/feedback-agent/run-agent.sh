#!/usr/bin/env bash
# Run the agent once per collected issue, each on a clean tree, and save its
# result plus the resulting diff to the output folder. The diff is taken by
# this script, not by the agent. Runs in the job with no GitHub write access.
#
#   run-agent.sh <in-dir> <out-dir>
set -euo pipefail

in_dir="$(realpath "$1")"
out_dir="$(realpath -m "$2")"
repo="$(git rev-parse --show-toplevel)"
here="$(cd "$(dirname "$0")" && pwd)"
mkdir -p "$out_dir"

# Copy the trusted helpers out of the checkout before the agent can touch it.
tools="$(mktemp -d)"
cp "$here/run-tests.sh" "$here/prompt.md" "$tools/"
chmod +x "$tools/run-tests.sh"
export FEEDBACK_AGENT_REPO="$repo"
export FEEDBACK_AGENT_TEST="$tools/run-tests.sh"

allowed_tools="Read,Glob,Grep,Edit,Write,Bash($tools/run-tests.sh:*),Bash(git diff:*),Bash(git status:*)"
disallowed_tools="WebFetch,WebSearch,Task"

shopt -s nullglob
for input in "$in_dir"/issue-*.json; do
  number="$(basename "$input" .json)"; number="${number#issue-}"
  echo "::group::Issue #$number"

  git -C "$repo" reset --hard --quiet
  git -C "$repo" clean -fdq -e frontend/node_modules -e frontend/src-tauri/target -e frontend/dist -e frontend/src-tauri/binaries
  mkdir -p "$repo/.feedback-agent"
  cp "$input" "$repo/.feedback-agent/input.json"

  set +e
  (cd "$repo" && timeout "${FEEDBACK_AGENT_TIMEOUT:-2400}" claude -p "$(sed "s#\$FEEDBACK_AGENT_TEST#$tools/run-tests.sh#g" "$tools/prompt.md")" \
      --model "${FEEDBACK_AGENT_MODEL:-claude-sonnet-5-5}" \
      --max-turns "${FEEDBACK_AGENT_MAX_TURNS:-60}" \
      --allowedTools "$allowed_tools" \
      --disallowedTools "$disallowed_tools" \
      --output-format json > "$out_dir/transcript-$number.json")
  status=$?
  set -e
  echo "agent exit status: $status"

  if [[ -f "$repo/.feedback-agent/result.json" ]]; then
    cp "$repo/.feedback-agent/result.json" "$out_dir/result-$number.json"
  fi
  rm -rf "$repo/.feedback-agent"

  # Stage everything (new files included) and capture the diff ourselves.
  git -C "$repo" add -A
  git -C "$repo" diff --cached --no-color > "$out_dir/issue-$number.patch" || true
  git -C "$repo" reset --quiet
  echo "::endgroup::"
done

cp "$in_dir/open-issues.json" "$out_dir/" 2>/dev/null || echo '[]' > "$out_dir/open-issues.json"
git -C "$repo" reset --hard --quiet
