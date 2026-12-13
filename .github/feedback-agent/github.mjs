// Minimal GitHub REST helper for the feedback agent scripts.
const API = 'https://api.github.com';

export function client({ token = process.env.GITHUB_TOKEN, repo = process.env.GITHUB_REPOSITORY } = {}) {
  if (!token) throw new Error('GITHUB_TOKEN is not set');
  if (!repo) throw new Error('GITHUB_REPOSITORY is not set');

  async function call(method, path, body) {
    const res = await fetch(`${API}${path.replace('{repo}', repo)}`, {
      method,
      headers: {
        Authorization: `Bearer ${token}`,
        Accept: 'application/vnd.github+json',
        'X-GitHub-Api-Version': '2022-11-28',
        'User-Agent': 'grafyn-feedback-agent',
        ...(body ? { 'Content-Type': 'application/json' } : {}),
      },
      body: body ? JSON.stringify(body) : undefined,
    });
    const text = await res.text();
    const data = text ? JSON.parse(text) : null;
    if (!res.ok) {
      const err = new Error(`${method} ${path} → ${res.status}: ${data?.message ?? text}`);
      err.status = res.status;
      throw err;
    }
    return data;
  }

  /** Page with explicit page numbers; --paginate style link-following is not needed. */
  async function list(path, maxPages = 10) {
    const out = [];
    for (let page = 1; page <= maxPages; page += 1) {
      const sep = path.includes('?') ? '&' : '?';
      const batch = await call('GET', `${path}${sep}per_page=100&page=${page}`);
      out.push(...batch);
      if (batch.length < 100) break;
    }
    return out;
  }

  return { call, list, repo };
}
