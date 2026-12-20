// Command palette (⌘K, or "Go to…"): jump to a page, automation, run or action
// item, or run an app action. Data comes from the list endpoints, cached 20 s.

import { api } from "./api.js";
import { html, ic, v, esc, label } from "./components.js";
import { fmtAge } from "./utils.js";
import { navigate } from "./router.js";

let pages = [];
let actions = [];
let cache = null;
let cacheAt = 0;
let scrim = null;
let items = [];
let sel = 0;

/** Pages and actions come from the shell (one source of truth for the nav). */
export function configurePalette({ pages: p, actions: a }) {
  pages = p;
  actions = a;
}

async function fetchAll() {
  if (cache && Date.now() - cacheAt < 20000) return cache;
  const safe = (p) => p.catch(() => []);
  const [autos, runs, todo, skills, knowledge, guidelines] = await Promise.all([
    safe(api("/automations")), safe(api("/runs?limit=100")), safe(api("/items?status=open,in_progress,blocked&limit=300")),
    safe(api("/skills")), safe(api("/knowledge")), safe(api("/guidelines")),
  ]);
  const out = [];
  const hashes = (tags = []) => tags.map((t) => `#${t}`).join(" ");
  for (const a of autos) out.push({ group: "Automations", icon: "bot", title: a.name, meta: [a.trigger.kind, hashes(a.tags)].filter(Boolean).join(" · "), keys: `${a.id} ${hashes(a.tags)}`, go: `#/automations/${a.id}` });
  for (const i of todo) out.push({ group: "Action items", icon: "todo", title: i.title, meta: `${label(i.priority)} · ${i.owner}`, keys: i.tags.join(" "), go: `#/items/${i.id}` });
  for (const r of runs) out.push({ group: "Runs", icon: "runs", title: r.title, meta: `${label(r.status)} · ${fmtAge(r.created_at)} ago`, keys: r.automation_id, go: `#/runs/${r.id}` });
  for (const s of skills) out.push({ group: "Skills", icon: "book", title: s.name, meta: [s.local ? `local to ${s.automation}` : "global", hashes(s.tags)].filter(Boolean).join(" · "), keys: `${s.id} ${hashes(s.tags)}`, go: s.local ? `#/skills/${s.id}?automation=${s.automation}` : `#/skills/${s.id}` });
  for (const k of knowledge) out.push({ group: "Knowledge", icon: "layers", title: k.name, meta: [k.id, hashes(k.tags)].filter(Boolean).join(" · "), keys: `${k.purpose} ${hashes(k.tags)}`, go: `#/knowledge/${k.id}` });
  for (const g of guidelines) out.push({ group: "Guidelines", icon: "compass", title: g.name, meta: [g.local ? `local to ${g.automation}` : "global", hashes(g.tags)].filter(Boolean).join(" · "), keys: `${g.id} ${hashes(g.tags)}`, go: g.local ? `#/guidelines/${g.id}?automation=${g.automation}` : `#/guidelines/${g.id}` });
  cache = out;
  cacheAt = Date.now();
  return out;
}

function score(item, terms) {
  const hay = `${item.title} ${item.keys || ""} ${item.meta || ""}`.toLowerCase();
  let s = 0;
  for (const t of terms) {
    const i = hay.indexOf(t);
    if (i < 0) return -1;
    s += i === 0 ? 3 : item.title.toLowerCase().includes(t) ? 2 : 1;
  }
  return s;
}

const ORDER = ["Pages", "Automations", "Action items", "Runs", "Skills", "Knowledge", "Guidelines", "Actions"];
function filter(all, q) {
  const terms = q.toLowerCase().split(/\s+/).filter(Boolean);
  const base = [...pages, ...actions];
  let list;
  if (!terms.length) list = [...base, ...all.filter((i) => i.group === "Action items").slice(0, 5)];
  else {
    const scored = [...base, ...all].map((i) => [score(i, terms), i]).filter(([s]) => s >= 0);
    scored.sort((a, b) => b[0] - a[0]);
    const per = {};
    list = scored.map(([, i]) => i).filter((i) => (per[i.group] = (per[i.group] || 0) + 1) <= 6);
  }
  return list.sort((a, b) => ORDER.indexOf(a.group) - ORDER.indexOf(b.group));
}

/** The title with every match of a term marked. Matches are found in the raw
 *  title as index ranges (overlaps merged) and each piece is escaped on its
 *  own, so a term never lands inside a tag or an entity (#40 WEB-F11). */
export function mark(title, terms) {
  // Lowercased letter by letter, keeping a letter whose lowercase is longer
  // (`İ`), so every index in `low` is the same place in `title`.
  const low = Array.from(title, (c) => { const l = c.toLowerCase(); return l.length === c.length ? l : c; }).join("");
  const ranges = [];
  for (const t of terms) {
    if (!t) continue;
    const needle = t.toLowerCase();
    for (let at = low.indexOf(needle); at >= 0; at = low.indexOf(needle, at + needle.length)) ranges.push([at, at + needle.length]);
  }
  ranges.sort((a, b) => a[0] - b[0] || a[1] - b[1]);
  const merged = [];
  for (const r of ranges) {
    const last = merged[merged.length - 1];
    if (last && r[0] <= last[1]) last[1] = Math.max(last[1], r[1]);
    else merged.push([...r]);
  }
  let out = "";
  let pos = 0;
  for (const [s, e] of merged) {
    out += esc(title.slice(pos, s)) + `<mark>${esc(title.slice(s, e))}</mark>`;
    pos = e;
  }
  return out + esc(title.slice(pos));
}

function render(list, el, q) {
  items = list;
  if (sel >= items.length) sel = Math.max(0, items.length - 1);
  if (!items.length) {
    el.innerHTML = v(html`<div class="empty"><b>Nothing matches.</b><span>Try an automation, an item or a page name.</span></div>`);
    return;
  }
  const terms = q.toLowerCase().split(/\s+/).filter(Boolean).map((t) => esc(t));
  let last = "";
  el.innerHTML = items.map((it, i) => {
    const g = it.group !== last ? `<div class="pg">${esc(it.group)}</div>` : "";
    last = it.group;
    return `${g}<div class="pi${i === sel ? " on" : ""}" role="option" aria-selected="${i === sel}" data-i="${i}">${v(ic(it.icon))}<span>${mark(it.title, terms)}</span>${it.meta ? `<span class="m">${esc(it.meta)}</span>` : ""}</div>`;
  }).join("");
  el.querySelector(".pi.on")?.scrollIntoView({ block: "nearest" });
}

function choose(it, newTab = false) {
  closePalette();
  if (!it) return;
  if (it.run) it.run();
  else if (it.go) (newTab ? window.open(it.go, "_blank") : navigate(it.go));
}

export function closePalette() {
  if (scrim) scrim.remove();
  scrim = null;
}

export async function openPalette() {
  if (scrim) return;
  scrim = document.createElement("div");
  scrim.className = "scrim";
  scrim.innerHTML = v(html`<div class="pal" role="dialog" aria-label="Go to"><div class="pin">${ic("search")}<input type="text" placeholder="Go to an automation, action item, run, skill or page…" aria-label="Search Hangar" autocomplete="off" spellcheck="false"></div><div class="pl" role="listbox"></div><div class="pf"><span><kbd>↑</kbd> <kbd>↓</kbd> move</span><span><kbd>↵</kbd> open</span><span><kbd>⌘↵</kbd> new tab</span><span><kbd>esc</kbd> close</span></div></div>`);
  document.querySelector(".main").appendChild(scrim);
  scrim.addEventListener("mousedown", (e) => { if (e.target === scrim) closePalette(); });
  const input = scrim.querySelector("input");
  const list = scrim.querySelector(".pl");
  sel = 0;
  input.focus();
  let all = [];
  render(filter(all, ""), list, "");
  fetchAll().then((x) => { all = x; if (scrim) render(filter(all, input.value), list, input.value); });
  input.oninput = () => { sel = 0; render(filter(all, input.value), list, input.value); };
  input.onkeydown = (e) => {
    if (e.key === "ArrowDown") { e.preventDefault(); sel = Math.min(items.length - 1, sel + 1); render(items, list, input.value); }
    else if (e.key === "ArrowUp") { e.preventDefault(); sel = Math.max(0, sel - 1); render(items, list, input.value); }
    else if (e.key === "Enter") { e.preventDefault(); choose(items[sel], e.metaKey || e.ctrlKey); }
    else if (e.key === "Escape") { e.preventDefault(); closePalette(); }
  };
  list.onclick = (e) => { const r = e.target.closest(".pi"); if (r) choose(items[Number(r.dataset.i)], e.metaKey || e.ctrlKey); };
  list.onmousemove = (e) => {
    const r = e.target.closest(".pi");
    if (r && Number(r.dataset.i) !== sel) { sel = Number(r.dataset.i); list.querySelectorAll(".pi").forEach((x) => x.classList.toggle("on", x === r)); }
  };
}

/** ⌘K / Ctrl+K anywhere opens (or closes) the palette. */
export function installPalette() {
  document.addEventListener("keydown", (e) => {
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
      e.preventDefault();
      if (scrim) closePalette();
      else openPalette();
    }
  });
}

/** Forget cached data (after a change). */
export function invalidatePalette() { cache = null; }
