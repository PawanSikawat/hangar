// Tests for the parts that touch files: generate (fails on a doc problem), check-links, the Markdown copies.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync, existsSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { generate } from './generate.mjs';
import { findProblems, kindOf } from './check-links.mjs';
import { absolutize } from './mdcopy.mjs';

const scratch = () => mkdtempSync(path.join(tmpdir(), 'hangar-docs-test-'));
const write = (file, text) => { mkdirSync(path.dirname(file), { recursive: true }); writeFileSync(file, text); };

function fixture(docs) {
  const root = scratch();
  const site = path.join(root, 'docs/site');
  write(path.join(site, 'src/layout.json'), JSON.stringify({
    docs: Object.keys(docs).map((file) => ({ file, slug: file.replace(/\.md$/, ''), split: false })),
    topics: [{ id: 't', label: 'T', icon: 'open-book', link: '/', groups: [{ label: 'G', items: Object.keys(docs).map((source) => ({ source })) }] }],
  }));
  for (const [f, t] of Object.entries(docs)) write(path.join(root, 'docs', f), t);
  write(path.join(root, 'docs/assets/screens/a.png'), 'png');
  write(path.join(root, 'docs/assets/social-preview.png'), 'png');
  return { root, site };
}

test('G1: generate fails on a broken link, and names it', () => {
  const { root, site } = fixture({ 'a.md': '# A\n\nSee [b](b.md#nope) and [c](missing.md).\n', 'b.md': '# B\n\n## X\n' });
  try {
    assert.throws(() => generate({ quiet: true, site, repo: root }), (e) => /2 problem\(s\)/.test(e.message) && /b\.md#nope/.test(e.message) && /missing\.md/.test(e.message));
  } finally { rmSync(root, { recursive: true, force: true }); }
});

test('G1: generate fails on a heading form it cannot number like GitHub', () => {
  const { root, site } = fixture({ 'a.md': '# A\n\nTitle\n=====\n' });
  try {
    assert.throws(() => generate({ quiet: true, site, repo: root }), /setext/);
  } finally { rmSync(root, { recursive: true, force: true }); }
});

test('generate on clean docs writes pages, sidebar and the copied assets', () => {
  const { root, site } = fixture({ 'a.md': '# A\n\nSee [b](b.md) ![i](assets/screens/a.png).\n', 'b.md': '# B\n\ntext\n' });
  try {
    generate({ quiet: true, site, repo: root });
    assert.match(readFileSync(path.join(site, 'src/content/docs/a.md'), 'utf8'), /\[b\]\(\/hangar\/b\/\) !\[i\]\(\/hangar\/assets\/screens\/a\.png\)/);
    assert.ok(existsSync(path.join(site, 'public/assets/screens/a.png')));
    assert.deepEqual(JSON.parse(readFileSync(path.join(site, 'src/topics.generated.json'), 'utf8'))[0].items[0].items.map((i) => i.slug), ['a', 'b']);
  } finally { rmSync(root, { recursive: true, force: true }); }
});

test('G1: check-links fails on a relative or root-relative href or src, and keeps the other checks', () => {
  const root = scratch();
  const dist = path.join(root, 'docs/site/dist');
  const page = (body) => `<html><body><main>${body}</main></body></html>`;
  write(path.join(dist, 'index.html'), page('<a href="/hangar/x/">ok</a> <a href="/hangar/x/#id">ok</a> <a href="https://e.org/">e</a> <h1 id="_top">t</h1> <a href="#_top">t</a>'));
  write(path.join(dist, 'x/index.html'), page('<h2 id="id">x</h2> <a href="b.md">rel</a> <a href="../README.md">rel2</a> <a href="/other/">root</a> <img src="a.png"> <picture><source srcset="/hangar/assets/none.png 1x, b.png 2x"></picture> <img src="/hangar/assets/none.png"> <a href="/hangar/x/#gone">g</a> <a href="/hangar/x/#100%zz">m</a> <a href="https://github.com/hangar-ops/hangar/blob/main/nope.md">gh</a>'));
  try {
    const { problems } = findProblems({ dist, repo: root, site: path.join(root, 'docs/site') });
    const text = problems.join('\n');
    for (const want of ['b.md (an unresolved relative link', '../README.md (an unresolved relative link', '/other/ (an unresolved root link', 'a.png (an unresolved relative src', 'b.png (an unresolved relative srcset', 'none.png (no such image', '#gone (no such anchor', 'malformed % in the #anchor', 'nope.md (no such path in the repo']) assert.match(text, new RegExp(want.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')));
    assert.equal(problems.length, 10, text);
  } finally { rmSync(root, { recursive: true, force: true }); }
});

test('kindOf classifies a target', () => {
  assert.deepEqual(['https://a.b', 'mailto:x@y.z', '//cdn.x/y', '#a', '/hangar/x/', '/x', 'x.md', '../x'].map(kindOf), ['external', 'external', 'external', 'anchor', 'site', 'root', 'relative', 'relative']);
});

test('G10: in a Markdown copy #_top is the page URL and fenced code keeps its /hangar/ links', () => {
  const out = absolutize('[up](#_top) [x](/hangar/a/) <a href="/hangar/b/">b</a>\n```md\n[x](/hangar/a/)\n[t](#_top)\n```\n', 'definitions/alerts');
  assert.equal(out, '[up](https://hangar-ops.github.io/hangar/definitions/alerts/) [x](https://hangar-ops.github.io/hangar/a/) <a href="https://hangar-ops.github.io/hangar/b/">b</a>\n```md\n[x](/hangar/a/)\n[t](#_top)\n```\n');
  assert.match(absolutize('[up](#_top)', ''), /\(https:\/\/hangar-ops\.github\.io\/hangar\/\)/);
});
