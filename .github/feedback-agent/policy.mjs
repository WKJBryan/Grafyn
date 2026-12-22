// Trusted policy for the feedback agent. The agent job has no GitHub write
// access; it only leaves data (a result JSON and a diff) behind. The publish
// job runs this code from the default branch to decide what, if anything, of
// that data reaches GitHub. Everything the agent produced is treated as
// possibly steered by a malicious issue.

/** Decisions the agent may return. */
export const DECISIONS = ['fix', 'needs-info', 'duplicate', 'cannot-reproduce', 'not-actionable'];

/** Category labels the agent may apply (on top of the worker's labels). */
export const CATEGORY_LABELS = ['bug', 'enhancement', 'question'];

/** Labels this pipeline manages. Created on first run if missing. */
export const PIPELINE_LABELS = {
  'needs-triage': { color: 'fbca04', description: 'New in-app feedback waiting for the triage agent' },
  'agent:triaged': { color: 'c5def5', description: 'The feedback agent has looked at this issue' },
  'agent:fix-proposed': { color: '0e8a16', description: 'The feedback agent opened a draft PR' },
  'agent:needs-human': { color: 'e99695', description: 'The agent proposed a fix that policy held back for a maintainer' },
  'agent:cannot-reproduce': { color: 'd4c5f9', description: 'The feedback agent could not reproduce this' },
  'needs-info': { color: 'f9d0c4', description: 'More detail needed from the reporter' },
  duplicate: { color: 'cfd3d7', description: 'This issue or pull request already exists' },
};

/** Where an agent patch may touch. Anything else rejects the whole patch. */
const ALLOWED_PATH_PREFIXES = ['frontend/src/', 'frontend/src-tauri/src/'];

/** Never touchable, even under an allowed prefix. */
const DENIED_PATH_PATTERNS = [
  /(^|\/)\.github\//,
  /(^|\/)\.cloudflare\//,
  /(^|\/)\.claude\//,
  /(^|\/)CLAUDE\.md$/i,
  /(^|\/)build\.rs$/,
  /(^|\/)(Cargo\.(toml|lock)|package(-lock)?\.json|tauri\.conf\.json)$/,
  /frontend\/src-tauri\/src\/services\/feedback\.rs$/,
  /frontend\/src-tauri\/src\/services\/redact\.rs$/,
  /frontend\/src-tauri\/src\/services\/(openrouter|settings|ollama)\.rs$/,
];

/** Test files: a fix must add or change at least one, or add an inline Rust `#[test]`. */
const TEST_PATH_PATTERNS = [
  /^frontend\/src\/__tests__\//,
  /\.spec\.js$/,
  /^frontend\/src-tauri\/src\/.*\/tests?(\.rs|\/)/,
  /^frontend\/src-tauri\/src\/.*_tests?\.rs$/,
];

export const MAX_PATCH_CHANGED_LINES = 800;
export const MAX_PATCH_FILES = 12;
export const MAX_COMMENT_CHARS = 800;
export const MAX_SUMMARY_CHARS = 1500;

/**
 * Validate one agent result against the issue it was given.
 * Returns { ok: true, result } with normalised fields, or { ok: false, reason }.
 */
export function validateResult(raw, { issueNumber, openIssueNumbers }) {
  if (!raw || typeof raw !== 'object') return { ok: false, reason: 'result is not an object' };
  if (raw.number !== issueNumber) return { ok: false, reason: `result is for #${raw.number}, expected #${issueNumber}` };
  if (!DECISIONS.includes(raw.decision)) return { ok: false, reason: `unknown decision ${JSON.stringify(raw.decision)}` };

  const result = {
    number: issueNumber,
    decision: raw.decision,
    category: CATEGORY_LABELS.includes(raw.category) ? raw.category : null,
    summary: cleanText(raw.summary, MAX_SUMMARY_CHARS),
    question: null,
    duplicateOf: null,
    testName: cleanText(raw.test_name, 200),
  };

  if (raw.decision === 'needs-info') {
    result.question = cleanText(raw.question, MAX_COMMENT_CHARS);
    if (!result.question) return { ok: false, reason: 'needs-info without a question' };
  }
  if (raw.decision === 'duplicate') {
    const dup = Number(raw.duplicate_of);
    if (!Number.isInteger(dup) || dup === issueNumber || !openIssueNumbers.has(dup)) {
      return { ok: false, reason: `duplicate_of ${raw.duplicate_of} is not another open issue` };
    }
    result.duplicateOf = dup;
  }
  return { ok: true, result };
}

/**
 * Plain text safe to post on a public issue: no mentions, links, images,
 * HTML, or markdown headings; single-line-ish; length-capped.
 */
export function cleanText(value, max) {
  if (typeof value !== 'string') return '';
  let text = value
    .replace(/<[^>]*>/g, '')
    .replace(/!\[[^\]]*\]\([^)]*\)/g, '')
    .replace(/\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/\bhttps?:\/\/\S+/gi, '[link removed]')
    .replace(/(^|[^\w`])@([A-Za-z0-9][A-Za-z0-9-]*)/g, '$1@​$2')
    .replace(/^#+\s*/gm, '')
    .replace(/\r/g, '')
    .replace(/\n{3,}/g, '\n\n')
    .trim();
  if (text.length > max) text = `${text.slice(0, max - 1)}…`;
  return text;
}

/** Files touched by a unified git diff, with added/removed line counts. */
export function parsePatch(patch) {
  const files = new Map();
  let current = null;
  for (const line of patch.split('\n')) {
    const header = line.match(/^diff --git a\/(.+?) b\/(.+)$/);
    if (header) {
      current = { from: header[1], to: header[2], changed: 0, binary: false, mode: false, rustTest: false };
      files.set(`${header[1]}\u0000${header[2]}`, current);
      continue;
    }
    if (!current) continue;
    if (current.to.endsWith('.rs') && /^\+\s*#\[(tokio::)?test\b/.test(line)) current.rustTest = true;
    if (/^(new|deleted) file mode 1[02]0755|^(old|new) mode /.test(line)) current.mode = true;
    if (/^new file mode 120000|^GIT binary patch|^Binary files /.test(line)) current.binary = true;
    if ((line.startsWith('+') && !line.startsWith('+++')) || (line.startsWith('-') && !line.startsWith('---'))) {
      current.changed += 1;
    }
  }
  return [...files.values()];
}

/** Whether a diff may become a draft PR. Returns { ok, reason, files }. */
export function checkPatch(patch) {
  if (typeof patch !== 'string' || !patch.trim()) return { ok: false, reason: 'empty patch' };
  const files = parsePatch(patch);
  if (files.length === 0) return { ok: false, reason: 'no files in patch' };
  if (files.length > MAX_PATCH_FILES) return { ok: false, reason: `touches ${files.length} files (max ${MAX_PATCH_FILES})` };

  let changed = 0;
  for (const f of files) {
    for (const path of new Set([f.from, f.to])) {
      if (!isAllowedPath(path)) return { ok: false, reason: `touches disallowed path ${path}` };
    }
    if (f.binary) return { ok: false, reason: `binary or symlink change in ${f.to}` };
    if (f.mode) return { ok: false, reason: `file mode change in ${f.to}` };
    changed += f.changed;
  }
  if (changed > MAX_PATCH_CHANGED_LINES) {
    return { ok: false, reason: `changes ${changed} lines (max ${MAX_PATCH_CHANGED_LINES})` };
  }
  if (!files.some((f) => f.rustTest || TEST_PATH_PATTERNS.some((rx) => rx.test(f.to)))) {
    return { ok: false, reason: 'no test added or changed' };
  }
  return { ok: true, files: files.map((f) => f.to) };
}

export function isAllowedPath(path) {
  if (!path || path.includes('..') || path.startsWith('/') || path.includes('\\')) return false;
  if (!ALLOWED_PATH_PREFIXES.some((p) => path.startsWith(p))) return false;
  return !DENIED_PATH_PATTERNS.some((rx) => rx.test(path));
}

/** Labels to add and remove on the issue for a validated result. */
export function labelChanges(result, { patchAccepted }) {
  const add = ['agent:triaged'];
  if (result.category) add.push(result.category);
  switch (result.decision) {
    case 'fix':
      add.push(patchAccepted ? 'agent:fix-proposed' : 'agent:needs-human');
      break;
    case 'needs-info':
      add.push('needs-info');
      break;
    case 'duplicate':
      add.push('duplicate');
      break;
    case 'cannot-reproduce':
      add.push('agent:cannot-reproduce');
      break;
    default:
      break;
  }
  return { add: [...new Set(add)], remove: ['needs-triage'] };
}

/** Comment text the publish job posts. Fixed templates around cleaned text. */
export function commentFor(result, { prNumber, patchRejection } = {}) {
  const footer = '\n\n---\n_Automated triage by the Grafyn feedback agent. A maintainer reviews every change._';
  switch (result.decision) {
    case 'needs-info':
      return `Thanks for the report. To reproduce this we need a bit more detail:\n\n${result.question}${footer}`;
    case 'duplicate':
      return `This looks like a duplicate of #${result.duplicateOf}. A maintainer will confirm.${footer}`;
    case 'fix':
      if (prNumber) return `A proposed fix is in draft PR #${prNumber}, waiting for maintainer review.${footer}`;
      return patchRejection
        ? `The agent attempted a fix, but it was held back for a maintainer (${cleanText(patchRejection, 200)}).${footer}`
        : null;
    case 'cannot-reproduce':
      return `The agent could not reproduce this yet. A maintainer will take a look.${footer}`;
    default:
      return null;
  }
}
