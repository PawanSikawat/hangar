// The shell: grouped sidebar with counts, top bar (crumbs, page chips, theme,
// link), status line, quick capture and the global shortcuts.
//
// The sidebar is data: add a page by adding a row to NAV and a route in app.js.

import { api, post } from "./api.js";
import { html, raw, ic, v, join } from "./components.js";
import { openPalette, configurePalette } from "./palette.js";
import { dialog, toast, globalKeys } from "./page.js";
import { navigate } from "./router.js";
import { onConnection } from "./live.js";
import { setPausedAll } from "./pause.js";
import { copyText, pref } from "./utils.js";
import { awayBanner, whenText } from "./away.js";
import { wireAway } from "./away-actions.js";
import { findKey, loadOs, saveKey } from "./oswords.js";

// [group, [[key, icon, label, hash, badge?]]]
export const NAV = [
  ["Work", [
    ["overview", "home", "Overview", "#/overview"],
    ["inbox", "inbox", "Inbox", "#/inbox", "inbox"],
    ["items", "todo", "Action items", "#/items", "items_mine"],
    ["runs", "runs", "Runs", "#/runs", "runs_active"],
  ]],
  ["Build", [
    ["automations", "bot", "Automations", "#/automations", "automations"],
    ["library", "book", "Library", "#/library"],
  ]],
  ["Govern", [
    ["health", "pulse", "Health", "#/health", "automations_unhealthy"],
    ["audit", "audit", "Audit log", "#/audit"],
    ["alerts", "bell", "Alerts", "#/alerts"],
  ]],
  ["App", [
    ["agents", "sparkle", "AI tools", "#/agents"],
    ["settings", "settings", "Settings", "#/settings"],
  ]],
];

const LOGO = raw('<svg class="logo" viewBox="0 0 32 32" width="30" height="30" aria-hidden="true"><rect class="tile" width="32" height="32" rx="8"/><path class="mk" d="M7 23V15a9 9 0 0 1 18 0v8" fill="none" stroke-width="2.4" stroke-linecap="round"/><path class="mk" d="M12 23v-5h8v5" fill="none" stroke-width="2.4" stroke-linejoin="round"/><path class="mk" d="M5 23h22" stroke-width="2.4" stroke-linecap="round"/></svg>');

function renderSide() {
  const collapsed = new Set(pref.get("nav.collapsed", []));
  const groups = NAV.map(([g, items]) => html`<div class="grp${collapsed.has(g) ? " closed" : ""}" data-group="${g}"><h6 role="button" tabindex="0" aria-expanded="${String(!collapsed.has(g))}">${g} ${ic("chev")}</h6>${items.map(([key, i, label, hash]) =>
    html`<a class="nav" id="nav-${key}" href="${hash}" data-route="${hash}" title="${label}">${ic(i)}<span class="lbl">${label}</span><span class="n" hidden></span></a>`)}</div>`);
  const side = document.getElementById("side");
  side.innerHTML = v(html`
    <a class="ws" href="#/overview" title="Hangar">${LOGO}<div><b>Hangar</b><span id="home-path">local</span></div></a>
    <button type="button" class="find" id="find">${ic("search")}<span>Go to…</span><kbd>${findKey()}</kbd></button>
    ${groups}
    <div class="foot"><span id="conn"><span class="dot"></span><span class="lbl">live</span></span><button type="button" class="btn sm" id="capture-btn" title="Capture an action item (c)">${ic("plus")}<span class="lbl">Capture</span><kbd>c</kbd></button></div>`);
  side.querySelector("#find").onclick = () => openPalette();
  side.querySelector("#capture-btn").onclick = () => capture();
  side.querySelectorAll(".grp h6").forEach((h) => {
    const toggle = () => {
      const grp = h.parentElement;
      const closed = !grp.classList.contains("closed");
      grp.classList.toggle("closed", closed);
      h.setAttribute("aria-expanded", String(!closed));
      const set = new Set(pref.get("nav.collapsed", []));
      if (closed) set.add(grp.dataset.group); else set.delete(grp.dataset.group);
      pref.set("nav.collapsed", [...set]);
    };
    h.onclick = toggle;
    h.onkeydown = (e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); toggle(); } };
  });
}

// #30: Skills, Knowledge, Guidelines, Actions and Connectors are one sidebar
// entry, Library, with a tab strip under the top bar; their routes stay.
export const LIBRARY = [
  ["skills", "book", "Skills", "#/skills"],
  ["knowledge", "layers", "Knowledge", "#/knowledge"],
  ["guidelines", "compass", "Guidelines", "#/guidelines"],
  ["actions", "send", "Actions", "#/actions"],
  ["connectors", "plug", "Connectors", "#/connectors"],
];
let libCounts = null;
let libDrawn = "";

/** The Library tab to open: the last one used, if it still exists. */
export function libraryHash() {
  const key = pref.get("library.tab", "skills");
  return (LIBRARY.find(([k]) => k === key) || LIBRARY[0])[3];
}

/** Crumbs for a Library page: Build / Library / <tab> / …rest. */
export function libCrumbs(tab, ...rest) {
  const t = LIBRARY.find(([k]) => k === tab) || LIBRARY[0];
  return ["Build", { label: "Library", href: libraryHash() }, rest.length ? { label: t[2], href: t[3] } : t[2], ...rest];
}

function libTab(top) {
  return LIBRARY.find(([, , , hash]) => hash === top) || null;
}

function entryFor(path) {
  const top = "#/" + (path.split("/")[1] || "overview");
  const tab = libTab(top);
  if (tab) return { group: "Build", key: "library", label: tab[2], hash: "#/library", tab: tab[0] };
  for (const [group, items] of NAV) for (const [key, , label, hash] of items) if (hash === top) return { group, key, label, hash };
  return null;
}

/** The tab strip under the top bar: shown on the five Library pages only. */
function renderSubnav(entry) {
  const el = document.getElementById("subnav");
  if (!el) return;
  const on = !!entry?.tab && !document.body.dataset.locked;
  el.hidden = !on;
  if (!on) { el.innerHTML = ""; libDrawn = ""; return; }
  pref.set("library.tab", entry.tab);
  const nav = document.getElementById("nav-library");
  if (nav) nav.href = libraryHash();
  // Rebuilt only when the tab or a count changed, so a focused tab keeps focus.
  const drawn = `${entry.tab}|${JSON.stringify(libCounts)}`;
  if (drawn === libDrawn) return;
  libDrawn = drawn;
  el.innerHTML = v(html`${LIBRARY.map(([key, , label, hash]) => {
    const n = libCounts ? libCounts[key] : null;
    return html`<a class="sub${key === entry.tab ? " on" : ""}" id="lib-${key}" href="${hash}"${raw(key === entry.tab ? ' aria-current="page"' : "")}>${label}${n != null ? html`<span class="n">${n}</span>` : ""}</a>`;
  })}`);
}

/** Follow the route: active nav item, default crumbs and title, clear page chips. */
export function syncShell() {
  const h = location.hash || "#/overview";
  const path = h.split("?")[0];
  const entry = entryFor(path);
  document.querySelectorAll(".nav[data-route]").forEach((a) => {
    const on = !!entry && a.dataset.route === entry.hash;
    a.classList.toggle("on", on);
    if (on) a.setAttribute("aria-current", "page"); else a.removeAttribute("aria-current");
  });
  setCrumbs(entry ? (entry.tab ? libCrumbs(entry.tab) : [entry.group, entry.label]) : ["Not found"]);
  const libNav = document.getElementById("nav-library");
  if (libNav) libNav.href = libraryHash();
  renderSubnav(entry);
  setContext("");
}

/** Top-bar crumbs: strings or `{label, href}`; the last is bold. */
export function setCrumbs(parts) {
  const el = document.getElementById("crumb");
  const n = parts.length;
  el.innerHTML = v(join(parts.map((p, i) => {
    const label = typeof p === "string" ? p : p.label;
    if (i === n - 1) return html`<b title="${label}">${label}</b>`;
    return p.href ? html`<a href="${p.href}">${label}</a><span class="faint">/</span>` : html`${label}<span class="faint">/</span>`;
  }), " "));
  const last = parts[n - 1];
  document.title = `${typeof last === "string" ? last : last.label} · Hangar`;
}

/** Page chips at the right of the top bar. */
export function setContext(markup) {
  document.getElementById("ctx").innerHTML = v(markup || "");
}

/** Sidebar counts from the overview endpoint. */
export async function refreshBadges() {
  let o;
  try { o = await api("/overview"); } catch { return; }
  if (o.library && JSON.stringify(o.library) !== JSON.stringify(libCounts)) {
    libCounts = o.library;
    renderSubnav(entryFor((location.hash || "#/overview").split("?")[0]));
  }
  for (const [, items] of NAV) {
    for (const [key, , , , field] of items) {
      const el = document.querySelector(`#nav-${key} .n`);
      if (!el || !field) continue;
      const n = o[field] || 0;
      el.hidden = !n;
      el.textContent = String(n);
      el.classList.toggle("hot", (key === "inbox" || key === "health") && n > 0);
    }
  }
  const banner = document.getElementById("sys-banner");
  banner.hidden = !o.paused_all && !o.away;
  // Away mode (#71) is shown on every page, with its own two buttons (wired once, on the banner itself).
  const away = o.away ? awayBanner({ until_when: whenText(o.away.until), critical_through: o.away.critical_through, episode: o.away.episode }) : "";
  const paused = o.paused_all ? html`<div class="alert warn paused-banner">${ic("pause")}<div><b>Everything is paused.</b> Schedules and event sources will not fire; manual runs still work.</div><button type="button" class="btn sm" id="resume-all">${ic("play")}Resume</button></div>` : "";
  banner.innerHTML = v(html`${paused}${away}`);
  if (o.paused_all) banner.querySelector("#resume-all").onclick = () => setPausedAll(false, { post, toast, refreshBadges });
  if (!banner.dataset.wired) {
    banner.dataset.wired = "1";
    wireAway(banner, refreshBadges);
  }
}

/** Quick capture: free text becomes an action item that the AI tool triages. */
export async function capture(prefill = "") {
  const os = await loadOs();
  const r = await dialog(
    "Capture an action item",
    html`<div class="capture"><textarea name="text" placeholder="Tell Sam the brief is ready, by Friday" spellcheck="true">${prefill}</textarea></div><div class="muted">The first line is the title; anything after is detail. Your AI tool suggests the owner, priority, tags and steps. <kbd>${saveKey(os)}</kbd> to save.</div>`,
    html`<button type="button" class="btn quiet" data-act="cancel">Cancel</button><button type="button" class="btn primary" data-act="save">Capture</button>`,
    {
      icon: "plus",
      onOpen: (el) => el.querySelector("textarea").addEventListener("keydown", (e) => {
        if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) { e.preventDefault(); el.querySelector('[data-act="save"]').click(); }
      }),
    },
  );
  if (!r || r.act !== "save" || !r.values.text.trim()) return;
  try {
    const item = await post("/items/capture", { text: r.values.text });
    toast("Captured; triaging it", "ok", { href: `#/items/${item.id}`, label: "Open" });
  } catch (e) {
    toast(`Couldn’t capture: ${e.message}`, "bad");
  }
}

function applyTheme(t) {
  document.documentElement.dataset.theme = t;
  pref.set("theme", t);
}

export async function installShell() {
  renderSide();
  applyTheme(pref.get("theme", "auto"));
  document.getElementById("theme-toggle").innerHTML = v(ic("theme"));
  document.getElementById("theme-toggle").onclick = () => {
    const order = ["auto", "light", "dark"];
    const next = order[(order.indexOf(document.documentElement.dataset.theme) + 1) % order.length];
    applyTheme(next);
    toast(`Theme: ${next}`, "info");
  };
  document.getElementById("copy-link").innerHTML = v(ic("link"));
  document.getElementById("copy-link").onclick = async () => { await copyText(location.href); toast("Link copied"); };
  onConnection((ok) => {
    if (document.body.dataset.locked) return; // the locked page says "signed out"
    const c = document.getElementById("conn");
    c.innerHTML = v(html`<span class="${ok ? "dot" : "dot bad"}"></span><span class="lbl">${ok ? "live" : "reconnecting"}</span>`);
    c.title = ok ? "Live updates connected" : "Reconnecting to Hangar…";
  });
  configurePalette({
    pages: [
      ...NAV.flatMap(([group, items]) => items.map(([, icon, label, hash]) => ({ group: "Pages", icon, title: label, meta: group, go: hash }))),
      ...LIBRARY.map(([, icon, label, hash]) => ({ group: "Pages", icon, title: label, meta: "Library", go: hash })),
    ],
    actions: [
      { group: "Actions", icon: "plus", title: "Capture an action item", meta: "c", run: () => capture() },
      { group: "Actions", icon: "pause", title: "Pause every trigger", run: () => setPausedAll(true, { post, toast, refreshBadges }) },
      { group: "Actions", icon: "play", title: "Resume every trigger", run: () => setPausedAll(false, { post, toast, refreshBadges }) },
      { group: "Actions", icon: "refresh", title: "Reload definitions from disk", run: async () => { const r = await post("/reload"); toast(`Reloaded: ${r.automations} automation(s), ${r.problems.length} problem(s)`, r.problems.length ? "warn" : "ok"); } },
      { group: "Actions", icon: "pulse", title: "Re-run every health check", run: () => navigate("#/health?recheck=1") },
    ],
  });
  globalKeys({
    c: () => capture(),
    g: () => openPalette(),
    "?": async () => toast(`j/k move · ↵ open · c capture · ${findKey(await loadOs())} go to · on items: d done, s status, 1–3 priority, x drop, t triage`, "info"),
  });
  try {
    const meta = await api("/meta");
    if (typeof meta.os === "string") {
      await loadOs(async () => meta);
      const key = document.querySelector("#find kbd");
      if (key) key.textContent = findKey(meta.os);
    }
    // Without a session the answer is only the version (#40 Y4-F06).
    if (meta.home) document.getElementById("home-path").textContent = meta.home.replace(/^\/Users\/[^/]+/, "~");
    document.getElementById("status").innerHTML = v(html`${meta.home ? html`<span>${meta.home}</span>` : ""}<span>v${meta.version}</span>`);
  } catch { /* offline: the page still renders */ }
}
