// Generates the docs site's pages from the repository's docs/*.md (the single source of truth: `hangar docs`
// embeds docs/definitions.md in the binary). Writes src/content/docs/** (except the hand-written index.md and
// 404.md), src/topics.generated.json, and copies docs/assets into public/assets. Nothing it writes is committed.
//   node scripts/generate.mjs        (also run by `npm run build` and `npm run dev`)
import { readFileSync, writeFileSync, mkdirSync, rmSync, readdirSync, existsSync, statSync, copyFileSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { planPages, rewriteLinks, escapePlaceholders, describe, sectionList, wrapPage, editUrlFor } from './split.mjs';

const site = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const repo = path.resolve(site, '../..');
const BASE = '/hangar/';
const HAND_WRITTEN = new Set(['index.md', '404.md']);

/** The date of the last commit that touched a source file, or null (no history, e.g. a shallow clone). */
function lastCommitDate(file) {
  try {
    const out = execFileSync('git', ['log', '-1', '--format=%cI', '--', `docs/${file}`], { cwd: repo, encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }).trim();
    return out || null;
  } catch {
    return null;
  }
}

export function generate({ quiet = false } = {}) {
  const layout = JSON.parse(readFileSync(path.join(site, 'src/layout.json'), 'utf8'));
  const texts = Object.fromEntries(layout.docs.map((d) => [d.file, readFileSync(path.join(repo, 'docs', d.file), 'utf8')]));
  const { pages, anchors, docUrl } = planPages(layout.docs, texts);
  const problems = [];
  const ctx = (page) => ({
    file: page.file, url: page.url, base: BASE, anchors, docUrl,
    exists: (p) => existsSync(path.join(repo, p)),
    isDir: (p) => statSync(path.join(repo, p)).isDirectory(),
    problem: (m) => problems.push(m),
  });

  // Start clean: every generated page is rebuilt from docs/.
  const out = path.join(site, 'src/content/docs');
  mkdirSync(out, { recursive: true });
  for (const f of readdirSync(out)) if (!HAND_WRITTEN.has(f)) rmSync(path.join(out, f), { recursive: true, force: true });

  const dates = new Map();
  const rewritten = pages.map((p) => {
    const linked = rewriteLinks(p.body, ctx(p));
    return { ...p, description: describe(linked), body: escapePlaceholders(linked) };
  });
  const byDoc = new Map();
  for (const p of rewritten) byDoc.set(p.file, [...(byDoc.get(p.file) || []), p]);
  for (const p of rewritten) {
    let body = p.body;
    if (p.kind === 'intro') body += sectionList(BASE, byDoc.get(p.file).filter((s) => s.kind === 'section'));
    if (!dates.has(p.file)) dates.set(p.file, lastCommitDate(p.file));
    const dest = path.join(out, p.url.replace(/\/$/, '') + (p.kind === 'whole' ? '.md' : p.kind === 'intro' ? '/index.md' : '.md'));
    mkdirSync(path.dirname(dest), { recursive: true });
    writeFileSync(dest, wrapPage({ title: p.title, description: p.description, editUrl: editUrlFor(p.file), lastUpdated: dates.get(p.file) }, body));
  }

  // The sidebar: the layout's groups, with each source expanded to its pages.
  const itemsOf = (file) => byDoc.get(file).map((p) => ({ label: p.kind === 'intro' ? 'Overview' : p.title, slug: p.url.replace(/\/$/, '') }));
  const topics = layout.topics.map((t) => ({
    label: t.label,
    link: t.link,
    icon: t.icon,
    items: t.groups.map((g) => ({
      label: g.label,
      items: g.items.flatMap((i) => (i.source ? itemsOf(i.source) : [i])),
    })),
  }));
  writeFileSync(path.join(site, 'src/topics.generated.json'), JSON.stringify(topics, null, 2) + '\n');

  // Images shared with the repository's docs.
  const assets = path.join(site, 'public/assets');
  rmSync(path.join(assets, 'screens'), { recursive: true, force: true });
  mkdirSync(path.join(assets, 'screens'), { recursive: true });
  for (const f of readdirSync(path.join(repo, 'docs/assets/screens'))) copyFileSync(path.join(repo, 'docs/assets/screens', f), path.join(assets, 'screens', f));
  copyFileSync(path.join(repo, 'docs/assets/social-preview.png'), path.join(assets, 'social-preview.png'));

  if (!quiet) {
    console.log(`generate: ${rewritten.length} pages from ${layout.docs.length} files`);
    for (const m of problems) console.warn(`generate: warning: ${m}`);
  }
  return { pages: rewritten, problems };
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) generate();
