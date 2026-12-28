import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, readdirSync, existsSync, statSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  scanLines, headingsOf, plainText, slugify, uniqueSlugs, splitDoc, planPages, rewriteLinks, describe,
  sectionList, escapePlaceholders, wrapPage, sidebarLabel, unsupportedHeadings, editUrlFor, demote,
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
  const html = sectionList(BASE, [{ url: 'a/b/', title: 'A <b> & "c"', body: 'Says <b>x</b> & more.' }]);
  assert.match(html, /<a href="\/hangar\/a\/b\/"><b>A &lt;b&gt; &amp; &quot;c&quot;<\/b><span>Says x &amp; more\.<\/span><\/a>/);
});

// ---- the repository's own docs ----

const docsDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../../docs');
test('the repository docs split cleanly: no broken cross-reference, every heading mapped', () => {
  const layout = JSON.parse(readFileSync(path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../src/layout.json'), 'utf8'));
  // Every Markdown file under docs/ (its subfolders too, except assets/ and the site itself) is in the layout.
  const walk = (rel = '') => readdirSync(path.join(docsDir, rel), { withFileTypes: true }).flatMap((e) => {
    const r = rel ? `${rel}/${e.name}` : e.name;
    if (e.isDirectory()) return r === 'assets' || r === 'site' ? [] : walk(r);
    return e.name.endsWith('.md') ? [r] : [];
  });
  assert.deepEqual(walk().sort(), layout.docs.map((d) => d.file).sort(), 'every docs/**/*.md is in src/layout.json');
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

// ---- review fixes ----

const ctx2 = (problems, files = []) => {
  const { anchors, docUrl } = planPages(docs, { 'things.md': DOC, 'small.md': SMALL });
  const repo = new Set(['README.md', 'docs/assets/screens/a.png', ...files]);
  return { file: 'small.md', url: 'small/', base: BASE, anchors, docUrl, exists: (p) => repo.has(p), isDir: () => false, problem: (m) => problems.push(m) };
};

test('G2: an image or link into docs/assets points at the copy on the site, not at GitHub; raw HTML targets too', () => {
  const problems = [];
  const out = rewriteLinks('![x](assets/screens/a.png) [y](assets/screens/a.png)\n<img src="assets/screens/a.png" alt="z"> <a href="../README.md">r</a> <img src="https://e.org/i.png">', ctx2(problems));
  assert.equal(out, '![x](/hangar/assets/screens/a.png) [y](/hangar/assets/screens/a.png)\n<img src="/hangar/assets/screens/a.png" alt="z"> <a href="https://github.com/hangar-ops/hangar/blob/main/README.md">r</a> <img src="https://e.org/i.png">');
  assert.deepEqual(problems, []);
});

test('G3: link titles in single quotes and parentheses are rewritten', () => {
  const out = rewriteLinks("[a](things.md 'x') [b](things.md (x)) [c](things.md \"x\") [d](<things.md> \"x\")", ctx2([]));
  assert.equal(out, "[a](/hangar/things/ 'x') [b](/hangar/things/ (x)) [c](/hangar/things/ \"x\") [d](</hangar/things/> \"x\")");
});

test('G4: a malformed % in a fragment is a problem naming the file, not a crash', () => {
  const problems = [];
  assert.equal(rewriteLinks('[a](things.md#100%) [b](#bad%zz)', ctx2(problems)), '[a](things.md#100%) [b](#bad%zz)');
  assert.equal(problems.length, 2);
  assert.match(problems[0], /^small\.md: .*malformed %/);
});

test('G5: underscores inside a word stay in a heading id (snake_case_name), emphasis underscores go', () => {
  assert.equal(plainText('agents.*.auto_verify and snake_case_name'), 'agents.*.auto_verify and snake_case_name');
  assert.equal(plainText('an _emphasised_ word and __strong__'), 'an emphasised word and strong');
  const md = '# T\n\n## S\n\n### snake_case_name\n\nx\n';
  const { anchors } = planPages([{ file: 't.md', slug: 't', split: true }], { 't.md': md });
  assert.deepEqual(anchors.get('t.md').get('snake_case_name'), { url: 't/s/', id: 'snake_case_name' });
});

test('G6: a placeholder in a heading keeps its word on the page ("Run <id>" is #run-id there) and loses it for GitHub (#run)', () => {
  const md = '# T\n\n## S\n\n### Run <id>\n\nx\n\nSee [it](#run).\n';
  const { anchors, pages } = planPages([{ file: 't.md', slug: 't', split: true }], { 't.md': md });
  assert.deepEqual(anchors.get('t.md').get('run'), { url: 't/s/', id: 'run-id' });
  assert.equal(plainText('Run <id>'), 'Run');
  assert.equal(plainText('Run <id>', { placeholders: true }), 'Run <id>');
  assert.equal(plainText('A `<id>` field and <b>bold</b>'), 'A <id> field and bold');
  assert.equal(pages[1].title, 'S');
});

test('G7: a description keeps placeholders, real tags go', () => {
  assert.equal(describe('Put it in `guidelines/<id>.md` or `agents.<name>.auto_verify`, <b>now</b>.'), 'Put it in guidelines/<id>.md or agents.<name>.auto_verify, now.');
  assert.match(sectionList(BASE, [{ url: 'a/', title: 'A', description: 'In guidelines/<id>.md' }]), /<span>In guidelines\/&lt;id&gt;\.md<\/span>/);
});

test('G8: indented code and multi-line code spans keep their <placeholders>; real block tags are kept', () => {
  const md = 'Prose <id>.\n\n    indented <id> code\n    more <id>\n\nA `span over\ntwo <id> lines` and <id>.\n\n- item\n\n    continued <id> text in the list\n\n<section><figure><video src="a"></video><figcaption>c</figcaption></figure></section> <center>x</center> <iframe></iframe>';
  const out = escapePlaceholders(md);
  assert.match(out, /^Prose &lt;id&gt;\./);
  assert.match(out, /    indented <id> code\n    more <id>/);
  assert.match(out, /`span over\ntwo <id> lines` and &lt;id&gt;\./);
  assert.match(out, /continued &lt;id&gt; text in the list/); // a list item's continuation is prose
  assert.match(out, /<section><figure><video src="a"><\/video><figcaption>c<\/figcaption><\/figure><\/section> <center>x<\/center> <iframe><\/iframe>$/);
});

test('G9: setext headings, indented headings and quoted headings are refused (the docs must not use them)', () => {
  assert.deepEqual(unsupportedHeadings('# T\n\n## ok\n\ntext\n\n```\nTitle\n=====\n  # in code\n```\n', 'a.md'), []);
  assert.match(unsupportedHeadings('Title\n=====\n', 'a.md')[0], /^a\.md:2: a setext heading/);
  assert.match(unsupportedHeadings('para\ntext\n---\n', 'a.md')[0], /a\.md:3: a setext heading/);
  assert.match(unsupportedHeadings('   ## indented\n', 'a.md')[0], /a\.md:1: a heading indented/);
  assert.match(unsupportedHeadings('> ## quoted\n', 'a.md')[0], /a\.md:1: a heading inside a block quote/);
  assert.deepEqual(unsupportedHeadings('| a | b |\n|---|---|\n\n---\n\n- a\n---\n', 'a.md'), []);
});

test('the repository docs use none of those heading forms', () => {
  for (const f of readdirSync(docsDir).filter((n) => n.endsWith('.md'))) {
    assert.deepEqual(unsupportedHeadings(readFileSync(path.join(docsDir, f), 'utf8'), f), []);
  }
});

test('F7: a sidebar label drops the trailing issue number, the page title keeps it', () => {
  assert.equal(sidebarLabel('Moving an automation to another home (#89)'), 'Moving an automation to another home');
  assert.equal(sidebarLabel('Change… (#83)'), 'Change…');
  assert.equal(sidebarLabel('(#5)'), '(#5)');
  assert.equal(sidebarLabel('Alerts'), 'Alerts');
});

// ---- second review ----

test('R1: setext headings whose text starts with `, *, < or a digit are found', () => {
  for (const md of ['`code`\n---\n', '**Title**\n---\n', '2026 notes\n---\n', '<b>x</b>\n===\n', '*Italic*\n---\n']) {
    assert.equal(unsupportedHeadings(md, 'a.md').length, 1, JSON.stringify(md));
  }
});

test('R2: no setext heading after a list item, a table row, a quote, an HTML block, or in front matter', () => {
  for (const md of ['- a\n  b\n---\n', '1. a\n---\n', '| a |\n---\n', '> q\n---\n', '<div>\n---\n', '---\ntitle: x\n---\n\n# T\n', '# T\n\n***\n', 'text\n\n---\n', '```\nx\n```\n---\n']) {
    assert.deepEqual(unsupportedHeadings(md, 'a.md'), [], JSON.stringify(md));
  }
  assert.equal(unsupportedHeadings('para\nstill para\n---\n').length, 1);
});

test('R3: a lone backtick in one list item or table row does not pair with one in the next', () => {
  assert.equal(escapePlaceholders('- press ` to open\n- run <id> then ` to close'), '- press ` to open\n- run &lt;id&gt; then ` to close');
  assert.equal(escapePlaceholders('| ` | <id> |\n| x | ` |'), '| ` | &lt;id&gt; |\n| x | ` |');
  assert.equal(escapePlaceholders('# a ` b\n\nrun <id> `'), '# a ` b\n\nrun &lt;id&gt; `');
  assert.equal(escapePlaceholders('a `span\nover <id> lines` b <id>'), 'a `span\nover <id> lines` b &lt;id&gt;');
});

test('R4: every srcset candidate is rewritten, and a relative one is a problem for check-links', () => {
  const out = rewriteLinks('<picture><source srcset="assets/screens/a.png 1x, assets/screens/a.png 2x" media="(x)"><img src="assets/screens/a.png"></picture>', ctx2([]));
  assert.equal(out, '<picture><source srcset="/hangar/assets/screens/a.png 1x, /hangar/assets/screens/a.png 2x" media="(x)"><img src="/hangar/assets/screens/a.png"></picture>');
});

test('R5: an autolink in a description is the bare URL', () => {
  assert.equal(describe('See <https://example.org/a> and <b>x</b> for <id>.'), 'See https://example.org/a and x for <id>.');
});
