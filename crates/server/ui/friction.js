// The friction log, page side (#41): how much effort this page asks of its owner,
// recorded on this machine only.
//
// What it records: kinds, element ids (`inbox.approve`, built from the page's own
// markup, never its text), counts, durations from a monotonic clock, and
// a random id for this tab. What it never reads: what is typed, what a draft, item
// or search says, a file path. Keys are recorded only when they are one of the
// shortcut keys below and nothing is focused for typing.
//
// Events are batched and posted to the one local route, best effort: a failed post
// drops the batch, and a queue that is full drops new events. This module imports
// only `./api.js`: no other network path exists in it (a test keeps it so).

import { post } from "./api.js";

const SESSION = `tab-${[...crypto.getRandomValues(new Uint8Array(6))].map((b) => b.toString(16).padStart(2, "0")).join("")}`;
const T0 = performance.now();
const mono = () => Math.round(performance.now() - T0);

const MAX_QUEUE = 500;
const BATCH = 100;
const FLUSH_MS = 5000;
const SHORTCUTS = new Set("abcdefghijklmnopqrstuvwxyz0123456789?/".split("").concat(["enter", "escape", "arrowup", "arrowdown"]));
const QUIET_KEYS = new Set(["j", "k", "arrowup", "arrowdown", "escape", "?"]);

let queue = [];
let pausedUntil = 0;
let started = false;

/** An id from any string: letters, digits and `. _ : # -`, at most 64. Never text. */
const tag = (s) => String(s ?? "").replace(/[^A-Za-z0-9._:#-]/g, "-").slice(0, 64) || undefined;

/** The page the address names: `#/inbox/abc?x=1` is `inbox`. */
const viewOf = () => tag(((location.hash || "#/overview").slice(2).split(/[/?]/)[0]) || "overview") || "overview";
const draftOf = () => (/^#\/inbox\/([0-9a-f]{8,64})/.exec(location.hash) || [])[1];
/** An open batch of similar drafts (#45): its id is `group:<automation>:<action>`, never text. */
const groupOf = () => (/^#\/inbox\/(group:[A-Za-z0-9._:#-]+)/.exec(location.hash) || [])[1];

/** Queue one event. `fields`: element, entity, count, duration_ms, flag. */
export function record(kind, fields = {}) {
  if (queue.length >= MAX_QUEUE) return;
  const e = { kind, mono_ms: mono() };
  for (const [k, v] of Object.entries(fields)) if (v !== undefined && v !== null) e[k] = v;
  queue.push(e);
}

async function flush() {
  if (!queue.length || Date.now() < pausedUntil) return;
  const events = queue.splice(0, BATCH);
  try {
    const r = await post("/friction/events", { session: SESSION, events });
    // Recording is off: stop asking for a while. A batch that kept nothing (only refused kinds, a
    // write that failed) is no reason to stop.
    pausedUntil = r && r.enabled === false ? Date.now() + 10 * 60 * 1000 : 0;
  } catch { /* best effort: the batch is dropped */ }
  if (queue.length) flush();
}

// ---- what the page is showing ---------------------------------------------------

/** Recording was just switched on: ask again at once, and drop what was queued while it was off. */
export function resumeFriction() {
  pausedUntil = 0;
  queue = [];
}

let view = viewOf();
let viewSince = mono();
let viewActs = 0;
let seenAt = mono();
let actsSinceSeen = 0;
let current; // the draft the address names now
const seen = new Set();

function enterView() {
  const next = viewOf();
  if (next !== view) {
    record("view.leave", { element: view, duration_ms: mono() - viewSince, count: viewActs, flag: viewActs > 0 });
    view = next;
    viewSince = mono();
    viewActs = 0;
    record("view.enter", { element: view });
  }
  const draft = draftOf();
  const here = draft || groupOf();
  // Every arrival at a draft (or a batch) restarts the clock for deciding it, a return to one seen earlier too;
  // "seen" is recorded the first time only, and only for a draft.
  if (here && here !== current) {
    seenAt = mono();
    actsSinceSeen = 0;
    if (draft && !seen.has(draft)) {
      seen.add(draft);
      record("draft.seen", { entity: draft });
    }
  }
  current = here;
}

// ---- what was pressed -----------------------------------------------------------

/** An id for what was pressed, from the page's own markup: `data-fx`, an id, the first data attribute's name, or the kind of element. */
function elementOf(target) {
  const el = target.closest?.("[data-fx], [data-act], button, a, [role=button], [role=tab], summary, label, select, tr[data-href], .row");
  if (!el) return undefined;
  if (el.dataset.fx) return tag(el.dataset.fx);
  if (el.dataset.act) return tag(`${view}.act-${el.dataset.act}`);
  if (el.id) return tag(`${view}.${el.id}`);
  const key = Object.keys(el.dataset).find((k) => !["id", "href", "i", "copy", "remove"].includes(k));
  if (key) return tag(`${view}.${key.toLowerCase()}`);
  return tag(`${view}.${el.matches(".row") ? "row" : el.tagName.toLowerCase()}`);
}

/** Moving about the page (the sidebar, links, breadcrumbs) is not acting on it. */
const navigating = (target) => !!target.closest?.(".side, #subnav, .crumb, a[href^='#/'], tr[data-href]");

let lastClick = { element: "", at: 0, n: 0 };
let lastFailed = { element: "", at: 0 };
let lastError = { kind: "", at: 0 };

function onClick(e) {
  const element = elementOf(e.target);
  if (!element) return;
  const now = performance.now();
  record("click", { element });
  if (!navigating(e.target)) { viewActs++; actsSinceSeen++; }
  // Three or more on one target within a second.
  lastClick = lastClick.element === element && now - lastClick.at < 1000 ? { element, at: now, n: lastClick.n + 1 } : { element, at: now, n: 1 };
  if (lastClick.n === 3) record("rage.click", { element });
  // The same action tried again soon after it failed.
  if (lastFailed.element === element && now - lastFailed.at < 30000) { record("retry", { element }); lastFailed = { element: "", at: 0 }; }
  lastClick.pending = true;
}

const typing = (el) => el && (el.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName));

function onKey(e) {
  if (e.metaKey || e.ctrlKey || e.altKey || typing(document.activeElement)) return;
  const k = String(e.key || "").toLowerCase();
  if (!SHORTCUTS.has(k)) return;
  if (k === "?") record("help.open");
  record("key", { element: tag(`${view}.key-${k}`) });
  if (!QUIET_KEYS.has(k) && !document.querySelector(".scrim")) { viewActs++; actsSinceSeen++; }
}

// ---- dialogs, toasts and the palette ---------------------------------------------

let dialogOpened = 0;
let dialogAnswered = false;
let palette = null;

function watch(records) {
  for (const r of records) {
    for (const n of r.addedNodes) {
      if (n.nodeType !== 1) continue;
      if (n.matches(".scrim") && n.querySelector(".pal")) {
        palette = { at: performance.now(), typed: false, empty: false, results: 0 };
        record("palette.open");
      } else if (n.matches(".scrim")) {
        dialogOpened = performance.now();
        dialogAnswered = false;
        record("dialog.open", { element: tag(`${view}.dialog`) });
      } else if (n.matches(".toast.bad")) {
        const recent = performance.now() - lastError.at < 3000 ? lastError.kind : "local";
        record("toast.error", { element: tag(recent) });
        if (lastClick.pending && performance.now() - lastClick.at < 3000) lastFailed = { element: lastClick.element, at: performance.now() };
      }
    }
    for (const n of r.removedNodes) {
      if (n.nodeType !== 1 || !n.matches(".scrim")) continue;
      if (n.querySelector(".pal")) {
        if (palette?.typed) record("search.used", { flag: palette.empty, count: palette.results, duration_ms: Math.round(performance.now() - palette.at) });
        palette = null;
      } else {
        record("dialog.close", { element: tag(`${view}.dialog`), duration_ms: Math.round(performance.now() - dialogOpened), flag: dialogAnswered });
      }
    }
  }
}

/** Typing in the palette is only counted: its text is never read. */
function onInput(e) {
  if (!palette || !e.target.closest?.(".pal")) return;
  palette.typed = true;
  queueMicrotask(() => {
    const pal = document.querySelector(".pal");
    palette.results = pal ? pal.querySelectorAll(".pi").length : 0;
    palette.empty = !!pal?.querySelector(".empty");
  });
}

function onDialogAnswer(e) {
  const b = e.target.closest?.(".dialog [data-act]");
  if (b && !["no", "cancel"].includes(b.dataset.act)) dialogAnswered = true;
}

// ---- API answers: error kinds and decisions ---------------------------------------

const KINDS = { 400: "invalid", 403: "forbidden", 404: "not_found", 409: "conflict", 422: "invalid" };

/** Called by the API client after each request: `status` 0 is no answer at all. */
export function noteRequest(path, method, status) {
  if (path.startsWith("/friction")) return;
  if (status === 0 || status >= 400) {
    lastError = { kind: status === 0 ? "network" : KINDS[status] || (status >= 500 ? "server" : "other"), at: performance.now() };
    return;
  }
  const m = method === "POST" && /^\/drafts\/([0-9a-f]+)\/(approve|reject|send-now)$/.exec(path);
  if (m) {
    record("decision.input", { entity: m[1], count: actsSinceSeen, duration_ms: mono() - seenAt });
    record("decision.page", { entity: m[1], duration_ms: mono() - viewSince });
    actsSinceSeen = 0;
    seenAt = mono();
  }
}

/** A batch was decided (#45): one decision.input per decided draft, the batch's keys and time shared out
 *  between them (rounded up), so time and keys per draft compare with drafts decided one at a time. */
export function noteBatch(ids) {
  if (!ids.length) return;
  const count = Math.ceil(actsSinceSeen / ids.length);
  const duration_ms = Math.round((mono() - seenAt) / ids.length);
  for (const entity of ids) record("decision.input", { entity, count, duration_ms });
  actsSinceSeen = 0;
  seenAt = mono();
}

// ---- start ----------------------------------------------------------------------

/** Begin recording (once, after the page has a session). */
export function startFriction() {
  if (started) return;
  started = true;
  record("view.enter", { element: view });
  enterView();
  window.addEventListener("hashchange", enterView);
  document.addEventListener("click", (e) => { onDialogAnswer(e); onClick(e); }, true);
  document.addEventListener("keydown", onKey, true);
  document.addEventListener("input", onInput, true);
  const main = document.querySelector(".main");
  if (main) new MutationObserver(watch).observe(main, { childList: true, subtree: true });
  // Back and forward: where the browser says which way it went; elsewhere, any step along history counts as back.
  if (window.navigation) {
    window.navigation.addEventListener("navigate", (e) => {
      if (e.navigationType !== "traverse") return;
      record(e.destination.index < window.navigation.currentEntry.index ? "nav.back" : "nav.forward");
    });
  } else {
    window.addEventListener("popstate", () => record("nav.back"));
  }
  setInterval(flush, FLUSH_MS);
  document.addEventListener("visibilitychange", () => { if (document.visibilityState === "hidden") flush(); });
}

/** Send what is queued now (the walkthrough and Settings use it). */
export const flushFriction = flush;
