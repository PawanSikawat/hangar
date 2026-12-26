// Live updates. The server sends `{kind, id}` whenever a record changes; views
// subscribe to the kinds they show and refetch (debounced), so the screen stays
// current without polling.
//
// All Hangar tabs share one connection: browsers allow only six per address,
// and a tab holding one each would leave new tabs stuck loading. One tab (the
// holder of the "hangar-live" Web Lock) keeps the EventSource open and passes
// every message to the others over a BroadcastChannel; when that tab closes,
// another takes the lock and the connection over.

import { token } from "./api.js";
import { coalescer } from "./coalesce.js";

const handlers = new Set();
let source = null;
let started = false;
let connected = false;
const statusListeners = new Set();
const channel = typeof BroadcastChannel === "function" ? new BroadcastChannel("hangar-live") : null;

function emit(change) {
  for (const h of handlers) {
    if (!h.kinds || h.kinds.includes(change.kind)) h.schedule(change);
  }
}

/** Open the one connection (in the tab that leads) and pass messages on. */
function lead() {
  // EventSource cannot send headers: the token goes in the query, on this one route only.
  source = new EventSource(`/api/events?token=${encodeURIComponent(token())}`);
  source.addEventListener("change", (e) => {
    try {
      const change = JSON.parse(e.data);
      emit(change);
      channel?.postMessage({ change });
    } catch { /* ignore malformed */ }
  });
  source.addEventListener("resync", () => { emit({ kind: "*", id: null }); channel?.postMessage({ change: { kind: "*", id: null } }); });
  source.onopen = () => { setConnected(true); channel?.postMessage({ connected: true }); };
  source.onerror = () => { setConnected(false); channel?.postMessage({ connected: false }); };
}

/** Every view refetches, as after a lost connection: what was drawn is no longer what is there (#62). */
export function resync() {
  emit({ kind: "*", id: null });
}

export function startLive() {
  if (started) return;
  started = true;
  if (!channel || !navigator.locks) { lead(); return; }
  channel.onmessage = (e) => {
    if (e.data?.hello) {
      // A new tab asks how things stand; only the leader answers.
      if (source) channel.postMessage({ connected });
      return;
    }
    if (source) return; // the leader hears the server itself
    if (e.data?.change) emit(e.data.change);
    if (typeof e.data?.connected === "boolean") setConnected(e.data.connected);
  };
  // Followers learn the current state from the leader.
  channel.postMessage({ hello: true });
  // Hold the lock for as long as this tab lives; the request resolves only when
  // the current leader goes away.
  navigator.locks.request("hangar-live", () => new Promise(() => lead()));
}

function setConnected(v) {
  if (connected === v) return;
  connected = v;
  statusListeners.forEach((f) => f(v));
  if (v) emit({ kind: "*", id: null });
}

export const onConnection = (f) => { statusListeners.add(f); f(connected); return () => statusListeners.delete(f); };

/** Call `fn(change)` (at most every `ms`) when a change of one of `kinds` arrives. If several different
 *  changes came in the window, `change` is `{ kind: "*", id: null, changes }`: a handler that tests
 *  `c.id`/`c.kind` for its open record then refetches rather than miss one. `"*"` changes (reconnects)
 *  reach every subscriber. Returns `stop()`. */
export function onChange(kinds, fn, ms = 250) {
  const c = coalescer(fn, ms);
  const h = { kinds: kinds ? [...kinds, "*"] : null, schedule: c.add };
  handlers.add(h);
  return () => { c.stop(); handlers.delete(h); };
}
