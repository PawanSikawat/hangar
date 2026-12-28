// Turns the repository's docs/*.md into Starlight pages: splits the big files into one page per `## `
// section, and rewrites every link and #anchor to the page that now holds its target.
// Pure functions only (no file access), so scripts/split.test.mjs can test them; scripts/generate.mjs
// reads docs/ and writes the pages.
import path from 'node:path';
import GithubSlugger from 'github-slugger';

export const REPO = 'https://github.com/hangar-ops/hangar';

/** Lines of a Markdown file with a flag for the ones inside a fenced code block (fence lines included). */
export function scanLines(md) {
  const out = [];
  let fence = null; // { ch, len }
  for (const text of md.split('\n')) {
    const m = text.match(/^ {0,}(`{3,}|~{3,})/);
    let inFence = fence !== null;
    if (fence === null && m) {
      fence = { ch: m[1][0], len: m[1].length };
      inFence = true;
    } else if (fence !== null && m && m[1][0] === fence.ch && m[1].length >= fence.len && /^ *(`{3,}|~{3,}) *$/.test(text)) {
      fence = null; // the closing fence line is still part of the block
    }
    out.push({ text, inFence });
  }
  return out;
}

/** The text a reader sees for a heading's Markdown: code marks, link targets, emphasis and tags removed. */
export function plainText(md) {
  return md
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/!?\[([^\]]*)\]\[[^\]]*\]/g, '$1')
    .replace(/<[^>]+>/g, '')
    .replace(/`+([^`]*)`+/g, '$1')
    .replace(/\\([\\`*_{}[\]()#+\-.!|<>~])/g, '$1')
    .replace(/(\*\*|__|\*|_|~~)(?=\S)(.+?)(?<=\S)\1/g, '$2')
    .replace(/\s+/g, ' ')
    .trim();
}

/** ATX headings outside code fences: { level, text (Markdown), line }. */
export function headingsOf(md) {
  const found = [];
  scanLines(md).forEach(({ text, inFence }, line) => {
    if (inFence) return;
    const m = text.match(/^(#{1,6})[ \t]+(.+?)(?:[ \t]+#+)?[ \t]*$/);
    if (m) found.push({ level: m[1].length, text: m[2], line });
  });
  return found;
}

/** A URL path segment for a section title: lower case, words joined by `-`, a trailing issue number `(#12)` dropped. */
export function slugify(title) {
  return plainText(title)
    .replace(/\s*\(#\d+\)\s*$/, '')
    .toLowerCase()
    .normalize('NFKD')
    .replace(/[̀-ͯ]/g, '')
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '');
}

/** Slugs for a list of titles: the second of two equal slugs gets `-2`, the third `-3`; `index` is reserved. */
export function uniqueSlugs(titles) {
  const used = new Set(['index']);
  return titles.map((t, i) => {
    const base = slugify(t) || `section-${i + 1}`;
    let slug = base;
    for (let n = 2; used.has(slug); n++) slug = `${base}-${n}`;
    used.add(slug);
    return slug;
  });
}

/**
 * Splits one document. Returns the pieces in order: the intro (the title line and what follows it up to the
 * first `## `) and, when `split` is set, one piece per `## ` section; otherwise the whole body is one piece.
 * Each piece: { kind: 'intro' | 'section' | 'whole', title, slug, lines (Markdown, title line excluded) }.
 */
export function splitDoc(md, { split }) {
  const lines = md.replace(/\r\n/g, '\n').split('\n');
  const scanned = scanLines(md.replace(/\r\n/g, '\n'));
  const h1 = scanned.findIndex((l) => !l.inFence && /^# +\S/.test(l.text));
  if (h1 < 0) throw new Error('document has no "# " title');
  const title = plainText(lines[h1].replace(/^# +/, ''));
  const rest = lines.slice(h1 + 1);
  const restScan = scanned.slice(h1 + 1);
  if (!split) return [{ kind: 'whole', title, slug: '', lines: rest, firstLine: h1 + 1 }];
  const starts = [];
  restScan.forEach((l, i) => { if (!l.inFence && /^## +\S/.test(l.text)) starts.push(i); });
  const pieces = [{ kind: 'intro', title, slug: '', lines: rest.slice(0, starts.length ? starts[0] : rest.length), firstLine: h1 + 1 }];
  const titles = starts.map((s) => plainText(rest[s].replace(/^## +/, '').replace(/[ \t]+#+[ \t]*$/, '')));
  const slugs = uniqueSlugs(titles);
  starts.forEach((s, i) => {
    const end = i + 1 < starts.length ? starts[i + 1] : rest.length;
    pieces.push({ kind: 'section', title: titles[i], slug: slugs[i], lines: rest.slice(s + 1, end), firstLine: h1 + 1 + s + 1 });
  });
  return pieces;
}

/**
 * The page plan for all documents: every page's URL path, title and body, and the map from each source
 * heading id (GitHub's rule, over the whole document) to the page and id that now holds it.
 *   docs:  [{ file: 'definitions.md', slug: 'definitions', split: true }]
 *   texts: { 'definitions.md': '# Writing definitions ...' }
 * Returns { pages: [{ file, kind, url ('definitions/automation-yaml/'), title, body }], anchors: Map(file -> Map(id -> { url, id })), docUrl: Map(file -> url) }.
 */
export function planPages(docs, texts) {
  const pages = [];
  const anchors = new Map();
  const docUrl = new Map();
  for (const doc of docs) {
    const md = texts[doc.file];
    if (md === undefined) throw new Error(`missing source ${doc.file}`);
    const pieces = splitDoc(md, doc);
    const map = new Map();
    anchors.set(doc.file, map);
    docUrl.set(doc.file, `${doc.slug}/`);
    const docSlugger = new GithubSlugger();
    // Source ids over the whole document, in order, as GitHub would give them.
    const sourceIds = new Map(); // line number in the source -> id
    const all = headingsOf(md.replace(/\r\n/g, '\n'));
    for (const h of all) sourceIds.set(h.line, docSlugger.slug(plainText(h.text)));
    for (const piece of pieces) {
      const url = piece.kind === 'section' ? `${doc.slug}/${piece.slug}/` : `${doc.slug}/`;
      const body = demote(piece.lines, piece.kind === 'section' ? 1 : 0);
      const pageSlugger = new GithubSlugger();
      // The page's own heading is its title, not a heading of the body: anchors to it go to the page top.
      const ownLine = piece.kind === 'section' ? piece.firstLine - 1 : piece.kind === 'intro' || piece.kind === 'whole' ? piece.firstLine - 1 : -1;
      if (sourceIds.has(ownLine)) map.set(sourceIds.get(ownLine), { url, id: '' });
      const lines = scanLines(body.join('\n'));
      lines.forEach(({ text, inFence }, i) => {
        if (inFence) return;
        const m = text.match(/^(#{1,6})[ \t]+(.+?)(?:[ \t]+#+)?[ \t]*$/);
        if (!m) return;
        const srcLine = piece.firstLine + i;
        const pageId = pageSlugger.slug(plainText(m[2]));
        if (sourceIds.has(srcLine)) map.set(sourceIds.get(srcLine), { url, id: pageId });
      });
      pages.push({ file: doc.file, kind: piece.kind, url, title: piece.title, slug: piece.slug, body: body.join('\n') });
    }
  }
  return { pages, anchors, docUrl };
}

/** In a section page the `## ` heading became the title, so every heading below it moves up a level. */
export function demote(lines, by) {
  if (!by) return lines;
  return scanLines(lines.join('\n')).map(({ text, inFence }) => {
    if (inFence) return text;
    const m = text.match(/^(#{3,6})([ \t].*)$/);
    return m ? '#'.repeat(m[1].length - by) + m[2] : text;
  });
}

const EXTERNAL = /^(?:[a-z][a-z0-9+.-]*:|\/\/)/i;

/**
 * Rewrites the links of one page's Markdown. Links inside code are left alone.
 *   ctx.file       the source file ('definitions.md')
 *   ctx.url        this page's URL path ('definitions/automation-yaml/')
 *   ctx.base       '/hangar/'
 *   ctx.anchors / ctx.docUrl   from planPages
 *   ctx.exists(p)  whether repo path p ('crates/core') exists; ctx.isDir(p)
 *   ctx.problem(message)       called for a link whose target cannot be found
 */
export function rewriteLinks(body, ctx) {
  const target = (raw) => {
    const t = raw.trim();
    if (!t || EXTERNAL.test(t)) return raw;
    const hashAt = t.indexOf('#');
    const file = hashAt < 0 ? t : t.slice(0, hashAt);
    const frag = hashAt < 0 ? '' : decodeURIComponent(t.slice(hashAt + 1));
    const here = ctx.anchors.get(ctx.file);
    if (!file) {
      const hit = here.get(frag);
      if (!hit) { ctx.problem(`${ctx.file}: #${frag} matches no heading in the file`); return raw; }
      return hit.url === ctx.url ? (hit.id ? `#${hit.id}` : `#_top`) : `${ctx.base}${hit.url}${hit.id ? `#${hit.id}` : ''}`;
    }
    const rel = path.posix.normalize(path.posix.join('docs', path.posix.dirname(ctx.file), file));
    const m = rel.match(/^docs\/([^/]+\.md)$/);
    if (m && ctx.docUrl.has(m[1])) {
      if (!frag) return `${ctx.base}${ctx.docUrl.get(m[1])}`;
      const hit = ctx.anchors.get(m[1]).get(frag);
      if (!hit) {
        ctx.problem(`${ctx.file}: ${file}#${frag} matches no heading in ${m[1]}`);
        return `${ctx.base}${ctx.docUrl.get(m[1])}`;
      }
      return `${ctx.base}${hit.url}${hit.id ? `#${hit.id}` : ''}`;
    }
    if (rel.startsWith('..')) { ctx.problem(`${ctx.file}: ${t} points outside the repository`); return raw; }
    if (ctx.exists(rel)) return `${REPO}/${ctx.isDir(rel) ? 'tree' : 'blob'}/main/${rel.replace(/\/$/, '')}${frag ? `#${frag}` : ''}`;
    ctx.problem(`${ctx.file}: ${t} is not a path in the repository`);
    return raw;
  };
  const inline = (text) => {
    // Skip code spans: split on backtick runs and only touch the text between them.
    const parts = text.split(/(`+[^`]*`+)/);
    return parts.map((part, i) => {
      if (i % 2 === 1) return part;
      return part
        .replace(/(\]\()(<[^>]*>|[^)\s]*)((?:\s+"[^"]*")?\))/g, (all, a, t, c) => a + (t.startsWith('<') ? `<${target(t.slice(1, -1))}>` : target(t)) + c)
        .replace(/^(\s{0,3}\[[^\]]+\]:\s*)(\S+)/, (all, a, t) => a + target(t));
    }).join('');
  };
  return scanLines(body).map(({ text, inFence }) => (inFence ? text : inline(text))).join('\n');
}

const HTML_TAGS = new Set('a abbr b blockquote br code dd del details div dl dt em h1 h2 h3 h4 h5 h6 hr i img kbd li mark ol p picture pre q s samp small source span strong sub summary sup table tbody td tfoot th thead tr u ul var'.split(' '));

/**
 * A placeholder such as <name> or <id> written in prose is text, but Markdown would take it for an HTML tag
 * and the browser would drop it. Escapes every tag-like word that is not an HTML element; code is untouched.
 */
export function escapePlaceholders(body) {
  const fix = (text) => text.split(/(`+[^`]*`+)/).map((part, i) => (i % 2 === 1 ? part : part.replace(/<(\/?)([A-Za-z][A-Za-z0-9_-]*)>/g, (all, slash, name) => (HTML_TAGS.has(name.toLowerCase()) ? all : `&lt;${slash}${name}&gt;`)))).join('');
  return scanLines(body).map(({ text, inFence }) => (inFence ? text : fix(text))).join('\n');
}

/** A one-sentence description for a page: its first plain paragraph, without Markdown. */
export function describe(body) {
  // Fenced code is not prose: blank it out so its lines are never taken for a paragraph.
  const prose = scanLines(body).map(({ text, inFence }) => (inFence ? '' : text)).join('\n');
  const para = prose.split(/\n\s*\n/).map((b) => b.trim()).find((b) => b && !/^(<|:::|```|~~~|[#|>!-]|\*\s|\d+\.)/.test(b));
  // A paragraph that runs straight into a list ends where the list starts.
  const lines = (para || '').split('\n');
  const stop = lines.findIndex((l, i) => i > 0 && /^\s*([-*]|\d+\.)\s/.test(l));
  let text = (stop < 0 ? lines : lines.slice(0, stop)).join('\n')
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/`/g, '')
    .replace(/\*\*([^*]+)\*\*/g, '$1')
    .replace(/<[^>]+>/g, '')
    .replace(/\s+/g, ' ')
    .trim();
  if (text.length > 180) text = text.slice(0, 177).replace(/\s+\S*$/, '') + '…';
  return text;
}

const esc = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');

/** The "In this document" list that closes the intro page of a split document. */
export function sectionList(base, sections) {
  const items = sections.map((s) => {
    const d = s.description ?? describe(s.body);
    return `<a href="${base}${s.url}"><b>${esc(s.title)}</b>${d ? `<span>${esc(d)}</span>` : ''}</a>`;
  });
  return `\n\n## In this document\n\n<div class="fs-dlist not-content">\n${items.join('\n')}\n</div>\n`;
}

/** Frontmatter and body of a generated page. */
export function wrapPage({ title, description, editUrl, lastUpdated }, body) {
  const fm = [
    `title: ${JSON.stringify(title)}`,
    description && `description: ${JSON.stringify(description)}`,
    `editUrl: ${JSON.stringify(editUrl)}`,
    `lastUpdated: ${lastUpdated ? lastUpdated : 'false'}`,
  ].filter(Boolean).join('\n');
  return `---\n${fm}\n---\n\n${body.replace(/^\s+/, '').replace(/\s+$/, '')}\n`;
}

export const editUrlFor = (file) => `${REPO}/edit/main/docs/${file}`;
