# In-app feedback and the feedback agent

In-app feedback becomes a public GitHub issue that a daily agent can triage and, where it can reproduce a bug with a failing test, propose a fix for as a **draft** pull request. A maintainer always reviews and merges.

```
App (FeedbackModal) ──preview──► user approves exact text
   │  title, description, version/OS, redacted logs, X-Grafyn-Install
   ▼
Cloudflare worker /feedback ── rate limit (KV) ── label allowlist ── neutralise @mentions
   ▼
GitHub issue  [bug|enhancement|feedback] + user-feedback + needs-triage
   ▼  (daily, once enabled)
feedback-agent.yml
   agent job   read-only token, egress blocked, issue text = untrusted data
               → result-N.json + issue-N.patch (diff taken by the script)
   publish job trusted policy.mjs → labels, templated comment, DRAFT PR
```

## What a report contains

`FeedbackModal.vue` attaches the app version and OS and the last 200 log lines by default, and shows the user the exact issue body before sending. Either attachment can be unticked.

- Logs come from an in-memory ring buffer (`services/log_buffer.rs`): warnings and errors from every crate, plus `info` from Grafyn's own modules. Nothing is written to disk.
- `services/redact.rs` replaces the vault, data and home folders, note file names under the vault, user names in home paths, e-mails, API keys, bearer tokens, `key=value` secrets and URL query strings. The preview is the real safeguard; redaction is the net under it.
- What is sent is exactly what was previewed (the backend re-redacts supplied logs, which is idempotent).
- A random install id (`data/feedback/install_id`) is sent as `X-Grafyn-Install` for rate limiting. The worker stores only its SHA-256 and writes the first 12 hex characters into an HTML comment on the issue so the agent can spot repeat reporters.
- A report is queued only when it certainly was not posted: offline, connection failed, rate limited (429), or the worker answers that it is not configured (503) or that GitHub refused the issue (502 with GitHub's 4xx status). Queued reports are sent at the next start. Other 4xx answers are shown to the user. After any other 5xx or a lost answer the user is told that the report may already have been posted, and it is not queued, because a retry could open a second public issue.
- A queued report that gets such an unclear answer, or a 400, stays in `data/feedback/` as `<id>.sending` and is not sent again. `feedback_status` counts these files in `held_count` and names them in `message` until they are deleted.

## Worker

`.cloudflare/worker.js`. Tests: `node --test .cloudflare/worker.test.mjs`.

- Daily caps: 5 per install, 20 per IP (an IP cap backs up rotating install ids). Fixed windows in the `FEEDBACK_RATE` KV namespace; without the binding the worker accepts feedback unthrottled and logs a warning.
- Labels: only `bug`, `enhancement`, `feedback` are accepted from the client; the worker always adds `user-feedback` and `needs-triage`. A reporter cannot pre-apply any label the agent or a human relies on.
- Title ≤ 200 characters, body ≤ 60,000.

Deploying (maintainer only):

```bash
cd .cloudflare
npx wrangler kv namespace create FEEDBACK_RATE   # paste the id into wrangler.toml and uncomment
npx wrangler deploy
```

## The agent workflow

`.github/workflows/feedback-agent.yml`, scripts in `.github/feedback-agent/`. Tests: `node --test .github/feedback-agent/policy.test.mjs`.

Each run picks up to 3 open `user-feedback` issues without `agent:triaged` (oldest first). Per issue, on a clean tree, Claude Code runs headless with only file tools and a test runner, and writes a decision: `fix`, `needs-info`, `duplicate`, `cannot-reproduce` or `not-actionable`. The workflow, not the agent, captures the diff.

### Why issue text cannot take over

- **No write token in the agent job.** It has `contents: read, issues: read`; checkout does not persist credentials; the collect step's token is not passed to later steps.
- **No network beyond model and package endpoints** (`harden-runner` in block mode).
- **Narrow tools.** `Read, Glob, Grep, Edit, Write`, `git diff/status`, and a test runner copied outside the checkout (so the agent cannot edit it) that strips the API key from test processes. No web, no shell.
- **Trusted publish.** `publish.mjs` and `policy.mjs` run from the default branch and only read the agent's data. A patch becomes a draft PR only if it stays under `frontend/src/` or `frontend/src-tauri/src/`, avoids feedback/redaction/key-handling services, adds or changes a test, has no binary or mode changes, and is ≤ 12 files and ≤ 800 changed lines. Anything else is labelled `agent:needs-human`.
- **Comments are templates** around cleaned text (no links, @mentions, HTML or headings, length-capped). The agent never closes, merges or approves.

Residual risk: the agent process holds the model API key, and code it writes runs in tests. Use a dedicated key with a low monthly spend limit, and keep egress blocking on.

### Labels

| Label | Meaning |
|---|---|
| `needs-triage` | Added by the worker; removed after triage |
| `agent:triaged` | The agent has processed the issue (add `issue_numbers` to re-run) |
| `agent:fix-proposed` | A draft PR is open |
| `agent:needs-human` | The agent proposed a fix that policy held back |
| `agent:cannot-reproduce` | No reproduction yet |
| `needs-info` | The agent asked the reporter a question |
| `duplicate` | Likely duplicate (left open for a maintainer) |

Missing labels are created on the first publish.

### Switch-on checklist

1. Deploy the worker with the KV namespace (above).
2. Add the repository secret `FEEDBACK_AGENT_ANTHROPIC_API_KEY` (a dedicated key with a spend limit). Optionally set the variable `FEEDBACK_AGENT_MODEL`.
3. Protect `main` (require PR + CI), so no token used here can push to it.
4. Optional: add `FEEDBACK_AGENT_PR_TOKEN`, a fine-grained token for this repo only with contents, pull requests and issues write. Without it, agent PRs are opened with the default token and CI will not run on them until a maintainer pushes to the branch.
5. Run the workflow manually with `dry_run` on and read the step summary and the `agent-out` artifact. If harden-runner blocked an endpoint the run needs, add it to `allowed-endpoints`.
6. Run once with `dry_run` off on a single issue (`issue_numbers`).
7. Pin `CLAUDE_CODE_VERSION`, then uncomment the `schedule` trigger.

Reporters filing from the app usually have no GitHub account, so `needs-info` questions often go unanswered. Treat them as notes for the maintainer too.
