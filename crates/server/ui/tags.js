// Tags on Build definitions (automations, skills, guidelines, knowledge):
// the filter above a list and the editable tag line on a definition.
//
// Tags live in the definition files; saving goes through `PUT …/tags`, the
// server rewrites only the `tags:` entry and reloads. The filter is URL state:
// `?tag=a&tag=b` (a definition must carry every selected tag) and `?q=` (name,
// id or description; `#x` matches tags starting with x).

import { api, put } from "./api.js";
import { html, v, ic, input, empty, btn } from "./components.js";
import { setQuery, toast, hashFor } from "./page.js";

// ---- the vocabulary -----------------------------------------------------------------

let vocab = null;
let vocabAt = 0;
/** Every tag under Build with its total count, cached for 10 s. */
async function allTags() {
  if (!vocab || Date.now() - vocabAt > 10000) {
    vocab = await api("/tags").catch(() => []);
    vocabAt = Date.now();
  }
  return vocab;
}
const forgetVocab = () => { vocab = null; };

// ---- filtering ----------------------------------------------------------------------

/** The selected tags and the search text from the URL. */
export const tagQuery = (query) => ({ tags: query.getAll("tag"), q: query.get("q") || "" });

/** Definitions matching the selected tags (all of them) and the search text. */
export function filterDefs(list, { tags, q }, text = (d) => `${d.name} ${d.id} ${d.description || ""}`) {
  const terms = q.toLowerCase().split(/\s+/).filter(Boolean);
  return list.filter((d) => {
    const own = d.tags || [];
    if (!tags.every((t) => own.includes(t))) return false;
    return terms.every((term) => (term.startsWith("#") ? own.some((t) => t.startsWith(term.slice(1))) : text(d).toLowerCase().includes(term)));
  });
}

/** `[[tag, count]]` for the definitions in `list`, most used first. */
function counts(list) {
  const n = new Map();
  for (const d of list) for (const t of d.tags || []) n.set(t, (n.get(t) || 0) + 1);
  return [...n].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]));
}

/** The filter box and the strip of this page's tags (selected ones violet). */
export function filterBar(list, { tags, q }) {
  const strip = counts(list);
  return html`${input(q, { ph: "Filter by name or #tag", icon: "search", name: "q", type: "search" })}${strip.length ? html`<div class="tagbar" data-tagstrip="1"><span class="tb-l">Tags</span>${strip.map(([t, n]) => html`<button type="button" class="tagf${tags.includes(t) ? " on" : ""}" data-tagf="${t}" aria-pressed="${String(tags.includes(t))}" title="${tags.includes(t) ? "Remove this filter" : `Show only #${t}`}">#${t}<span class="n">${n}</span></button>`)}${tags.length ? html`<button type="button" class="tb-clear" data-tagclear="1">Clear</button>` : ""}</div>` : ""}`;
}

/** Wire a filter bar rendered into `el`. */
function wireFilterBar(el, { tags }) {
  const box = el.querySelector('input[name="q"]');
  if (box) box.oninput = () => setQuery({ q: box.value }, { replace: true });
  el.querySelectorAll("[data-tagf]").forEach((b) => (b.onclick = () => {
    const t = b.dataset.tagf;
    setQuery({ tag: tags.includes(t) ? tags.filter((x) => x !== t) : [...tags, t] });
  }));
  el.querySelector("[data-tagclear]")?.addEventListener("click", () => setQuery({ tag: [] }));
}

/** Render (or refresh) the filter bar into `el` and wire it. While the box has
 *  focus only the tag strip is redrawn, so typing is never interrupted. */
export function renderFilterBar(el, list, f) {
  if (!list.length) { el.innerHTML = ""; return; }
  const fresh = document.createElement("div");
  fresh.innerHTML = v(filterBar(list, f));
  if (el.contains(document.activeElement) && el.querySelector('input[name="q"]')) {
    const now = el.querySelector("[data-tagstrip]");
    const next = fresh.querySelector("[data-tagstrip]");
    if (now && next) now.replaceWith(next);
    else if (next) el.appendChild(next);
    else now?.remove();
  } else {
    el.replaceChildren(...fresh.childNodes);
  }
  wireFilterBar(el, f);
}

/** The empty state when a filter hides everything. */
export const noMatch = ({ tags, q }, icon) =>
  empty(tags.length ? `Nothing tagged ${tags.map((t) => `#${t}`).join(" and ")}${q ? " matches" : "."}` : "Nothing matches.", tags.length ? "Remove a tag from the filter, or clear it." : "Change the search.", { icon, btns: btn("Clear the filter", { cls: "sm", data: { clearfilter: "1" } }) });
export function wireNoMatch(el) {
  el.querySelector("[data-clearfilter]")?.addEventListener("click", () => setQuery({ tag: [], q: "" }));
}

// ---- the tag line on a definition -----------------------------------------------------

/**
 * Render the editable tag line into `host` (an element that holds only it).
 * `endpoint` is the `PUT` path; `filterHref(tag)` the list filtered by a tag;
 * `onSaved(tags)` runs after a save. Returns `{ edit() }` for the `#` key.
 */
export function tagLine(host, { tags, endpoint, filterHref, file = "", onSaved = () => {} }) {
  let current = [...tags];
  let editing = false;
  let query = "";
  let sel = 0;
  let options = [];

  let saving = false;
  /** The tags the definition holds now (its detail is the endpoint without `/tags`), or null when they cannot be read. */
  async function storedTags() {
    try { return (await api(endpoint.replace(/\/tags(\?|$)/, "$1"))).tags; } catch { return null; }
  }
  /** Save `next`; resolves to whether it worked. One save at a time, and the server checks the file still
   *  holds the tags this page drew (`expected`), so a second click or tab never undoes the first change. */
  async function save(next, okText) {
    if (saving) return false;
    saving = true;
    const removing = next.length < current.length;
    let ok = false;
    try {
      const r = await put(endpoint, { tags: next, expected: current });
      current = r.tags;
      forgetVocab();
      toast(okText(current), "ok");
      onSaved(current);
      ok = true;
    } catch (e) {
      // A conflict says by itself that nothing was saved (the tags changed since this page was drawn).
      // The page's copy is stale, so a retry would be refused the same way: show what is stored now and keep what was typed.
      const fresh = e.status === 409 ? await storedTags() : null;
      if (fresh) { current = fresh; if (editing) await suggest(); }
      // The hint says what to do again with what was refused: a removal has nothing typed to retry.
      const again = removing ? "remove it again" : "press Enter to add yours";
      toast(e.status === 409 ? `Couldn’t save the tags: ${e.message}.${fresh ? ` The tags shown are what is saved now; ${again}.` : ""}` : `Couldn’t save the tags: ${e.message}. Nothing was changed.`, "bad");
    }
    saving = false;
    draw();
    return ok;
  }

  async function suggest() {
    const q = query.trim().replace(/^#/, "").toLowerCase();
    const all = (await allTags()).filter((t) => !current.includes(t.tag) && t.tag.includes(q)).slice(0, 6);
    options = all.map((t) => ({ tag: t.tag, n: t.total }));
    if (q && !options.some((o) => o.tag === q)) options.push({ tag: q, create: true });
    sel = Math.min(sel, Math.max(0, options.length - 1));
  }

  function popHtml() {
    if (!options.length) return "";
    const existing = options.filter((o) => !o.create);
    const create = options.find((o) => o.create);
    const idx = (o) => options.indexOf(o);
    return html`<div class="pop" role="listbox">${existing.length ? html`<div class="mlab">Existing tags</div>${existing.map((o) => html`<button type="button" class="mi${idx(o) === sel ? " on" : ""}" data-opt="${idx(o)}" role="option">#${o.tag}<span class="muted">${o.n} ${o.n === 1 ? "use" : "uses"}</span></button>`)}` : ""}${create ? html`${existing.length ? html`<div class="msep"></div>` : ""}<button type="button" class="mi${idx(create) === sel ? " on" : ""}" data-opt="${idx(create)}" role="option">${ic("plus")}Create #${create.tag}</button>` : ""}</div>`;
  }

  function draw() {
    const chips = current.map((t) => html`<span class="tagc"><a href="${filterHref(t)}" title="Show everything tagged #${t}">#${t}</a><button type="button" class="rm" data-rm="${t}" title="Remove #${t}" aria-label="Remove #${t}">×</button></span>`);
    const add = editing
      ? html`<span class="tag-edit"><input type="text" value="${query}" placeholder="tag" aria-label="New tag" autocomplete="off" spellcheck="false">${popHtml()}</span>`
      : html`<button type="button" class="tag-add" title="Add a tag (#)">+ Add tag<kbd>#</kbd></button>`;
    host.innerHTML = v(html`<div class="tagline"><span class="tl-l">Tags</span>${current.length ? chips : html`<span class="muted">none</span>`}${add}${editing && file ? html`<span class="hint">Saved in <span class="mono">${file}</span> · <kbd>↵</kbd> add · <kbd>esc</kbd> cancel · <kbd>⌫</kbd> on an empty field removes the last tag</span>` : ""}</div>`);
    host.querySelectorAll("[data-rm]").forEach((b) => (b.onclick = () => save(current.filter((t) => t !== b.dataset.rm), () => `Removed #${b.dataset.rm}${file ? ` · saved to ${file}` : ""}`)));
    host.querySelector(".tag-add")?.addEventListener("click", edit);
    const box = host.querySelector(".tag-edit input");
    if (!box) return;
    box.focus();
    box.setSelectionRange(box.value.length, box.value.length);
    box.oninput = async () => { query = box.value; sel = 0; await suggest(); refreshPop(); };
    box.onkeydown = (e) => {
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        sel = (sel + (e.key === "ArrowDown" ? 1 : -1) + options.length) % Math.max(1, options.length);
        refreshPop();
      } else if (e.key === "Enter") {
        e.preventDefault();
        choose(options[sel]);
      } else if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        editing = false;
        draw();
      } else if (e.key === "Backspace" && !box.value && current.length) {
        e.preventDefault();
        const last = current[current.length - 1];
        save(current.slice(0, -1), () => `Removed #${last}`);
      }
    };
    box.onblur = () => setTimeout(() => { if (editing && !host.contains(document.activeElement)) { editing = false; draw(); } }, 150);
    wirePop();
  }

  function refreshPop() {
    const wrap = host.querySelector(".tag-edit");
    if (!wrap) return;
    wrap.querySelector(".pop")?.remove();
    wrap.insertAdjacentHTML("beforeend", v(popHtml()));
    wirePop();
  }
  function wirePop() {
    host.querySelectorAll("[data-opt]").forEach((b) => {
      b.onmousedown = (e) => e.preventDefault(); // keep focus in the input
      b.onclick = () => choose(options[Number(b.dataset.opt)]);
    });
  }

  function choose(o) {
    const raw = o ? o.tag : query.trim().replace(/^#/, "").toLowerCase();
    if (!raw) { editing = false; draw(); return; }
    const typed = query;
    save([...current, raw], (saved) => `Tagged #${saved[saved.length - 1] || raw}${file ? ` · saved to ${file}` : ""}`).then(async (ok) => {
      // Stay in the editor: empty for the next tag, or with the text to retry.
      editing = true;
      query = ok ? "" : typed;
      sel = 0;
      await suggest();
      draw();
    });
  }

  async function edit() {
    editing = true;
    query = "";
    sel = 0;
    await suggest();
    draw();
  }

  draw();
  return { edit };
}

/** The list filtered by one tag, for a page at `path`. */
export const tagHref = (path) => (t) => hashFor(path, { tag: t });
