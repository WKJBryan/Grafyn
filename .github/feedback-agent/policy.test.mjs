// Run with: node --test .github/feedback-agent/policy.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { checkPatch, cleanText, commentFor, isAllowedPath, labelChanges, validateResult } from './policy.mjs';

const open = new Set([10, 11, 12]);

function diff(path, body = '+added line\n-removed line', extra = '') {
  return `diff --git a/${path} b/${path}\n${extra}--- a/${path}\n+++ b/${path}\n@@ -1 +1 @@\n${body}\n`;
}

test('paths: source and tests allowed, workflow, config, secrets-adjacent code denied', () => {
  assert.ok(isAllowedPath('frontend/src/components/FeedbackModal.vue'));
  assert.ok(isAllowedPath('frontend/src-tauri/src/services/search.rs'));
  for (const p of [
    '.github/workflows/test.yml',
    '.cloudflare/worker.js',
    'frontend/package.json',
    'frontend/src-tauri/Cargo.toml',
    'frontend/src-tauri/build.rs',
    'frontend/src-tauri/src/services/feedback.rs',
    'frontend/src-tauri/src/services/openrouter.rs',
    'frontend/src/../../.github/x',
    'CLAUDE.md',
    'frontend/scripts/prepare-sidecar.cjs',
  ]) {
    assert.equal(isAllowedPath(p), false, p);
  }
});

test('patch needs a test and stays small', () => {
  const fix = diff('frontend/src/components/NoteList.vue');
  const spec = diff('frontend/src/__tests__/unit/components/NoteList.spec.js');
  assert.deepEqual(checkPatch(fix + spec).ok, true);
  assert.match(checkPatch(fix).reason, /no test/);
  assert.match(checkPatch(fix + spec + diff('.github/workflows/x.yml')).reason, /disallowed path/);
  const huge = diff('frontend/src/a.js', Array(900).fill('+x').join('\n'));
  assert.match(checkPatch(huge + spec).reason, /lines/);
  assert.match(checkPatch('').reason, /empty/);
});

test('rust inline test modules count as tests; renames check both sides', () => {
  const rust = diff('frontend/src-tauri/src/services/search.rs');
  const rustTest = diff('frontend/src-tauri/src/services/twin/decisions/tests.rs');
  assert.ok(checkPatch(rust + rustTest).ok);
  const rename = 'diff --git a/.github/x.yml b/frontend/src/x.spec.js\nrename from .github/x.yml\nrename to frontend/src/x.spec.js\n';
  assert.match(checkPatch(rename).reason, /disallowed/);
});

test('an added #[test] in a Rust source file counts as a test', () => {
  const path = 'frontend/src-tauri/src/services/search.rs';
  assert.equal(checkPatch(diff(path, '+    #[test]\n+    fn finds_colons() {}')).ok, true);
  assert.equal(checkPatch(diff(path, '+    #[tokio::test]\n+    async fn finds_colons() {}')).ok, true);
  assert.equal(checkPatch(diff(path, '-    #[test]\n-    fn finds_colons() {}')).ok, false);
  assert.equal(checkPatch(diff(path, '+// #[test]')).ok, false);
  assert.equal(checkPatch(diff('frontend/src/a.js', '+#[test]')).ok, false);
});

test('binary, symlink and mode changes are rejected', () => {
  const spec = diff('frontend/src/__tests__/a.spec.js');
  assert.match(checkPatch(spec + 'diff --git a/frontend/src/x.png b/frontend/src/x.png\nGIT binary patch\n').reason, /binary/);
  assert.match(checkPatch(spec + diff('frontend/src/run.js', '+x', 'old mode 100644\nnew mode 100755\n')).reason, /mode/);
});

test('results are validated against the issue they were given', () => {
  assert.equal(validateResult({ number: 11, decision: 'fix' }, { issueNumber: 10, openIssueNumbers: open }).ok, false);
  assert.equal(validateResult({ number: 10, decision: 'merge-it' }, { issueNumber: 10, openIssueNumbers: open }).ok, false);
  assert.equal(validateResult({ number: 10, decision: 'needs-info' }, { issueNumber: 10, openIssueNumbers: open }).ok, false);
  assert.equal(validateResult({ number: 10, decision: 'duplicate', duplicate_of: 10 }, { issueNumber: 10, openIssueNumbers: open }).ok, false);
  assert.equal(validateResult({ number: 10, decision: 'duplicate', duplicate_of: 999 }, { issueNumber: 10, openIssueNumbers: open }).ok, false);
  const dup = validateResult({ number: 10, decision: 'duplicate', duplicate_of: 12, category: 'admin' }, { issueNumber: 10, openIssueNumbers: open });
  assert.ok(dup.ok);
  assert.equal(dup.result.duplicateOf, 12);
  assert.equal(dup.result.category, null);
});

test('comment text cannot ping, link, or inject markup', () => {
  const out = cleanText('# Hi @WKJBryan see https://evil.example/x and [click](https://evil.example) <img src=x> ![p](u)', 800);
  assert.ok(!out.includes('@WKJBryan'));
  assert.ok(!out.includes('evil.example'));
  assert.ok(!out.includes('<img'));
  assert.ok(!out.startsWith('#'));
  assert.equal(cleanText('x'.repeat(50), 10).length, 10);
});

test('labels and comments follow the decision', () => {
  const fix = { number: 10, decision: 'fix', category: 'bug' };
  assert.deepEqual(labelChanges(fix, { patchAccepted: true }), {
    add: ['agent:triaged', 'bug', 'agent:fix-proposed'],
    remove: ['needs-triage'],
  });
  assert.ok(labelChanges(fix, { patchAccepted: false }).add.includes('agent:needs-human'));
  assert.match(commentFor(fix, { prNumber: 42 }), /draft PR #42/);
  assert.match(commentFor({ decision: 'duplicate', duplicateOf: 12 }), /#12/);
  assert.equal(commentFor({ decision: 'not-actionable' }), null);
});
