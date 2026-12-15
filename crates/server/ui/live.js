// Live updates. The server sends `{kind, id}` whenever a record changes; views
// subscribe to the kinds they show and refetch (debounced), so the screen stays
// current without polling.

const handlers = new Set();
let source = null;
let connected = false;
const statusListeners = new Set();

function emit(change) {
  for (const h of handlers) {
    if (!h.kinds || h.kinds.includes(change.kind)) h.schedule(change);
  }
}

export function startLive() {
  if (source) return;
  source = new EventSource("/api/events");
  source.addEventListener("change", (e) => {
    try { emit(JSON.parse(e.data)); } catch { /* ignore malformed */ }
  });
  source.addEventListener("resync", () => emit({ kind: "*", id: null }));
  source.onopen = () => setConnected(true);
  source.onerror = () => setConnected(false);
}

function setConnected(v) {
  if (connected === v) return;
  connected = v;
  statusListeners.forEach((f) => f(v));
  if (v) emit({ kind: "*", id: null });
}

export const onConnection = (f) => { statusListeners.add(f); f(connected); return () => statusListeners.delete(f); };

/** Call `fn(change)` (at most every `ms`) when a change of one of `kinds` arrives.
 *  `"*"` changes (reconnects) reach every subscriber. Returns `stop()`. */
export function onChange(kinds, fn, ms = 250) {
  let timer = null;
  let last = null;
  const h = {
    kinds: kinds ? [...kinds, "*"] : null,
    schedule(change) {
      last = change;
      if (timer) return;
      timer = setTimeout(() => { timer = null; fn(last); }, ms);
    },
  };
  handlers.add(h);
  return () => { clearTimeout(timer); handlers.delete(h); };
}
