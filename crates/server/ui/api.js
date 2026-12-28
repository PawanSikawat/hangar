// The API client. Every request carries this browser's session token
// (`X-Hangar-Token`, from `hangar open`; see crates/engine/src/authority.rs),
// and every request that changes something also carries `X-Hangar: 1` (the
// server refuses it otherwise; see crates/server/src/guard.rs).

import { noteRequest } from "./friction.js";

export class ApiError extends Error {
  constructor(status, message, auth = false, kind = null) {
    super(message || `HTTP ${status}`);
    this.status = status;
    this.auth = auth;
    // Why a step of Change… refused, in a word from the server (`stale`, `no_load`, …); never read from the message.
    this.kind = kind;
  }
}

// The token lives in this origin's storage: an origin includes the port, so
// another local server never sees it (a cookie would go to every port).
const KEY = "hangar.token";

/** This browser's session token, or "". */
export function token() {
  try { return localStorage.getItem(KEY) || ""; } catch { return ""; }
}

function keep(t) {
  try { if (t) localStorage.setItem(KEY, t); else localStorage.removeItem(KEY); } catch { /* this page only */ }
}

const changedHandlers = new Set();
/** What to do when the server refuses a decision because the item changed since it was drawn (#62): draw it again.
 *  Returns what undoes it. */
export function whenChanged(fn) { changedHandlers.add(fn); return () => changedHandlers.delete(fn); }

let lockedHandler = null;
/** What to do when the server says this page has no session. */
export function whenLocked(fn) { lockedHandler = fn; }

/**
 * `seen`: the fingerprint of the item the owner decided on, as it was drawn (#62). The server compares it
 * with the item's current one and decides nothing if it changed, or if none is sent.
 */
export async function api(path, opts = {}) {
  const write = (opts.method || "GET") !== "GET";
  if (write) writes++;
  try {
    return await request(path, opts);
  } finally {
    if (write && --writes === 0) for (const f of idleCallbacks.splice(0)) f();
  }
}

let writes = 0;
const idleCallbacks = [];
/** Whether a change (any request that is not a read) is still waiting for its answer. */
export const writesOutstanding = () => writes > 0;
/** Run `fn` once no change is outstanding (now, if none is). Returns what cancels it, for a view that is left meanwhile. */
export function afterWrites(fn) {
  if (writes === 0) { fn(); return () => {}; }
  idleCallbacks.push(fn);
  return () => { const i = idleCallbacks.indexOf(fn); if (i >= 0) idleCallbacks.splice(i, 1); };
}

async function request(path, { method = "GET", body, seen }) {
  const headers = {};
  if (seen) headers["X-Hangar-Seen"] = seen;
  const t = token();
  if (t) headers["X-Hangar-Token"] = t;
  if (method !== "GET") headers["X-Hangar"] = "1";
  if (body !== undefined) headers["Content-Type"] = "application/json";
  let resp;
  try {
    resp = await fetch(`/api${path}`, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) });
  } catch (e) {
    noteRequest(path, method, 0);
    throw e;
  }
  noteRequest(path, method, resp.status);
  if (resp.status === 204) return null;
  const text = await resp.text();
  let data = null;
  try { data = text ? JSON.parse(text) : null; } catch { data = null; }
  if (!resp.ok) {
    const auth = resp.status === 403 && data?.auth === true;
    if (auth && path !== "/session") { keep(""); lockedHandler?.(); }
    if (resp.status === 409 && /changed since you looked/.test(data?.error || "")) for (const h of [...changedHandlers]) h();
    throw new ApiError(resp.status, (data && data.error) || text || resp.statusText, auth, (data && data.kind) || null);
  }
  return data;
}

export const post = (path, body, seen) => api(path, { method: "POST", body, seen });
export const patchJson = (path, body) => api(path, { method: "PATCH", body });
export const del = (path) => api(path, { method: "DELETE" });
export const put = (path, body) => api(path, { method: "PUT", body });

/**
 * At startup: trade a one-time code from `hangar open` (in the URL fragment,
 * which never reaches a server) for a session token, then say whether this
 * page holds a live session. `expired` means a code was there but did not work.
 */
export async function signIn() {
  const m = /^#auth=([0-9a-f]{1,128})(?:&to=(inbox|items|settings))?$/.exec(location.hash);
  let expired = false;
  if (m) {
    // Drop the code from the address bar and history before anything else.
    history.replaceState(null, "", `${location.pathname}${location.search}#/${m[2] || "overview"}`);
    try {
      keep((await post("/session", { code: m[1] })).token);
    } catch {
      expired = true;
    }
  }
  if (!token()) return { authed: false, expired };
  try {
    const s = await api("/session");
    if (!s.authed) keep("");
    return { authed: s.authed, expired };
  } catch {
    // Hangar is not answering: keep the token and let the page show it is offline.
    return { authed: true, expired };
  }
}

/** Sign every browser out, this one included. */
export async function signOutEverywhere() {
  const r = await post("/sessions/rotate");
  keep("");
  return r;
}
