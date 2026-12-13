// Run with: node --test .cloudflare/
import { test } from 'node:test';
import assert from 'node:assert/strict';
import worker, { buildIssue, checkRateLimit, hashInstallId, LIMITS, neutraliseMentions } from './worker.js';

function memoryKv() {
  const store = new Map();
  return {
    store,
    get: async (k) => (store.has(k) ? store.get(k) : null),
    put: async (k, v) => {
      store.set(k, v);
    },
  };
}

function feedbackRequest({ install = 'install-a', ip = '203.0.113.9', body } = {}) {
  return new Request('https://worker.test/feedback', {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      'X-Feedback-Key': 'k',
      'X-Grafyn-Install': install,
      'CF-Connecting-IP': ip,
    },
    body: JSON.stringify(body ?? { title: 'Crash on send', body: 'It crashes.', labels: ['bug', 'user-feedback'] }),
  });
}

test('labels come from the allowlist plus the triage labels', () => {
  const issue = buildIssue(
    { title: 'x', body: 'y', labels: ['bug', 'agent:approved', 'security', 42] },
    'abcdef0123456789',
  );
  assert.deepEqual(issue.labels, ['bug', 'user-feedback', 'needs-triage']);
  assert.match(issue.body, /<!-- grafyn-worker: install=abcdef012345 -->$/);
});

test('@mentions are neutralised but emails and code are left alone', () => {
  const out = neutraliseMentions('ping @WKJBryan and @github/team, mail a@b.co, `@decorator`');
  assert.ok(!out.includes('@WKJBryan'));
  assert.ok(out.includes('@​WKJBryan'));
  assert.ok(out.includes('a@b.co'));
  assert.ok(out.includes('`@decorator`'));
});

test('install ids are hashed, junk is ignored', async () => {
  const h = await hashInstallId('11111111-2222-3333-4444-555555555555');
  assert.match(h, /^[0-9a-f]{64}$/);
  assert.equal(await hashInstallId(''), null);
  assert.equal(await hashInstallId('x'.repeat(101)), null);
});

test('per-install daily cap, then per-IP cap across rotating installs', async () => {
  const env = { FEEDBACK_RATE: memoryKv() };
  const now = Date.parse('2026-12-12T10:00:00Z');
  for (let i = 0; i < LIMITS.perInstallPerDay; i += 1) {
    assert.equal(await checkRateLimit(env, 'inst', '1.2.3.4', now), null);
  }
  const limited = await checkRateLimit(env, 'inst', '1.2.3.4', now);
  assert.ok(limited);
  assert.equal(limited.retryAfter, 14 * 3600);

  // New day, new window.
  assert.equal(await checkRateLimit(env, 'inst', '1.2.3.4', now + 86400000), null);

  // Rotating install ids from one IP still hit the IP cap.
  const env2 = { FEEDBACK_RATE: memoryKv() };
  let allowed = 0;
  for (let i = 0; i < LIMITS.perIpPerDay + 5; i += 1) {
    if ((await checkRateLimit(env2, `inst-${i}`, '9.9.9.9', now)) === null) allowed += 1;
  }
  assert.equal(allowed, LIMITS.perIpPerDay);
});

test('missing KV binding fails open', async () => {
  const warn = console.warn;
  console.warn = () => {};
  try {
    assert.equal(await checkRateLimit({}, 'inst', 'ip'), null);
  } finally {
    console.warn = warn;
  }
});

test('POST /feedback forwards a sanitised issue and returns 429 over the cap', async () => {
  const sent = [];
  const realFetch = globalThis.fetch;
  globalThis.fetch = async (url, init) => {
    sent.push({ url, payload: JSON.parse(init.body) });
    return new Response(JSON.stringify({ number: 7, html_url: 'https://github.com/o/r/issues/7' }), { status: 201 });
  };
  const env = { FEEDBACK_KEY: 'k', GITHUB_FEEDBACK_TOKEN: 't', FEEDBACK_REPO: 'o/r', FEEDBACK_RATE: memoryKv() };
  try {
    const ok = await worker.fetch(
      feedbackRequest({ body: { title: 'Hi @someone', body: 'body', labels: ['bug', 'wontfix'] } }),
      env,
    );
    assert.equal(ok.status, 200);
    assert.deepEqual(await ok.json(), { number: 7, html_url: 'https://github.com/o/r/issues/7' });
    assert.equal(sent[0].url, 'https://api.github.com/repos/o/r/issues');
    assert.deepEqual(sent[0].payload.labels, ['bug', 'user-feedback', 'needs-triage']);
    assert.ok(!sent[0].payload.title.includes('@someone'));

    for (let i = 1; i < LIMITS.perInstallPerDay; i += 1) {
      assert.equal((await worker.fetch(feedbackRequest(), env)).status, 200);
    }
    const limited = await worker.fetch(feedbackRequest(), env);
    assert.equal(limited.status, 429);
    assert.ok(Number(limited.headers.get('Retry-After')) > 0);
    assert.equal(sent.length, LIMITS.perInstallPerDay);
  } finally {
    globalThis.fetch = realFetch;
  }
});

test('rejects oversize bodies and bad keys before touching GitHub', async () => {
  const env = { FEEDBACK_KEY: 'k', GITHUB_FEEDBACK_TOKEN: 't', FEEDBACK_REPO: 'o/r' };
  const big = await worker.fetch(feedbackRequest({ body: { title: 't', body: 'x'.repeat(60001) } }), env);
  assert.equal(big.status, 400);
  const bad = await worker.fetch(
    new Request('https://worker.test/feedback', { method: 'POST', headers: { 'X-Feedback-Key': 'nope' }, body: '{}' }),
    env,
  );
  assert.equal(bad.status, 401);
});
