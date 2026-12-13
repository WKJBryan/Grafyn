/**
 * Grafyn Worker
 *
 * Serves Tauri auto-update assets from Cloudflare R2 and proxies
 * feedback submissions to GitHub Issues.
 *
 * Routes:
 *   GET  /latest.json              → Update manifest (5-min cache)
 *   GET  /download/:version/:file  → Installer binary (1-hour cache)
 *   POST /feedback                 → Proxy to GitHub Issues API
 *   GET  /                         → Health check
 *
 * Secrets (set via `wrangler secret put`):
 *   GITHUB_FEEDBACK_TOKEN  — GitHub PAT with issues:write scope
 *   FEEDBACK_KEY           — Shared anti-abuse key checked via X-Feedback-Key header
 *
 * Env vars (set in wrangler.toml):
 *   FEEDBACK_REPO          — GitHub repo in "owner/repo" format
 *
 * Bindings (wrangler.toml):
 *   FEEDBACK_RATE          — KV namespace for per-install / per-IP rate limits.
 *                            Without it, feedback is accepted unthrottled.
 *
 * The app's X-Feedback-Key ships in a public binary, so it only stops casual
 * abuse. Real spam control is the rate limit below. Everything in an issue is
 * untrusted input: the worker sets labels itself and neutralises @mentions,
 * and the triage agent treats issue text as data, never instructions.
 */

/** Daily caps. A fresh install id gets a new bucket, so the IP cap backs it up. */
export const LIMITS = {
  perInstallPerDay: 5,
  perIpPerDay: 20,
};

/** Labels a client may request. Anything else is dropped. */
const CLIENT_LABELS = new Set(['bug', 'enhancement', 'feedback']);
/** Labels the worker always adds. `needs-triage` is the agent's work queue. */
const SERVER_LABELS = ['user-feedback', 'needs-triage'];

const MAX_TITLE = 200;
const MAX_BODY = 60000;

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    const path = url.pathname;

    // CORS preflight
    if (request.method === 'OPTIONS') {
      return new Response(null, {
        headers: corsHeaders(),
      });
    }

    try {
      // Route: POST /feedback
      if (request.method === 'POST' && path === '/feedback') {
        return await handleFeedback(request, env);
      }

      // All other routes are GET-only
      if (request.method !== 'GET') {
        return jsonResponse({ error: 'Method not allowed' }, 405);
      }

      // Route: GET /latest.json
      if (path === '/latest.json') {
        return await serveObject(env, 'latest.json', {
          'Content-Type': 'application/json',
          'Cache-Control': 'public, max-age=300', // 5-minute cache
        });
      }

      // Route: GET /download/:version/:filename
      const downloadMatch = path.match(/^\/download\/([^/]+)\/(.+)$/);
      if (downloadMatch) {
        const [, version, filename] = downloadMatch;
        const key = `${version}/${filename}`;
        return await serveObject(env, key, {
          'Content-Type': 'application/octet-stream',
          'Content-Disposition': `attachment; filename="${filename}"`,
          'Cache-Control': 'public, max-age=3600', // 1-hour cache
        });
      }

      // Route: GET / — health check
      if (path === '/') {
        return jsonResponse({
          service: 'grafyn-updater',
          status: 'ok',
        });
      }

      return jsonResponse({ error: 'Not found' }, 404);
    } catch (err) {
      return jsonResponse({ error: 'Internal server error' }, 500);
    }
  },
};

/**
 * Handle POST /feedback — validate, rate-limit, sanitise, proxy to GitHub Issues.
 */
export async function handleFeedback(request, env) {
  // Check anti-abuse key
  const feedbackKey = request.headers.get('X-Feedback-Key');
  if (!feedbackKey || feedbackKey !== env.FEEDBACK_KEY) {
    return jsonResponse({ error: 'Unauthorized' }, 401);
  }

  // Check worker has required config
  if (!env.GITHUB_FEEDBACK_TOKEN || !env.FEEDBACK_REPO) {
    return jsonResponse({ error: 'Feedback service not configured' }, 503);
  }

  // Parse and validate request body
  let body;
  try {
    body = await request.json();
  } catch {
    return jsonResponse({ error: 'Invalid JSON body' }, 400);
  }

  if (!body.title || typeof body.title !== 'string' || body.title.trim().length === 0) {
    return jsonResponse({ error: 'title is required' }, 400);
  }
  if (!body.body || typeof body.body !== 'string' || body.body.trim().length === 0) {
    return jsonResponse({ error: 'body is required' }, 400);
  }
  if (body.labels && !Array.isArray(body.labels)) {
    return jsonResponse({ error: 'labels must be an array' }, 400);
  }
  if (body.title.length > MAX_TITLE) {
    return jsonResponse({ error: `title must be at most ${MAX_TITLE} characters` }, 400);
  }
  if (body.body.length > MAX_BODY) {
    return jsonResponse({ error: `body must be at most ${MAX_BODY} characters` }, 400);
  }

  const installHash = await hashInstallId(request.headers.get('X-Grafyn-Install'));
  const limited = await checkRateLimit(env, installHash, clientIp(request));
  if (limited) {
    return jsonResponse(
      { error: 'Too many reports today. Please try again tomorrow.' },
      429,
      { 'Retry-After': String(limited.retryAfter) },
    );
  }

  const issue = buildIssue(body, installHash);

  // Forward to GitHub Issues API
  const githubUrl = `https://api.github.com/repos/${env.FEEDBACK_REPO}/issues`;

  const githubResponse = await fetch(githubUrl, {
    method: 'POST',
    headers: {
      'Authorization': `Bearer ${env.GITHUB_FEEDBACK_TOKEN}`,
      'User-Agent': 'Grafyn-Feedback-Worker',
      'Accept': 'application/vnd.github+json',
      'X-GitHub-Api-Version': '2022-11-28',
      'Content-Type': 'application/json',
    },
    body: JSON.stringify(issue),
  });

  const githubData = await githubResponse.json();

  if (!githubResponse.ok) {
    return jsonResponse(
      { error: 'GitHub API error', status: githubResponse.status, detail: githubData.message },
      502,
    );
  }

  return jsonResponse({
    number: githubData.number,
    html_url: githubData.html_url,
  });
}

/**
 * Build the GitHub issue payload. Labels come from an allowlist plus the
 * worker's own triage labels, so a reporter can never pre-apply a label the
 * triage agent or a human relies on. @mentions are broken with a zero-width
 * space so reports cannot ping people.
 */
export function buildIssue(body, installHash) {
  const requested = Array.isArray(body.labels) ? body.labels : [];
  const labels = [
    ...new Set([
      ...requested.filter((l) => typeof l === 'string' && CLIENT_LABELS.has(l)),
      ...SERVER_LABELS,
    ]),
  ];
  const marker = installHash
    ? `\n<!-- grafyn-worker: install=${installHash.slice(0, 12)} -->`
    : '\n<!-- grafyn-worker: install=unknown -->';
  return {
    title: neutraliseMentions(body.title.trim()),
    body: neutraliseMentions(body.body) + marker,
    labels,
  };
}

export function neutraliseMentions(text) {
  return text.replace(/(^|[^\w`])@([A-Za-z0-9][A-Za-z0-9-]*)/g, '$1@\u200B$2');
}

/** SHA-256 of the install id, hex. The raw id is never stored. */
export async function hashInstallId(installId) {
  if (!installId || typeof installId !== 'string' || installId.length > 100) return null;
  const digest = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(installId));
  return [...new Uint8Array(digest)].map((b) => b.toString(16).padStart(2, '0')).join('');
}

function clientIp(request) {
  return request.headers.get('CF-Connecting-IP') || null;
}

/**
 * Fixed-window daily counters in KV. KV is eventually consistent, so a burst
 * can slip a few reports past the cap; that is acceptable for spam control.
 * Returns null when allowed, or { retryAfter } seconds when over a limit.
 */
export async function checkRateLimit(env, installHash, ip, now = Date.now()) {
  const kv = env.FEEDBACK_RATE;
  if (!kv) {
    console.warn('FEEDBACK_RATE KV binding missing; feedback is not rate-limited');
    return null;
  }
  const day = new Date(now).toISOString().slice(0, 10);
  const retryAfter = Math.max(60, Math.ceil((Date.parse(`${day}T00:00:00Z`) + 86400000 - now) / 1000));

  const buckets = [];
  if (installHash) buckets.push([`rl:install:${installHash}:${day}`, LIMITS.perInstallPerDay]);
  if (ip) buckets.push([`rl:ip:${ip}:${day}`, LIMITS.perIpPerDay]);

  const counts = await Promise.all(buckets.map(([key]) => kv.get(key)));
  for (let i = 0; i < buckets.length; i += 1) {
    if (Number(counts[i] || 0) >= buckets[i][1]) return { retryAfter };
  }
  await Promise.all(
    buckets.map(([key], i) =>
      kv.put(key, String(Number(counts[i] || 0) + 1), { expirationTtl: 2 * 86400 }),
    ),
  );
  return null;
}

async function serveObject(env, key, headers) {
  const object = await env.RELEASES.get(key);

  if (!object) {
    return jsonResponse({ error: 'Not found', key }, 404);
  }

  return new Response(object.body, {
    headers: {
      ...corsHeaders(),
      ...headers,
      'ETag': object.httpEtag,
    },
  });
}

function jsonResponse(data, status = 200, extraHeaders = {}) {
  return new Response(JSON.stringify(data), {
    status,
    headers: {
      'Content-Type': 'application/json',
      ...corsHeaders(),
      ...extraHeaders,
    },
  });
}

function corsHeaders() {
  return {
    'Access-Control-Allow-Origin': '*',
    'Access-Control-Allow-Methods': 'GET, POST, OPTIONS',
    'Access-Control-Allow-Headers': 'Content-Type, X-Feedback-Key, X-Grafyn-Install',
  };
}
