// Fails when a built page links to a missing page, #anchor or asset inside the site, or to a missing path in this
// repository on GitHub, and when a generated page is missing from the sidebar.
import { readFileSync, readdirSync, statSync, existsSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const site = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const dist = path.join(site, 'dist');
const BASE = '/hangar/';
const REPO = path.resolve(site, '../..');
const GH = /^https:\/\/github\.com\/hangar-ops\/hangar\/(?:blob|tree)\/main\/([^#?]+)/;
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
  for (const [, src] of main.matchAll(/<img [^>]*src="([^"]+)"/g)) {
    if (src.startsWith(BASE) && !existsSync(path.join(dist, src.slice(BASE.length)))) problems.push(`${from}: ${src} (no such image)`);
  }
  for (const [, href] of main.matchAll(/<a [^>]*href="([^"]+)"/g)) {
    const gh = href.match(GH);
    if (gh) { if (!existsSync(path.join(REPO, decodeURIComponent(gh[1])))) problems.push(`${from}: ${href} (no such path in the repo)`); continue; }
    if (!href.startsWith(BASE) && !href.startsWith('#')) continue;
    const [p, hash] = href.split('#');
    const target = p ? path.join(dist, p.slice(BASE.length), p.endsWith('/') ? 'index.html' : '') : page;
    if (p && !p.endsWith('/') && !existsSync(path.join(dist, p.slice(BASE.length)))) { problems.push(`${from}: ${href} (no such file)`); continue; }
    if (p && p.endsWith('/') && !existsSync(target)) { problems.push(`${from}: ${href} (no such page)`); continue; }
    if (hash && target.endsWith('index.html') && !idsOf(target).has(decodeURIComponent(hash))) problems.push(`${from}: ${href} (no such anchor)`);
  }
}

// Every page in src/content/docs must be reachable from a sidebar (the 404 page is the only exception).
const topics = JSON.parse(readFileSync(path.join(site, 'src/topics.generated.json'), 'utf8'));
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

if (problems.length) { problems.forEach((p) => console.error(p)); console.error(`check-links: ${problems.length} problem(s)`); process.exit(1); }
console.log(`check-links: ${pages.length} pages, every internal link, anchor, image and repo link resolves, every page is in a sidebar`);
