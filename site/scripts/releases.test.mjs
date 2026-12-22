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

test('a failed fetch yields an error, not a throw', async () => {
  const out = await loadReleases(async () => ({ ok: false, status: 403 }));
  assert.equal(out.entries.length, 0);
  assert.match(out.error, /403/);
});
