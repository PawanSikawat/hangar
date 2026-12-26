// Batching for live updates (live.js): a handler hears at most once per window, but of every
// change that arrived in it, never just the newest (R04-F005).

/** One change standing for a window: the change itself when the window held only one (or the same one
 *  repeated), else a `*` change (every view refetches, as after a reconnect) carrying them all in `changes`. */
export function merge(changes) {
  const first = changes[0];
  if (changes.every((c) => c.kind === first.kind && c.id === first.id)) return first;
  return { kind: "*", id: null, changes };
}

/** A scheduler: `add(change)` starts the window; when it ends `fn(merge(everything since))` runs once.
 *  `setTimer`/`clearTimer` are injectable for tests. */
export function coalescer(fn, ms, setTimer = setTimeout, clearTimer = clearTimeout) {
  let timer = null;
  let pending = [];
  return {
    add(change) {
      pending.push(change);
      if (timer) return;
      timer = setTimer(() => {
        timer = null;
        const batch = pending;
        pending = [];
        fn(merge(batch));
      }, ms);
    },
    stop() { clearTimer(timer); timer = null; pending = []; },
  };
}
