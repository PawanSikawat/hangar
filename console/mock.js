// Hangar console mockups: the shell, the page registry and the overlays.
//
// Pages draw with the real component library (`components.js`, copied from
// `crates/server/ui/` by `sync.sh`), so a mockup and the build share markup and
// CSS. Each page lives in views/<page>.js and registers itself with `view()`.
//
// URL: index.html?view=<page>&state=<state>&theme=dark|light
import { html, raw, v, ic, join, btn } from "./components.js";
import { findKey } from "./oswords.js";

export * from "./components.js";

/** Every page file; the gallery and the renderer load them all. */
export const VIEW_FILES = [
  "overview", "inbox", "items", "runs", "cases", "automations", "skills", "guidelines", "knowledge",
  "connectors", "actions", "health", "audit", "alerts", "agents", "settings", "friction", "start", "shell", "system", "brand", "sendafter", "change", "replies", "fixall", "talk", "share",
];

export const VIEWS = {};
/** Register a page: `{ label, icon, nav, summary, shape, states: { key: { label, covers, shape, sel, render(ctx) } } }`. */
export const view = (name, def) => (VIEWS[name] = { name, ...def });

export async function loadViews() {
  await Promise.all(VIEW_FILES.map((f) => import(`./views/${f}.js`)));
  return VIEWS;
}

const params = new URLSearchParams(location.search);
export const ctx = { view: params.get("view") || "overview", state: params.get("state") || "", theme: params.get("theme") || "dark" };

// ---- shell (the same markup as crates/server/ui/shell.js) ------------------------------

export const NAV = [
  ["Work", [
    ["overview", "home", "Overview"],
    ["inbox", "inbox", "Inbox", "inbox"],
    ["items", "todo", "Action items", "items"],
    ["runs", "runs", "Runs", "runs"],
  ]],
  ["Build", [
    ["automations", "bot", "Automations", "automations"],
    ["library", "book", "Library"],
  ]],
  ["Govern", [
    ["health", "pulse", "Health", "health"],
    ["audit", "audit", "Audit log"],
    ["alerts", "bell", "Alerts"],
  ]],
  ["App", [["agents", "sparkle", "AI tools"], ["settings", "settings", "Settings"]]],
];
/** Sidebar counts for the sample data; a state can override them with `badges`. */
const BADGES = { inbox: 2, items: 6, runs: 1, automations: 4, health: 1 };
const HOT = new Set(["inbox", "health"]);

const LOGO = raw('<svg class="logo" viewBox="0 0 32 32" width="30" height="30" aria-hidden="true"><rect class="tile" width="32" height="32" rx="8"/><path class="mk" d="M7 23V15a9 9 0 0 1 18 0v8" fill="none" stroke-width="2.4" stroke-linecap="round"/><path class="mk" d="M12 23v-5h8v5" fill="none" stroke-width="2.4" stroke-linejoin="round"/><path class="mk" d="M5 23h22" stroke-width="2.4" stroke-linecap="round"/></svg>');

// #30: Skills, Knowledge, Guidelines, Actions and Connectors are one sidebar
// entry, Library, with a tab strip under the top bar; their URLs stay.
export const LIBRARY = [["skills", "Skills", 4], ["knowledge", "Knowledge", 3], ["guidelines", "Guidelines", 2], ["actions", "Actions", 5], ["connectors", "Connectors", 3]];
const LIB = new Set(LIBRARY.map(([k]) => k));

function subnav(navKey) {
  const el = document.getElementById("subnav");
  if (!el) return;
  el.hidden = !LIB.has(navKey);
  el.innerHTML = LIB.has(navKey) ? v(html`${LIBRARY.map(([k, label, n]) => html`<a href="#" class="sub${k === navKey ? " on" : ""}"${raw(k === navKey ? ' aria-current="page"' : "")}>${label}<span class="n">${n}</span></a>`)}`) : "";
}

function side(navKey, st) {
  subnav(navKey);
  if (LIB.has(navKey)) navKey = "library";
  const badges = { ...BADGES, ...(st.badges || {}) };
  const closed = new Set(st.collapsed || []);
  const groups = NAV.map(([g, items]) => html`<div class="grp${closed.has(g) ? " closed" : ""}"><h6 role="button" tabindex="0">${g} ${ic("chev")}</h6>${items.map(([key, i, label, badge]) => {
    const n = badge ? badges[badge] : 0;
    return html`<a class="nav${key === navKey ? " on" : ""}" href="#">${ic(i)}<span class="lbl">${label}</span><span class="n${HOT.has(key) && n ? " hot" : ""}"${raw(n ? "" : " hidden")}>${n || ""}</span></a>`;
  })}</div>`);
  const conn = st.locked ? html`<span class="dot muted"></span><span class="lbl">signed out</span>` : st.offline ? html`<span class="dot bad"></span><span class="lbl">reconnecting</span>` : html`<span class="dot"></span><span class="lbl">live</span>`;
  document.getElementById("side").innerHTML = v(html`
    <a class="ws" href="#">${LOGO}<div><b>Hangar</b><span>~/Hangar</span></div></a>
    <button type="button" class="find">${ic("search")}<span>Go to…</span><kbd>${findKey(st.os)}</kbd></button>
    ${groups}
    <div class="foot"><span id="conn">${conn}</span><button type="button" class="btn sm" title="Capture an action item (c)">${ic("plus")}<span class="lbl">Capture</span><kbd>c</kbd></button></div>`);
}

/** The top bar: crumbs (last bold) and page chips on the right. */
export function top(crumbs, chips = "") {
  // #30: a Library page's crumbs name the Library.
  if (["Build", "Govern"].includes(crumbs[0]) && LIBRARY.some(([, label]) => label === crumbs[1])) crumbs = ["Build", "Library", ...crumbs.slice(1)];
  const n = crumbs.length;
  document.getElementById("crumb").innerHTML = v(join(crumbs.map((c, i) => (i === n - 1 ? html`<b>${c}</b>` : html`<a href="#">${c}</a><span class="faint">/</span>`)), " "));
  document.getElementById("ctx").innerHTML = v(chips);
}

/** Lay out the body: `split` (list + detail), `canvas` or `canvas-panel`. */
export function layout(shape = "split", { sel = false } = {}) {
  const body = document.getElementById("view");
  body.className = "body";
  if (shape !== "split") body.classList.add("canvas");
  if (shape === "canvas-panel") body.classList.add("side-panel");
  if (sel && shape === "split") body.classList.add("has-sel");
  body.innerHTML = `${shape === "split" ? '<div class="list"></div>' : ""}<div class="detail"></div>${shape === "canvas-panel" ? '<div class="panel"></div>' : ""}`;
  const put = (sel2) => (h) => { body.querySelector(sel2).innerHTML = v(h); };
  return { list: put(".list"), detail: put(".detail"), panel: put(".panel") };
}

// ---- small pieces every page uses ------------------------------------------------------

/** A relative time as the build renders it (`<time>`, full time on hover). */
export const ago = (text, suffix = "") => html`<time title="2026-12-15 14:05">${text}${suffix}</time>`;
export const at = (text) => html`<time>${text}</time>`;
/** The key hints under a list. */
export const keys = (pairs) => html`<div class="keys">${pairs.map(([k, l]) => html`<span>${k.split(" ").map((x) => html`<kbd>${x}</kbd>`)}${l}</span>`)}</div>`;
/** A disclosure card (`<details class="card fold">`), open or closed. */
export const fold = (title, aside, body, open = false) =>
  html`<details class="card fold"${raw(open ? " open" : "")}><summary class="h">${raw('<svg class="i" viewBox="0 0 24 24"><path d="M6 9l6 6 6-6"/></svg>')}<b>${title}</b><span class="muted">${aside}</span></summary>${body}</details>`;

// ---- overlays ----------------------------------------------------------------------------

const mainEl = () => document.getElementById("main");

/** A modal dialog, as page.js draws it. */
export function dialog(title, body, actions, { icon = "", wide = false } = {}) {
  mainEl().insertAdjacentHTML("beforeend", v(html`<div class="scrim"><div class="dialog${wide ? " wide" : ""}" role="dialog"><div class="dh">${icon ? ic(icon) : ""}${title}</div><div class="db">${body}</div><div class="actions">${actions}</div></div></div>`));
}
/** Cancel + a primary (or danger) button, the pair every dialog ends with. */
export const dialogActions = (label, { kind = "primary", icon = "" } = {}) => html`${btn("Cancel", { kind: "quiet" })}${btn(label, { kind, icon })}`;

/** Toasts, stacked bottom-right: `[[text, tone, link?]]`. */
export function toasts(list) {
  mainEl().insertAdjacentHTML("beforeend", v(html`<div class="toasts">${list.map(([text, tone = "ok", link]) => html`<div class="toast ${tone}">${ic(tone === "ok" ? "check" : tone === "bad" ? "x" : "info")}<span>${text}${link ? html` · <a class="lnk" href="#">${link}</a>` : ""}</span></div>`)}</div>`));
}

/** The command palette with a query and grouped results (`[group, icon, title, meta, marked?]`). */
export function palette(query, results) {
  let last = "";
  const rows = results.map(([g, i, title, meta], n) => {
    const head = g !== last ? html`<div class="pg">${g}</div>` : "";
    last = g;
    const t = query ? raw(v(title).replace(new RegExp(`(${query.split(/\s+/).join("|")})`, "ig"), "<mark>$1</mark>")) : title;
    return html`${head}<div class="pi${n === 0 ? " on" : ""}">${ic(i)}<span>${t}</span>${meta ? html`<span class="m">${meta}</span>` : ""}</div>`;
  });
  mainEl().insertAdjacentHTML("beforeend", v(html`<div class="scrim"><div class="pal" role="dialog"><div class="pin">${ic("search")}<input type="text" value="${query}" placeholder="Go to an automation, action item, run, skill or page…"></div><div class="pl">${rows}</div><div class="pf"><span><kbd>↑</kbd> <kbd>↓</kbd> move</span><span><kbd>↵</kbd> open</span><span><kbd>esc</kbd> close</span></div></div></div>`));
}

/** The paused-everything banner under the top bar. */
export function pausedBanner() {
  const b = document.getElementById("sys-banner");
  b.hidden = false;
  b.innerHTML = v(html`<div class="alert warn paused-banner">${ic("pause")}<div><b>Everything is paused.</b> Schedules and event sources will not fire; manual runs still work.</div><button type="button" class="btn sm">${ic("play")}Resume</button></div>`);
}

// ---- boot --------------------------------------------------------------------------------

export async function boot() {
  document.documentElement.dataset.theme = ctx.theme === "light" ? "light" : "dark";
  await loadViews();
  const page = VIEWS[ctx.view];
  if (!page) { document.body.innerHTML = `<p style="padding:20px">Unknown view ${ctx.view}</p>`; return; }
  const key = ctx.state || Object.keys(page.states)[0];
  const st = page.states[key];
  if (!st) { document.body.innerHTML = `<p style="padding:20px">Unknown state ${key}</p>`; return; }
  side(st.nav || page.nav || page.name, st);
  document.getElementById("status").innerHTML = v(html`<span>~/Hangar</span><span>v0.1.0</span><span>Design mockup · sample data</span>`);
  document.getElementById("theme-toggle").innerHTML = v(ic("theme"));
  document.getElementById("copy-link").innerHTML = v(ic("link"));
  st.render({ ...ctx, state: key });
  if (st.paused) pausedBanner();
  document.title = `${page.label} · ${st.label || key} — Hangar mockup`;
  document.documentElement.dataset.ready = "1";
}
