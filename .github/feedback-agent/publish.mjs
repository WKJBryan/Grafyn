// Trusted publisher. Reads the agent job's output (data only), checks it with
// policy.mjs, and then labels issues, posts templated comments, and opens one
// DRAFT pull request per accepted patch. It never merges, approves, closes
// issues, or pushes to an existing branch.
//
// Usage: node publish.mjs <agent-out-dir>
// Env: GITHUB_TOKEN (issues/pull-requests/contents write), GITHUB_REPOSITORY,
//      BASE_BRANCH (default main), DRY_RUN=1 to only print the plan.
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { client } from './github.mjs';
import { PIPELINE_LABELS, checkPatch, commentFor, labelChanges, validateResult } from './policy.mjs';

const outDir = process.argv[2] || 'agent-out';
const dryRun = process.env.DRY_RUN === '1';
const base = process.env.BASE_BRANCH || 'main';
const gh = dryRun ? null : client();
const summary = [];

const openIssueNumbers = new Set(
  JSON.parse(readFileSync(join(outDir, 'open-issues.json'), 'utf8')).filter(Number.isInteger),
);

function git(...args) {
  return execFileSync('git', args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'] }).trim();
}

async function ensureLabels() {
  if (dryRun) return;
  const existing = new Set((await gh.list('/repos/{repo}/labels')).map((l) => l.name));
  for (const [name, meta] of Object.entries(PIPELINE_LABELS)) {
    if (!existing.has(name)) await gh.call('POST', '/repos/{repo}/labels', { name, ...meta });
  }
}

async function openDraftPr(result, patchPath) {
  const branch = `feedback-agent/issue-${result.number}`;
  if (dryRun) return { number: 'dry-run', branch };
  try {
    await gh.call('GET', `/repos/{repo}/branches/${encodeURIComponent(branch)}`);
    throw new Error(`branch ${branch} already exists; leaving it for a human`);
  } catch (e) {
    if (e.status !== 404) throw e;
  }

  git('fetch', '--quiet', 'origin', base);
  git('checkout', '--quiet', '-B', branch, `origin/${base}`);
  git('apply', '--index', '--whitespace=nowarn', patchPath);
  git('-c', 'user.name=grafyn-feedback-agent', '-c', 'user.email=41898282+github-actions[bot]@users.noreply.github.com',
    'commit', '--quiet', '-m', `fix: proposed fix for feedback issue #${result.number}\n\nDrafted by the feedback agent. Needs maintainer review.`);
  git('push', '--quiet', 'origin', `HEAD:refs/heads/${branch}`);

  const body = [
    `Proposed fix for #${result.number} from the daily feedback agent. **Draft: a maintainer must review, run CI and merge.**`,
    '',
    '## What the agent says',
    '',
    '> The text below is model output that was steered by an untrusted public issue. Verify it against the diff.',
    '',
    result.summary.split('\n').map((l) => `> ${l}`).join('\n') || '> (no summary)',
    '',
    result.testName ? `Test: \`${result.testName.replace(/`/g, '')}\`` : '',
    '',
    `Refs #${result.number}`,
  ].join('\n');
  const pr = await gh.call('POST', '/repos/{repo}/pulls', {
    title: `fix: feedback #${result.number} (agent draft)`,
    head: branch,
    base,
    body,
    draft: true,
    maintainer_can_modify: true,
  });
  return { number: pr.number, branch };
}

async function applyIssueUpdates(result, { prNumber, patchRejection }) {
  const { add, remove } = labelChanges(result, { patchAccepted: Boolean(prNumber) });
  const comment = commentFor(result, { prNumber, patchRejection });
  summary.push(`#${result.number}: ${result.decision}${prNumber ? ` → draft PR #${prNumber}` : ''}${patchRejection ? ` (patch held: ${patchRejection})` : ''}; +[${add}] -[${remove}]`);
  if (dryRun) {
    if (comment) summary.push(`  comment: ${comment.split('\n')[0]}`);
    return;
  }
  await gh.call('POST', `/repos/{repo}/issues/${result.number}/labels`, { labels: add });
  for (const name of remove) {
    await gh.call('DELETE', `/repos/{repo}/issues/${result.number}/labels/${encodeURIComponent(name)}`).catch((e) => {
      if (e.status !== 404) throw e;
    });
  }
  if (comment) await gh.call('POST', `/repos/{repo}/issues/${result.number}/comments`, { body: comment });
}

await ensureLabels();

const resultFiles = readdirSync(outDir).filter((f) => /^result-\d+\.json$/.test(f));
const patchOnly = readdirSync(outDir).filter((f) => /^issue-\d+\.patch$/.test(f));
for (const file of patchOnly) {
  const n = Number(file.match(/\d+/)[0]);
  if (!resultFiles.includes(`result-${n}.json`)) summary.push(`#${n}: no result file from the agent; skipped`);
}

for (const file of resultFiles) {
  const issueNumber = Number(file.match(/\d+/)[0]);
  if (!openIssueNumbers.has(issueNumber)) {
    summary.push(`#${issueNumber}: not an open issue; skipped`);
    continue;
  }
  let raw;
  try {
    raw = JSON.parse(readFileSync(join(outDir, file), 'utf8'));
  } catch {
    summary.push(`#${issueNumber}: unreadable result; skipped`);
    continue;
  }
  const checked = validateResult(raw, { issueNumber, openIssueNumbers });
  if (!checked.ok) {
    summary.push(`#${issueNumber}: rejected result (${checked.reason}); skipped`);
    continue;
  }
  const result = checked.result;

  let prNumber = null;
  let patchRejection = null;
  if (result.decision === 'fix') {
    const patchPath = join(outDir, `issue-${issueNumber}.patch`);
    const patch = existsSync(patchPath) ? readFileSync(patchPath, 'utf8') : '';
    const verdict = checkPatch(patch);
    if (!verdict.ok) {
      patchRejection = verdict.reason;
    } else {
      try {
        prNumber = (await openDraftPr(result, patchPath)).number;
      } catch (e) {
        patchRejection = `could not open PR: ${e.message}`;
      } finally {
        if (!dryRun) git('checkout', '--quiet', '--detach', `origin/${base}`);
      }
    }
  }
  try {
    await applyIssueUpdates(result, { prNumber, patchRejection });
  } catch (e) {
    summary.push(`#${issueNumber}: failed to update issue: ${e.message}`);
  }
}

const report = ['## Feedback agent', '', ...(summary.length ? summary.map((s) => `- ${s}`) : ['- nothing to publish'])].join('\n');
console.log(report);
if (process.env.GITHUB_STEP_SUMMARY) writeFileSync(process.env.GITHUB_STEP_SUMMARY, `${report}\n`, { flag: 'a' });
