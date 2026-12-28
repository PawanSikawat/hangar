// After `astro build`: a Markdown copy of every page (for "Copy page as Markdown") and sitemap.xml.
import { readFileSync, writeFileSync, mkdirSync, readdirSync, statSync, copyFileSync, existsSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const site = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const dist = path.join(site, 'dist');
const content = path.join(site, 'src/content/docs');
const ORIGIN = 'https://hangar-ops.github.io';

let pages = 0;
(function walk(dir) {
  for (const f of readdirSync(dir)) {
    const p = path.join(dir, f);
    if (statSync(p).isDirectory()) { walk(p); continue; }
    if (!/\.mdx?$/.test(f) || f === '404.md') continue;
    const rel = path.relative(content, p).replace(/\.mdx?$/, '').replace(/(^|\/)index$/, '');
    const md = readFileSync(p, 'utf8');
    const title = (md.match(/^title: (".*"|.*)$/m) || [])[1];
    const body = md
      .replace(/^---\n[\s\S]*?\n---\n/, '')
      // Pasted elsewhere, a site-relative link would lead nowhere.
      .replace(/\]\(\/hangar\//g, `](${ORIGIN}/hangar/`)
      .replace(/(href|src)="\/hangar\//g, `$1="${ORIGIN}/hangar/`);
    const dest = path.join(dist, (rel || 'index') + '.md');
    mkdirSync(path.dirname(dest), { recursive: true });
    writeFileSync(dest, `# ${title ? (title.startsWith('"') ? JSON.parse(title) : title) : rel}\n\n${body.replace(/^\s+/, '')}`);
    pages++;
  }
})(content);

if (existsSync(path.join(dist, 'sitemap-index.xml'))) copyFileSync(path.join(dist, 'sitemap-index.xml'), path.join(dist, 'sitemap.xml'));
console.log(`postbuild: ${pages} Markdown copies, sitemap.xml`);
