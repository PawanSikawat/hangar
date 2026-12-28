// Turns the repository's docs/*.md into Starlight pages: splits the big files into one page per `## `
// section, and rewrites every link and #anchor to the page that now holds its target.
// Pure functions only (no file access), so scripts/split.test.mjs can test them; scripts/generate.mjs
// reads docs/ and writes the pages.
import path from 'node:path';
import GithubSlugger from 'github-slugger';

export const REPO = 'https://github.com/hangar-ops/hangar';

// Every HTML element name: a tag-like word that is not one of these (<id>, <name>) is a placeholder written in prose.
const HTML_TAGS = new Set('a abbr acronym address applet area article aside audio b base basefont bdi bdo bgsound big blink blockquote body br button canvas caption center cite code col colgroup content data datalist dd del details dfn dialog dir div dl dt em embed fieldset figcaption figure font footer form frame frameset h1 h2 h3 h4 h5 h6 head header hgroup hr html i iframe image img input ins isindex kbd keygen label legend li link listing main map mark marquee math menu menuitem meta meter multicol nav nextid nobr noembed noframes noscript object ol optgroup option output p param picture plaintext pre progress q rb rbc rp rt rtc ruby s samp script search section select shadow slot small source spacer span strike strong style sub summary sup svg table tbody td template textarea tfoot th thead time title tr track tt u ul var video wbr xmp'.split(' '));
const isPlaceholder = (name) => !HTML_TAGS.has(name.toLowerCase());
/** Removes HTML tags from text; with keepPlaceholders, a <placeholder> (not an HTML element) stays as text. */
export function stripTags(text, keepPlaceholders) {
  return text.replace(/<\/?([A-Za-z][A-Za-z0-9_-]*)(\s[^>]*)?>/g, (all, name, attrs) => (keepPlaceholders && !attrs && isPlaceholder(name) ? all : ''));
}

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

/**
 * The text of a heading's Markdown as its id is made: code marks, link targets, emphasis and tags removed.
 * `placeholders: true` is the page side: a <placeholder> in prose is escaped to visible text there, so it stays
 * in the id ("Run <id>" is #run-id); the GitHub side (the default) drops it as a tag ("Run <id>" is #run).
 */
export function plainText(md, { placeholders = false } = {}) {
  // Code spans are literal text: tags inside them stay. Everything else loses its Markdown and tags.
  return md.split(/(`+[^`]*`+)/).map((part, i) => (i % 2 === 1 ? part.replace(/^`+|`+$/g, '') : part
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/!?\[([^\]]*)\]\[[^\]]*\]/g, '$1')
    .replace(/<\/?([A-Za-z][A-Za-z0-9_-]*)(\s[^>]*)?>/g, (all, name, attrs) => (placeholders && !attrs && isPlaceholder(name) ? all : ''))
    .replace(/\\([\\`*_{}[\]()#+\-.!|<>~])/g, '$1')
    .replace(/(\*\*|\*|~~)(?=\S)(.+?)(?<=\S)\1/g, '$2')
    // Underscores make emphasis only at word edges: snake_case_name keeps its underscores.
    .replace(/(?<![\p{L}\p{N}_])(__|_)(?=\S)(.+?)(?<=\S)\1(?![\p{L}\p{N}_])/gu, '$2'))).join('').replace(/\s+/g, ' ').trim();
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
  return plainText(title, { placeholders: true })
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
  const title = plainText(lines[h1].replace(/^# +/, ''), { placeholders: true });
  const rest = lines.slice(h1 + 1);
  const restScan = scanned.slice(h1 + 1);
  if (!split) return [{ kind: 'whole', title, slug: '', lines: rest, firstLine: h1 + 1 }];
  const starts = [];
  restScan.forEach((l, i) => { if (!l.inFence && /^## +\S/.test(l.text)) starts.push(i); });
  const pieces = [{ kind: 'intro', title, slug: '', lines: rest.slice(0, starts.length ? starts[0] : rest.length), firstLine: h1 + 1 }];
  const titles = starts.map((s) => plainText(rest[s].replace(/^## +/, '').replace(/[ \t]+#+[ \t]*$/, ''), { placeholders: true }));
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
        const pageId = pageSlugger.slug(plainText(m[2], { placeholders: true }));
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
    let frag = '';
    if (hashAt >= 0) {
      try { frag = decodeURIComponent(t.slice(hashAt + 1)); } catch {
        ctx.problem(`${ctx.file}: ${t} has a malformed % escape in its #fragment`);
        return raw;
      }
    }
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
    // Images and files under docs/assets are copied into the site: link to the copy, not to GitHub's page for it.
    if (rel.startsWith('docs/assets/') && ctx.exists(rel)) return `${ctx.base}assets/${rel.slice('docs/assets/'.length)}`;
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
        .replace(/(\]\()(<[^>]*>|[^)\s]*)((?:\s+(?:"[^"]*"|'[^']*'|\([^)]*\)))?\s*\))/g, (all, a, t, c) => a + (t.startsWith('<') ? `<${target(t.slice(1, -1))}>` : target(t)) + c)
        .replace(/^(\s{0,3}\[[^\]]+\]:\s*)(\S+)/, (all, a, t) => a + target(t))
        // Raw HTML (<img src>, <a href>) with a relative target.
        .replace(/(\ssrcset=)(["'])([^"']*)\2/g, (all, a, q, t) => a + q + t.split(',').map((cand) => cand.replace(/^(\s*)(\S+)/, (m, sp, u) => sp + (/^(?:[a-z][a-z0-9+.-]*:|\/|#)/i.test(u) ? u : target(u)))).join(',') + q)
        .replace(/(\s(?:src|href)=)(["'])([^"']*)\2/g, (all, a, q, t) => (/^(?:[a-z][a-z0-9+.-]*:|\/|#)/i.test(t) || !t ? all : a + q + target(t) + q));
    }).join('');
  };
  return scanLines(body).map(({ text, inFence }) => (inFence ? text : inline(text))).join('\n');
}

/** Calls fn on the text of `text` outside code spans (a span may run over several lines). */
function outsideCode(text, fn) {
  let out = '', last = 0;
  for (const m of text.matchAll(/(?<!`)(`+)(?!`)[\s\S]*?(?<!`)\1(?!`)/g)) {
    out += fn(text.slice(last, m.index)) + m[0];
    last = m.index + m[0].length;
  }
  return out + fn(text.slice(last));
}

/**
 * A placeholder such as <name> or <id> written in prose is text, but Markdown would take it for an HTML tag
 * and the browser would drop it. Escapes every tag-like word that is not an HTML element. Fenced and indented
 * code and code spans (even over several lines) are untouched.
 */
export function escapePlaceholders(body) {
  const fix = (text) => text.replace(/<(\/?)([A-Za-z][A-Za-z0-9_-]*)>/g, (all, slash, name) => (isPlaceholder(name) ? `&lt;${slash}${name}&gt;` : all));
  const lines = scanLines(body);
  const out = [];
  let buf = [];
  const flush = () => { if (buf.length) out.push(...outsideCode(buf.join('\n'), fix).split('\n')); buf = []; };
  let lastText = ''; // the last non-blank line that was not an indented code line
  let prevBlank = true;
  let inIndented = false;
  for (const { text, inFence } of lines) {
    const blank = /^\s*$/.test(text);
    // An indented line after a blank line is code, unless it continues a list item.
    const indented = !inFence && /^( {4}|\t)/.test(text) && (inIndented || (prevBlank && !/^\s*([-*+]|\d+[.)])\s/.test(lastText) && !/^\s{2,}\S/.test(lastText)));
    if (inFence || indented) { flush(); out.push(text); inIndented = indented; prevBlank = false; continue; }
    if (blank) { flush(); out.push(text); prevBlank = true; inIndented = false; continue; }
    inIndented = false; prevBlank = false; lastText = text;
    // A code span lives inside one block: a list item, a table row and a heading each start (or are) their own.
    const row = /^\s*\|/.test(text) || /^ {0,3}#{1,6}([ \t]|$)/.test(text);
    if (row || /^\s*([-*+]|\d+[.)])\s/.test(text)) flush();
    buf.push(text);
    if (row) flush();
  }
  flush();
  return out.join('\n');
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
    .replace(/\s+/g, ' ')
    .trim();
  text = stripTags(text.replace(/<((?:https?|mailto):[^>\s]+)>/g, '$1'), true);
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

/** The sidebar label for a page title: the trailing issue number ("(#89)") is dropped; the page title keeps it. */
export const sidebarLabel = (title) => title.replace(/\s*\(#\d+\)\s*$/, '') || title;

/**
 * Heading forms that GitHub numbers differently from this splitter's ATX-only reading, so a doc must not use
 * them: setext headings (a line underlined with === or ---), ATX headings indented by 1 to 3 spaces, and
 * headings inside a block quote. Returns one message per occurrence.
 */
export function unsupportedHeadings(md, file = '') {
  const found = [];
  const lines = scanLines(md.replace(/\r\n/g, '\n'));
  let i0 = 0;
  // Front matter (--- ... ---) is not Markdown.
  if (lines[0]?.text.trim() === '---') {
    const end = lines.findIndex((l, i) => i > 0 && l.text.trim() === '---');
    if (end > 0) i0 = end + 1;
  }
  const BLOCK = 'address article aside base basefont blockquote body caption center col colgroup dd details dialog dir div dl dt fieldset figcaption figure footer form frame frameset h1 h2 h3 h4 h5 h6 head header hr html iframe legend li link main menu menuitem nav noframes ol optgroup option p param search section summary table tbody td tfoot th thead title tr track ul pre script style textarea';
  const htmlBlock = (t) => new RegExp(`^ {0,3}(<!--|<\\?|<![A-Za-z]|<!\\[CDATA\\[|</?(${BLOCK.split(' ').join('|')})(\\s|/?>|$))`, 'i').test(t) || /^ {0,3}(<\/?[A-Za-z][A-Za-z0-9-]*(\s[^>]*)?\/?>)\s*$/.test(t);
  // ctx: what the previous line was: 'para' (plain paragraph text), 'other' (a list item, quote, table, HTML, ...) or null (blank).
  let ctx = null;
  for (let i = i0; i < lines.length; i++) {
    const { text, inFence } = lines[i];
    if (inFence) { ctx = null; continue; }
    const at = `${file}:${i + 1}`;
    if (/^ {1,3}#{1,6}([ \t]|$)/.test(text)) found.push(`${at}: a heading indented by spaces (write it at the start of the line)`);
    if (/^ {0,3}>[> ]*#{1,6}([ \t]|$)/.test(text)) found.push(`${at}: a heading inside a block quote`);
    if (/^\s*$/.test(text)) { ctx = null; continue; }
    if (/^ {0,3}(=+|-+)[ \t]*$/.test(text) && ctx === 'para') {
      found.push(`${at}: a setext heading (a line underlined with ${text.trim()[0]}); use # headings`);
      ctx = null;
      continue;
    }
    const thematic = /^ {0,3}([-*_])([ \t]*\1){2,}[ \t]*$/.test(text);
    const special = thematic || /^ {0,3}#{1,6}([ \t]|$)/.test(text) || /^ {0,3}>/.test(text) || /^ {0,3}([-*+]|\d{1,9}[.)])([ \t]|$)/.test(text) || /^\s*\|/.test(text) || htmlBlock(text) || (ctx === null && /^( {4}|\t)/.test(text));
    if (special) ctx = 'other';
    else if (ctx === null) ctx = 'para';
    // else: a continuation line keeps the paragraph (or list item) it belongs to
  }
  return found;
}
