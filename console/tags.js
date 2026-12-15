// Static drawings of the app's tag pieces (crates/server/ui/tags.js): the filter
// strip above a Build list and the editable tag line on a definition. The app's
// module is interactive and talks to the API, so the mockups draw the same
// markup here.
import { html, ic } from "./mock.js";
import { AUTOMATIONS, SKILLS, GUIDELINES, KNOWLEDGE } from "./data.js";

/** `[[tag, count]]`, most used first, for the definitions in `list`. */
export function tagCounts(list) {
  const n = new Map();
  for (const d of list) for (const t of d.tags || []) n.set(t, (n.get(t) || 0) + 1);
  return [...n].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]));
}

/** Every tag used anywhere under Build, for suggestions. */
export const allTags = () => tagCounts([...AUTOMATIONS, ...SKILLS, ...GUIDELINES, ...KNOWLEDGE]);

/** Definitions carrying every tag in `selected`. */
export const withTags = (list, selected) => list.filter((d) => selected.every((t) => (d.tags || []).includes(t)));

/** The filter strip: every tag on this page with its count; selected ones are violet. */
export const tagBar = (list, selected = []) => {
  const counts = tagCounts(list);
  if (!counts.length) return "";
  return html`<div class="tagbar"><span class="tb-l">Tags</span>${counts.map(([t, n]) => html`<button type="button" class="tagf${selected.includes(t) ? " on" : ""}" title="${selected.includes(t) ? "Remove this filter" : `Show only #${t}`}">#${t}<span class="n">${n}</span></button>`)}${selected.length ? html`<button type="button" class="tb-clear">Clear</button>` : ""}</div>`;
};

/** The tag line on a definition: chips (click filters, × removes), then "Add tag"
 *  or, while editing, the input with suggestions. `file` is where tags are saved. */
export function tagLine(tags, { editing = null, file = "" } = {}) {
  const chips = tags.map((t) => html`<span class="tagc"><a href="#" title="Show everything tagged #${t}">#${t}</a><button type="button" class="rm" title="Remove #${t}">×</button></span>`);
  let add = html`<button type="button" class="tag-add" title="Add a tag (#)">+ Add tag<kbd>#</kbd></button>`;
  if (editing != null) {
    const q = editing.toLowerCase();
    const sugg = allTags().filter(([t]) => !tags.includes(t) && t.includes(q)).slice(0, 6);
    const exact = sugg.some(([t]) => t === q);
    add = html`<span class="tag-edit"><input type="text" value="${editing}" placeholder="tag"><div class="pop" role="listbox">
      ${sugg.length ? html`<div class="mlab">Existing tags</div>${sugg.map(([t, n], i) => html`<div class="mi${i === 0 ? " on" : ""}">#${t}<span class="muted">${n} ${n === 1 ? "use" : "uses"}</span></div>`)}` : ""}
      ${q && !exact ? html`${sugg.length ? html`<div class="msep"></div>` : ""}<div class="mi${sugg.length ? "" : " on"}">${ic("plus")}Create #${q}</div>` : ""}
    </div></span>`;
  }
  return html`<div class="tagline"><span class="tl-l">Tags</span>${tags.length ? chips : html`<span class="muted">none</span>`}${add}${file && editing != null ? html`<span class="hint">Saved in <span class="mono">${file}</span> · <kbd>↵</kbd> add · <kbd>esc</kbd> cancel · <kbd>⌫</kbd> on an empty field removes the last tag</span>` : ""}</div>`;
}

