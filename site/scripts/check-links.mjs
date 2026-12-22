// Crawls dist/ and checks that every href, src and srcset points at a file that exists,
// and that no root-relative path ignores the base.
// Usage (after the build): BASE_PATH=/hangar/dev/ node scripts/check-links.mjs
import { readdirSync, readFileSync, existsSync, statSync } from 'node:fs';
import { join } from 'node:path';

const base = (process.env.BASE_PATH || '/hangar/').replace(/\/?$/, '/');
const origin = 'https://pawansikawat.github.io';
const dist = new URL('../dist/', import.meta.url).pathname;
const walk = (d) => readdirSync(d).flatMap((f) => (statSync(join(d, f)).isDirectory() ? walk(join(d, f)) : [join(d, f)]));
const bad = [];
let checked = 0;

function resolves(path) {
  const p = join(dist, path);
  return (existsSync(p) && statSync(p).isFile()) || existsSync(`${p}.html`) || existsSync(join(p, 'index.html'));
}
function check(from, ref, at = `${origin}${base}`) {
  ref = ref.trim();
  if (!ref || /^(mailto:|tel:|data:|javascript:|#)/.test(ref)) return;
  let url;
  try { url = new URL(ref, at); } catch { bad.push(`${from}: unparseable ${ref}`); return; }
  if (url.origin !== origin) return; // external
  checked++;
  if (!url.pathname.startsWith(base)) { bad.push(`${from}: ${ref} is outside the base ${base}`); return; }
  if (!resolves(decodeURIComponent(url.pathname.slice(base.length)))) bad.push(`${from}: ${ref} does not exist`);
}
for (const f of walk(dist)) {
  const rel = f.slice(dist.length);
  const text = readFileSync(f, 'utf8');
  if (f.endsWith('.html')) {
    const page = `${origin}${base}${rel.replace(/(^|\/)index\.html$/, '$1').replace(/\.html$/, '')}`;
    for (const m of text.matchAll(/\s(?:href|src)="([^"]*)"/g)) check(rel, m[1], page);
    // Image and URL metas (og:image, twitter:image, og:url) are absolute URLs on the site.
    for (const m of text.matchAll(/<meta\s+(?:property|name)="(?:og:image|og:url|twitter:image)"\s+content="([^"]*)"/g)) check(rel, m[1], page);
    for (const m of text.matchAll(/url\(["']?([^)"']+)["']?\)/g)) check(rel, m[1], page);
    for (const m of text.matchAll(/\ssrcset="([^"]*)"/g)) m[1].split(',').forEach((s) => check(rel, s.trim().split(/\s+/)[0], page));
    for (const m of text.matchAll(/\s(?:href|src)="(\/[^"]*)"/g)) if (!m[1].startsWith(base)) bad.push(`${rel}: root path ${m[1]} ignores the base`);
  } else if (f.endsWith('.css')) {
    const at = `${origin}${base}${rel}`;
    for (const m of text.matchAll(/url\(["']?([^)"']+)["']?\)/g)) check(rel, m[1], at);
  } else if (f.endsWith('.webmanifest')) {
    const j = JSON.parse(text);
    check(rel, j.start_url);
    (j.icons || []).forEach((i) => check(rel, i.src));
  }
}
if (bad.length) { console.error([...new Set(bad)].join('\n')); process.exit(1); }
console.log(`links ok: ${checked} references under ${base}`);
