import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, readdirSync, existsSync, statSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  scanLines, headingsOf, plainText, slugify, uniqueSlugs, splitDoc, planPages, rewriteLinks, describe,
  sectionList, escapePlaceholders, wrapPage, editUrlFor, demote,
} from './split.mjs';

const BASE = '/hangar/';
const DOC = `# Writing things

Intro paragraph.

\`\`\`yaml
# a comment, not a heading
## also not a heading
name: x
\`\`\`

## automation.yaml

Body of the first.

### Fields

Field text.

## Alerts (#26)

See [fields](#fields) and [the top](#alerts-26).

### Alerts

Same text as the section above.

## Alerts

A second section with the same title.

### Fields

A second heading with the same text.
`;

// ---- fences, headings, slugs ----

test('headings inside fenced code are not headings', () => {
  const hs = headingsOf(DOC).map((h) => h.text);
  assert.deepEqual(hs, ['Writing things', 'automation.yaml', 'Fields', 'Alerts (#26)', 'Alerts', 'Alerts', 'Fields']);
});

test('fences: longer closing fence, ~~~ fences, indented fences (inside a list item)', () => {
  const md = ['1. step', '', '   ```sh', '   # not a heading', '   ```', '', '````', '```', '# nor this', '````', '~~~', '# nor this', '~~~', '# real'].join('\n');
  assert.deepEqual(headingsOf(md).map((h) => h.text), ['real']);
  assert.equal(scanLines(md).filter((l) => l.inFence).length, 10);
});

test('plainText reads a heading as a reader sees it', () => {
  assert.equal(plainText('`profile.yaml` and [a link](x.md) with **bold**'), 'profile.yaml and a link with bold');
  assert.equal(plainText('Change… (#83)'), 'Change… (#83)');
});

test('slugify: words joined by -, dots and parentheses folded, a trailing issue number dropped', () => {
  assert.equal(slugify('automation.yaml'), 'automation-yaml');
  assert.equal(slugify('Changing an automation with one sentence (#83)'), 'changing-an-automation-with-one-sentence');
  assert.equal(slugify('Why it does (not) run'), 'why-it-does-not-run');
  assert.equal(slugify('What a run may read, and moving a home to `reads: granted`'), 'what-a-run-may-read-and-moving-a-home-to-reads-granted');
  assert.equal(slugify('Change… (#83)'), 'change');
});

test('uniqueSlugs: a repeated title gets -2, -3; "index" is reserved; an empty slug is numbered', () => {
  assert.deepEqual(uniqueSlugs(['Alerts', 'Tags', 'Alerts', 'Alerts (#26)']), ['alerts', 'tags', 'alerts-2', 'alerts-3']);
  assert.deepEqual(uniqueSlugs(['Index', '…']), ['index-2', 'section-2']);
});

// ---- splitting ----

test('splitDoc splits at "## " outside fences: an intro and one piece per section', () => {
  const pieces = splitDoc(DOC, { split: true });
  assert.deepEqual(pieces.map((p) => [p.kind, p.title, p.slug]), [
    ['intro', 'Writing things', ''],
    ['section', 'automation.yaml', 'automation-yaml'],
    ['section', 'Alerts (#26)', 'alerts'],
    ['section', 'Alerts', 'alerts-2'],
  ]);
  assert.match(pieces[0].lines.join('\n'), /Intro paragraph/);
  assert.match(pieces[0].lines.join('\n'), /## also not a heading/); // fenced, so it stays in the intro
  assert.doesNotMatch(pieces[1].lines.join('\n'), /^## /m);
});

test('splitDoc without split keeps the whole body in one piece, title removed', () => {
  const [whole, none] = splitDoc(DOC, { split: false });
  assert.equal(none, undefined);
  assert.equal(whole.kind, 'whole');
  assert.equal(whole.title, 'Writing things');
  assert.match(whole.lines.join('\n'), /## Alerts \(#26\)/);
  assert.doesNotMatch(whole.lines.join('\n'), /^# Writing things/m);
});

test('splitDoc refuses a document without a title', () => {
  assert.throws(() => splitDoc('no title\n\n## x', { split: true }), /no "# " title/);
});

test('demote moves headings below a section title up one level, but never inside code', () => {
  const out = demote(['### A', '#### B', '```', '### C', '```', '## D'], 1);
  assert.deepEqual(out, ['## A', '### B', '```', '### C', '```', '## D']);
});

// ---- the page plan and the anchor map ----

const docs = [
  { file: 'things.md', slug: 'things', split: true },
  { file: 'small.md', slug: 'small', split: false },
];
const SMALL = '# Small\n\nSee [things](things.md).\n\n## Install\n\ntext\n';

test('planPages gives every page a URL, title and body', () => {
  const { pages } = planPages(docs, { 'things.md': DOC, 'small.md': SMALL });
  assert.deepEqual(pages.map((p) => [p.url, p.title]), [
    ['things/', 'Writing things'],
    ['things/automation-yaml/', 'automation.yaml'],
    ['things/alerts/', 'Alerts (#26)'],
    ['things/alerts-2/', 'Alerts'],
    ['small/', 'Small'],
  ]);
  assert.match(pages[1].body, /^## Fields/m); // ### became ##
});

test('anchor map: a heading that moved is found on its new page, with the id that page gives it', () => {
  const { anchors } = planPages(docs, { 'things.md': DOC, 'small.md': SMALL });
  const m = anchors.get('things.md');
  // GitHub drops the dot: "automation.yaml" is #automationyaml; the page's own heading is its title, so the page top.
  assert.deepEqual(m.get('automationyaml'), { url: 'things/automation-yaml/', id: '' });
  assert.deepEqual(m.get('writing-things'), { url: 'things/', id: '' });
});

test('a heading with the same text twice: the second source id (-1) maps to the second page, with that page\'s own id', () => {
  const { anchors } = planPages(docs, { 'things.md': DOC, 'small.md': SMALL });
  const m = anchors.get('things.md');
  // Whole-document ids, GitHub's rule: fields, alerts-26, alerts, alerts-1, fields-1
  assert.deepEqual(m.get('fields'), { url: 'things/automation-yaml/', id: 'fields' });
  assert.deepEqual(m.get('fields-1'), { url: 'things/alerts-2/', id: 'fields' }); // alone on its page, so it is "fields" again
  assert.deepEqual(m.get('alerts-26'), { url: 'things/alerts/', id: '' }); // the section's own heading: the page top
  assert.deepEqual(m.get('alerts'), { url: 'things/alerts/', id: 'alerts' }); // the ### Alerts inside "Alerts (#26)"
  assert.deepEqual(m.get('alerts-1'), { url: 'things/alerts-2/', id: '' }); // the second "## Alerts" is its page's title
});

test('two equal headings inside one page keep GitHub\'s numbering', () => {
  const md = '# T\n\n## S\n\n### Same\n\na\n\n### Same\n\nb\n';
  const { anchors } = planPages([{ file: 't.md', slug: 't', split: true }], { 't.md': md });
  const m = anchors.get('t.md');
  assert.deepEqual(m.get('same'), { url: 't/s/', id: 'same' });
  assert.deepEqual(m.get('same-1'), { url: 't/s/', id: 'same-1' });
});

// ---- links ----

function ctxFor(file, url, problems, extra = {}) {
  const { anchors, docUrl } = planPages(docs, { 'things.md': DOC, 'small.md': SMALL });
  const repo = new Set(['README.md', 'AGENTS.md', 'crates/core', 'crates/core/src/lib.rs']);
  return {
    file, url, base: BASE, anchors, docUrl,
    exists: (p) => repo.has(p), isDir: (p) => p === 'crates/core',
    problem: (m) => problems.push(m), ...extra,
  };
}

test('an in-page #anchor that moved to another page links to that page', () => {
  const problems = [];
  const out = rewriteLinks('See [fields](#fields) and [top](#alerts-26).', ctxFor('things.md', 'things/alerts/', problems));
  assert.equal(out, 'See [fields](/hangar/things/automation-yaml/#fields) and [top](#_top).');
  assert.deepEqual(problems, []);
});

test('an in-page #anchor on the same page stays an in-page anchor', () => {
  const out = rewriteLinks('[x](#fields-1)', ctxFor('things.md', 'things/alerts-2/', []));
  assert.equal(out, '[x](#fields)');
});

test('a link to another document: its landing page, or the page holding the anchor', () => {
  const problems = [];
  const c = ctxFor('small.md', 'small/', problems);
  assert.equal(rewriteLinks('[a](things.md) [b](things.md#fields-1) [c](things.md#alerts-26)', c),
    '[a](/hangar/things/) [b](/hangar/things/alerts-2/#fields) [c](/hangar/things/alerts/)');
  assert.deepEqual(problems, []);
});

test('links to repository files go to GitHub (blob, or tree for a folder); anchors are kept', () => {
  const problems = [];
  const c = ctxFor('small.md', 'small/', problems);
  assert.equal(rewriteLinks('[r](../README.md) [a](../AGENTS.md#primary-goal) [d](../crates/core)', c),
    '[r](https://github.com/hangar-ops/hangar/blob/main/README.md) [a](https://github.com/hangar-ops/hangar/blob/main/AGENTS.md#primary-goal) [d](https://github.com/hangar-ops/hangar/tree/main/crates/core)');
  assert.deepEqual(problems, []);
});

test('a missing anchor or path is reported and left usable', () => {
  const problems = [];
  const c = ctxFor('small.md', 'small/', problems);
  assert.equal(rewriteLinks('[a](things.md#nope) [b](../nothing.md) [c](#nope)', c), '[a](/hangar/things/) [b](../nothing.md) [c](#nope)');
  assert.equal(problems.length, 3);
  assert.match(problems[0], /things\.md#nope matches no heading in things\.md/);
  assert.match(problems[1], /not a path in the repository/);
  assert.match(problems[2], /#nope matches no heading in the file/);
});

test('external links, mail links, code spans and fenced code are never rewritten', () => {
  const problems = [];
  const c = ctxFor('small.md', 'small/', problems);
  const md = ['[e](https://example.org/a.md#x) [m](mailto:a@b.c) `[c](things.md#fields)`', '```', '[f](things.md#fields)', '```'].join('\n');
  assert.equal(rewriteLinks(md, c), md);
  assert.deepEqual(problems, []);
});

test('reference-style definitions and link titles are rewritten too', () => {
  const c = ctxFor('small.md', 'small/', []);
  assert.equal(rewriteLinks('[label]: things.md#fields-1\n[t](things.md "title")', c), '[label]: /hangar/things/alerts-2/#fields\n[t](/hangar/things/ "title")');
});

// ---- page frontmatter ----

test('every generated page carries an edit link to its source file', () => {
  assert.equal(editUrlFor('definitions.md'), 'https://github.com/hangar-ops/hangar/edit/main/docs/definitions.md');
  const page = wrapPage({ title: 'T "q"', description: 'D', editUrl: editUrlFor('x.md'), lastUpdated: '2026-12-28T10:00:00+00:00' }, '\n\nBody\n');
  assert.match(page, /^---\ntitle: "T \\"q\\""\ndescription: "D"\neditUrl: "https:\/\/github.com\/hangar-ops\/hangar\/edit\/main\/docs\/x\.md"\nlastUpdated: 2026-12-28T10:00:00\+00:00\n---\n\nBody\n$/);
  assert.match(wrapPage({ title: 'T', editUrl: 'u', lastUpdated: null }, 'b'), /lastUpdated: false/);
});

test('describe takes the first plain paragraph, never fenced code, and stops before a list', () => {
  assert.equal(describe('```yaml\n\nkey: value\n```\n\nThe **first** `real` [paragraph](x.md).\n\nSecond.'), 'The first real paragraph.');
  assert.equal(describe('Lead in:\n- one\n- two'), 'Lead in:');
  assert.equal(describe('- only a list'), '');
});

test('a <placeholder> in prose is escaped so it stays visible; real HTML tags and code are untouched', () => {
  const md = 'Run <id> less often, <b>now</b>, `<id>` and <kbd>a</kbd>.\n```\n<id>\n```';
  assert.equal(escapePlaceholders(md), 'Run &lt;id&gt; less often, <b>now</b>, `<id>` and <kbd>a</kbd>.\n```\n<id>\n```');
});

test('sectionList links every section and escapes titles and descriptions', () => {
  const html = sectionList(BASE, [{ url: 'a/b/', title: 'A <b> & "c"', body: 'Says <x> & more.' }]);
  assert.match(html, /<a href="\/hangar\/a\/b\/"><b>A &lt;b&gt; &amp; &quot;c&quot;<\/b><span>Says &amp; more\.<\/span><\/a>/);
});

// ---- the repository's own docs ----

const docsDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../../docs');
test('the repository docs split cleanly: no broken cross-reference, every heading mapped', () => {
  const layout = JSON.parse(readFileSync(path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../src/layout.json'), 'utf8'));
  const names = readdirSync(docsDir).filter((f) => f.endsWith('.md'));
  assert.deepEqual(names.sort(), layout.docs.map((d) => d.file).sort(), 'every docs/*.md is in src/layout.json');
  const texts = Object.fromEntries(layout.docs.map((d) => [d.file, readFileSync(path.join(docsDir, d.file), 'utf8')]));
  const { pages, anchors, docUrl } = planPages(layout.docs, texts);
  const root = path.resolve(docsDir, '..');
  const problems = [];
  for (const p of pages) {
    rewriteLinks(p.body, { file: p.file, url: p.url, base: BASE, anchors, docUrl, exists: (x) => existsSync(path.join(root, x)), isDir: (x) => statSync(path.join(root, x)).isDirectory(), problem: (m) => problems.push(m) });
  }
  assert.deepEqual(problems, []);
  for (const d of layout.docs) {
    const all = headingsOf(texts[d.file]);
    assert.equal(anchors.get(d.file).size, all.length, `${d.file}: every heading has an anchor entry`);
  }
  const urls = pages.map((p) => p.url);
  assert.equal(new Set(urls).size, urls.length, 'page URLs are unique');
});
