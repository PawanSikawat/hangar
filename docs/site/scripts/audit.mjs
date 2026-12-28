// The spacing audit (needs headless Chrome, so it is not part of `npm run check` or CI): after a layout change,
// run `npm run build && npm run audit`. It serves dist/ under /hangar/, opens every page at 1440 and 390 px and
// reports a word broken mid-word in a table cell, a gap under 12 px between neighbouring blocks, sideways overflow on phones, a table cell whose content
// crosses its edge, and any element outside a scroll box that crosses the text column.
//   node scripts/audit.mjs [--shots DIR]     (CHROME=/path/to/chrome to use another browser)
import { createServer } from 'node:http';
import { readFileSync, readdirSync, statSync, existsSync, mkdirSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { launch } from '../../../scripts/lib/browser.mjs';

const dist = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../dist');
const shots = process.argv.includes('--shots') ? process.argv[process.argv.indexOf('--shots') + 1] : '';
const TYPES = { '.html': 'text/html', '.css': 'text/css', '.js': 'text/javascript', '.svg': 'image/svg+xml', '.png': 'image/png', '.woff2': 'font/woff2', '.json': 'application/json' };
const server = createServer((req, res) => {
  let p = decodeURIComponent(new URL(req.url, 'http://x').pathname).replace(/^\/hangar\//, '');
  let file = path.join(dist, p);
  if (existsSync(file) && statSync(file).isDirectory()) file = path.join(file, 'index.html');
  if (!existsSync(file)) { res.writeHead(404); res.end('missing'); return; }
  res.writeHead(200, { 'content-type': TYPES[path.extname(file)] || 'application/octet-stream' });
  res.end(readFileSync(file));
});
await new Promise((r) => server.listen(0, '127.0.0.1', r));
const origin = `http://127.0.0.1:${server.address().port}/hangar/`;

const pages = [];
(function walk(d) { for (const f of readdirSync(d)) { const p = path.join(d, f); if (statSync(p).isDirectory()) walk(p); else if (f === 'index.html') pages.push('/' + path.relative(dist, path.dirname(p)).replace(/\\/g, '/')); } })(dist);

// Runs in the page: returns a list of findings.
const CHECK = `(() => {
  const out = [];
  const col = document.querySelector('.sl-markdown-content');
  if (!col) return out;
  const c = col.getBoundingClientRect();
  const kids = [...col.children].filter((e) => e.getBoundingClientRect().height > 0);
  for (let i = 1; i < kids.length; i++) {
    const gap = kids[i].getBoundingClientRect().top - kids[i - 1].getBoundingClientRect().bottom;
    if (gap < 11.5) out.push('gap ' + gap.toFixed(1) + 'px before <' + kids[i].tagName.toLowerCase() + '> "' + kids[i].textContent.trim().slice(0, 40) + '"');
  }
  if (document.documentElement.scrollWidth > innerWidth + 1) out.push('page scrolls sideways: ' + document.documentElement.scrollWidth + ' > ' + innerWidth);
  col.querySelectorAll('td, th').forEach((cell) => { if (cell.scrollWidth > cell.clientWidth + 1) out.push('cell content crosses its edge: "' + cell.textContent.trim().slice(0, 40) + '"'); });
  // A table cell's word split over two lines is a mid-word break (only runs of letters and digits count: punctuation is a legal break point).
  col.querySelectorAll('td, th').forEach((cell) => {
    const w = document.createTreeWalker(cell, NodeFilter.SHOW_TEXT);
    let n, found = false;
    while (!found && (n = w.nextNode())) {
      for (const m of n.data.matchAll(/[\\p{L}\\p{N}_]{4,}/gu)) {
        const r = document.createRange(); r.setStart(n, m.index); r.setEnd(n, m.index + m[0].length);
        if ([...r.getClientRects()].filter((q) => q.width > 0).length > 1 && new Set([...r.getClientRects()].map((q) => Math.round(q.top))).size > 1) { out.push('word broken mid-word in a table cell: "' + m[0].slice(0, 40) + '"'); found = true; break; }
      }
    }
  });
  col.querySelectorAll('*').forEach((el) => {
    if (el.closest('.fs-table, .expressive-code, pre, table, svg, .not-content')) return;
    const r = el.getBoundingClientRect();
    if (r.width && (r.right > c.right + 1 || r.left < c.left - 1)) out.push('crosses the column: <' + el.tagName.toLowerCase() + '> "' + el.textContent.trim().slice(0, 40) + '"');
  });
  return out;
})()`;

const b = await launch({ width: 1440, height: 900 });
let findings = 0;
try {
  for (const width of [1440, 390]) {
    await b.size(width, 900);
    for (const p of pages) {
      await b.open(origin + p.replace(/^\//, '') + (p === '/' ? '' : '/'));
      const found = await b.eval(CHECK);
      for (const f of found) { findings++; console.log(`${width}px ${p}: ${f}`); }
      if (shots && (p === '/' || p === '/definitions' || p === '/getting-started')) {
        mkdirSync(shots, { recursive: true });
        await b.shot(path.join(shots, `${p === '/' ? 'home' : p.slice(1)}-${width}.png`));
      }
    }
  }
} finally {
  await b.close();
  server.close();
}
console.log(findings ? `audit: ${findings} finding(s)` : `audit: ${pages.length} pages at 1440 and 390 px, no findings`);
process.exit(findings ? 1 : 0);
