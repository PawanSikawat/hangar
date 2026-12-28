// Fails when a built page links to a missing page, #anchor or asset inside the site, or to a missing path in this
// repository on GitHub; when a link is left unresolved (a relative href or src, which the generator should have
// rewritten); and when a page is in no sidebar.
//   node scripts/check-links.mjs
import { readFileSync, readdirSync, statSync, existsSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const BASE = '/hangar/';
const GH = /^https:\/\/github\.com\/hangar-ops\/hangar\/(?:blob|tree)\/main\/([^#?]+)/;

/** What kind of target an href or src is: a scheme ('external'), '#...' ('anchor'), '/hangar/...' ('site'), another '/...' ('root') or relative. */
export function kindOf(href) {
  if (/^[a-z][a-z0-9+.-]*:/i.test(href) || href.startsWith('//')) return 'external';
  if (href.startsWith('#')) return 'anchor';
  if (href.startsWith(BASE)) return 'site';
  if (href.startsWith('/')) return 'root';
  return 'relative';
}

/** Every problem in a built site. dist: the build; repo: the repository root; site: docs/site. */
export function findProblems({ dist, repo, site }) {
  const pages = [];
  (function walk(d) { for (const f of readdirSync(d)) { const p = path.join(d, f); if (statSync(p).isDirectory()) walk(p); else if (f === 'index.html') pages.push(p); } })(dist);
  const ids = new Map();
  const idsOf = (file) => {
    if (!ids.has(file)) ids.set(file, new Set([...readFileSync(file, 'utf8').matchAll(/\sid="([^"]+)"/g)].map((m) => m[1])));
    return ids.get(file);
  };
  const problems = [];
  for (const page of pages) {
    const html = readFileSync(page, 'utf8');
    const main = html.slice(html.indexOf('<main'), html.lastIndexOf('</main>'));
    const from = '/' + path.relative(dist, path.dirname(page));
    for (const [, src] of main.matchAll(/<(?:img|source|video|audio)\s[^>]*src="([^"]+)"/g)) {
      const kind = kindOf(src);
      if (kind === 'relative' || kind === 'root') problems.push(`${from}: ${src} (an unresolved ${kind} src)`);
      else if (kind === 'site' && !existsSync(path.join(dist, src.slice(BASE.length)))) problems.push(`${from}: ${src} (no such image)`);
    }
    for (const [, set] of main.matchAll(/\ssrcset="([^"]+)"/g)) {
      for (const cand of set.split(',')) {
        const u = cand.trim().split(/\s+/)[0];
        const kind = kindOf(u);
        if (kind === 'relative' || kind === 'root') problems.push(`${from}: ${u} (an unresolved ${kind} srcset)`);
        else if (kind === 'site' && !existsSync(path.join(dist, u.slice(BASE.length)))) problems.push(`${from}: ${u} (no such image)`);
      }
    }
    for (const [, href] of main.matchAll(/<a\s[^>]*href="([^"]+)"/g)) {
      const gh = href.match(GH);
      if (gh) { if (!existsSync(path.join(repo, decodeURIComponent(gh[1])))) problems.push(`${from}: ${href} (no such path in the repo)`); continue; }
      const kind = kindOf(href);
      if (kind === 'external') continue;
      if (kind === 'relative' || kind === 'root') { problems.push(`${from}: ${href} (an unresolved ${kind} link; write a site or GitHub URL, or a docs link the generator can rewrite)`); continue; }
      const [p, hash] = href.split('#');
      const target = p ? path.join(dist, p.slice(BASE.length), p.endsWith('/') ? 'index.html' : '') : page;
      if (p && !p.endsWith('/') && !existsSync(path.join(dist, p.slice(BASE.length)))) { problems.push(`${from}: ${href} (no such file)`); continue; }
      if (p && p.endsWith('/') && !existsSync(target)) { problems.push(`${from}: ${href} (no such page)`); continue; }
      let frag = hash;
      try { frag = hash === undefined ? hash : decodeURIComponent(hash); } catch { problems.push(`${from}: ${href} (malformed % in the #anchor)`); continue; }
      if (frag && target.endsWith('index.html') && !idsOf(target).has(frag)) problems.push(`${from}: ${href} (no such anchor)`);
    }
  }

  // Every page in src/content/docs must be reachable from a sidebar (the 404 page is the only exception).
  const topicsFile = path.join(site, 'src/topics.generated.json');
  if (existsSync(topicsFile)) {
    const topics = JSON.parse(readFileSync(topicsFile, 'utf8'));
    const inSidebar = new Set();
    (function collect(items) { for (const i of items) { if (i.slug !== undefined) inSidebar.add(i.slug); if (i.items) collect(i.items); } })(topics.flatMap((t) => t.items));
    const content = path.join(site, 'src/content/docs');
    (function walk(d) {
      for (const f of readdirSync(d)) {
        const p = path.join(d, f);
        if (statSync(p).isDirectory()) { walk(p); continue; }
        if (!f.endsWith('.md') || f === '404.md') continue;
        const slug = path.relative(content, p).replace(/\.md$/, '').replace(/(^|\/)index$/, '');
        if (!inSidebar.has(slug)) problems.push(`/${slug}: not in any sidebar`);
      }
    })(content);
  }
  return { problems, pages: pages.length };
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const site = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
  const { problems, pages } = findProblems({ dist: path.join(site, 'dist'), repo: path.resolve(site, '../..'), site });
  if (problems.length) { problems.forEach((p) => console.error(p)); console.error(`check-links: ${problems.length} problem(s)`); process.exit(1); }
  console.log(`check-links: ${pages} pages, every internal link, anchor, image and repo link resolves, none is left relative, every page is in a sidebar`);
}
