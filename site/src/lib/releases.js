// Hangar's changelog is its GitHub releases, read at build time.
export const REPO = 'PawanSikawat/hangar';
const API = `https://api.github.com/repos/${REPO}/releases?per_page=100`;

export const esc = (s) =>
  String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]);

// Inline markdown on escaped text: `code`, **bold**, [text](https://url), (#123) issue refs.
export function inline(text) {
  const codes = [];
  let s = esc(text).replace(/`([^`]+)`/g, (_, c) => `\u0000${codes.push(c) - 1}\u0000`);
  s = s
    .replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>')
    .replace(/\[([^\]]+)\]\((https?:\/\/[^)\s]+)\)/g, '<a href="$2" target="_blank" rel="noopener noreferrer">$1</a>')
    // A bare URL (GitHub's "Full Changelog: <compare link>") becomes a short link, not a wall of text.
    .replace(/(^|[\s(])(https:\/\/github\.com\/[^\s<)]+)/g, '$1<a href="$2" target="_blank" rel="noopener noreferrer">View on GitHub</a>')
    .replace(/\(#(\d+)\)/g, `(<a href="https://github.com/${REPO}/issues/$1" target="_blank" rel="noopener noreferrer">#$1</a>)`);
  return s.replace(/\u0000(\d+)\u0000/g, (_, i) => `<code>${codes[Number(i)]}</code>`);
}

// A release body is small markdown: "## " headings, paragraphs, bullets (one nested level), fenced code.
export function parseBody(body) {
  const sections = [];
  let cur = { title: '', blocks: [] };
  const push = () => { if (cur.blocks.length || cur.title) sections.push(cur); };
  let fence = null;
  let para = [];
  const flush = () => { if (para.length) cur.blocks.push({ type: 'p', text: para.join(' ') }); para = []; };
  for (const raw of (body || '').replace(/\r/g, '').split('\n')) {
    if (fence) {
      if (/^\s*```/.test(raw)) { cur.blocks.push({ type: 'code', text: fence.join('\n') }); fence = null; } else fence.push(raw);
      continue;
    }
    if (/^\s*```/.test(raw)) { flush(); fence = []; continue; }
    const h = /^#{1,4}\s+(.+?)\s*$/.exec(raw);
    if (h) { flush(); push(); cur = { title: h[1], blocks: [] }; continue; }
    const b = /^(\s*)[-*]\s+(.+)$/.exec(raw);
    if (b) {
      flush();
      const nested = b[1].length >= 2;
      const last = cur.blocks[cur.blocks.length - 1];
      if (nested && last?.type === 'ul' && last.items.length) last.items[last.items.length - 1].sub.push(b[2]);
      else if (last?.type === 'ul') last.items.push({ text: b[2], sub: [] });
      else cur.blocks.push({ type: 'ul', items: [{ text: b[2], sub: [] }] });
      continue;
    }
    if (!raw.trim()) { flush(); continue; }
    // A continuation line of the last bullet, or a paragraph line.
    const last = cur.blocks[cur.blocks.length - 1];
    if (/^\s+\S/.test(raw) && last?.type === 'ul' && !para.length) {
      const item = last.items[last.items.length - 1];
      if (item.sub.length) item.sub[item.sub.length - 1] += ' ' + raw.trim(); else item.text += ' ' + raw.trim();
      continue;
    }
    para.push(raw.trim());
  }
  flush();
  if (fence?.length) cur.blocks.push({ type: 'code', text: fence.join('\n') });
  push();
  return sections;
}

export function renderBlocks(blocks) {
  return blocks
    .map((b) => {
      if (b.type === 'p') return `<p>${inline(b.text)}</p>`;
      if (b.type === 'code') return `<pre><code>${esc(b.text)}</code></pre>`;
      return `<ul>${b.items.map((i) => `<li>${inline(i.text)}${i.sub.length ? `<ul>${i.sub.map((x) => `<li>${inline(x)}</li>`).join('')}</ul>` : ''}</li>`).join('')}</ul>`;
    })
    .join('');
}

export function group(releases) {
  return releases
    .filter((r) => !r.draft && !r.prerelease && r.published_at)
    .sort((a, b) => b.published_at.localeCompare(a.published_at))
    .map((r) => ({
      tag: r.tag_name,
      name: r.name || r.tag_name,
      day: r.published_at.slice(0, 10),
      url: r.html_url,
      sections: parseBody(r.body),
    }));
}

const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

// A production build (GITHUB_TOKEN set, as in site.yml) throws when GitHub cannot be read, so the
// deploy is skipped and the last good site stays; a dev preview shows what it could read and a note.
// Each page is tried twice, and pages already read are kept.
export async function loadReleases(fetcher = fetch, wait = pause) {
  const headers = { Accept: 'application/vnd.github+json', 'User-Agent': 'hangar-site' };
  if (process.env.GITHUB_TOKEN) headers.Authorization = `Bearer ${process.env.GITHUB_TOKEN}`;
  const all = [];
  let error = null;
  try {
    for (let page = 1; page <= 10; page++) {
      let r;
      for (let attempt = 0; attempt < 2; attempt++) {
        if (attempt) await wait(2000);
        try {
          r = await fetcher(`${API}&page=${page}`, { headers });
        } catch (e) {
          r = { ok: false, status: String(e.message || e) };
        }
        if (r.ok) break;
      }
      if (!r.ok) throw new Error(`GitHub releases: HTTP ${r.status}`);
      const batch = await r.json();
      all.push(...batch);
      if (batch.length < 100) break;
    }
  } catch (e) {
    error = String(e.message || e);
  }
  if (error && process.env.GITHUB_TOKEN) throw new Error(error);
  return { entries: group(all), error };
}
