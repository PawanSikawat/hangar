import test from 'node:test';
import assert from 'node:assert/strict';
import { parseBody, renderBlocks, inline, group, loadReleases } from '../src/lib/releases.js';

const body = `Intro line one
and two.

## New

- **Today** (#49). The Overview:
  - what waits on you
  - what runs next
- Plain <b>item</b>

## Upgrading

\`\`\`sh
sqlite3 x ".backup y"
\`\`\`
`;

test('parses sections, nesting and fences', () => {
  const s = parseBody(body);
  assert.deepEqual(s.map((x) => x.title), ['', 'New', 'Upgrading']);
  assert.equal(s[0].blocks[0].text, 'Intro line one and two.');
  assert.equal(s[1].blocks[0].items[0].sub.length, 2);
  assert.equal(s[2].blocks[0].type, 'code');
});

test('escapes html and links issue refs', () => {
  const html = renderBlocks(parseBody(body)[1].blocks);
  assert.match(html, /&lt;b&gt;item&lt;\/b&gt;/);
  assert.match(html, /issues\/49/);
  assert.equal(inline('[x](javascript:alert(1))'), '[x](javascript:alert(1))');
});

test('bare GitHub URLs become short links, markdown links stay intact', () => {
  assert.match(inline('Full Changelog: https://github.com/o/r/commits/v1'), /Full Changelog: <a href="https:\/\/github.com\/o\/r\/commits\/v1"[^>]*>View on GitHub<\/a>/);
  assert.equal((inline('[x](https://github.com/o/r)').match(/<a /g) || []).length, 1);
});

test('group skips drafts and sorts newest first', () => {
  const r = (tag, d, extra = {}) => ({ tag_name: tag, published_at: d, html_url: 'u', body: '', ...extra });
  const g = group([r('v1', '2026-01-01T00:00:00Z'), r('v2', '2026-02-01T00:00:00Z'), r('v3', '2026-03-01T00:00:00Z', { draft: true })]);
  assert.deepEqual(g.map((x) => x.tag), ['v2', 'v1']);
});

const rel = (n) => ({ tag_name: `v0.0.${n}`, name: `v0.0.${n}`, published_at: `2026-01-${String(n).padStart(2, '0')}T00:00:00Z`, html_url: 'https://github.com/o/r', body: '' });
const page = (from, count) => Array.from({ length: count }, (_, i) => rel(from + i));
const json = (data) => ({ ok: true, status: 200, json: async () => data });
const noWait = async () => {};

// Outside a production build (no GITHUB_TOKEN, as on a contributor's machine; CI sets one), and with no real wait.
test('a failed fetch yields an error, not a throw', async () => {
  const before = process.env.GITHUB_TOKEN;
  delete process.env.GITHUB_TOKEN;
  try {
    const out = await loadReleases(async () => ({ ok: false, status: 403 }), noWait);
    assert.equal(out.entries.length, 0);
    assert.match(out.error, /403/);
  } finally {
    if (before !== undefined) process.env.GITHUB_TOKEN = before;
  }
});

test('a production build (GITHUB_TOKEN set) fails instead of publishing an empty changelog', async () => {
  const before = process.env.GITHUB_TOKEN;
  process.env.GITHUB_TOKEN = 'x';
  try {
    await assert.rejects(loadReleases(async () => ({ ok: false, status: 502 }), noWait), /502/);
  } finally {
    if (before === undefined) delete process.env.GITHUB_TOKEN;
    else process.env.GITHUB_TOKEN = before;
  }
});

test('one transient failure is retried before giving up', async () => {
  delete process.env.GITHUB_TOKEN;
  let calls = 0;
  const out = await loadReleases(async () => (++calls === 1 ? { ok: false, status: 502 } : json(page(1, 3))), noWait);
  assert.equal(calls, 2);
  assert.equal(out.error, null);
  assert.equal(out.entries.length, 3);
});

test('pages read before a failure are kept', async () => {
  delete process.env.GITHUB_TOKEN;
  const out = await loadReleases(async (url) => (url.endsWith('page=1') ? json(page(1, 100)) : { ok: false, status: 502 }), noWait);
  assert.equal(out.entries.length, 100);
  assert.match(out.error, /502/);
});
