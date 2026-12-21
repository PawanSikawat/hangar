// The toast after a Verify safety check ends (AI tools page): pure, so a test can run it.
//
// A toast only for a check that actually just finished for the version installed now: the stored
// record changed since the page last looked (`knownAt`, the record's time) and is for the
// installed version (`verified_current`). A tool that updated (an old-version record) or an agents
// change that is not a check (saving model defaults) says nothing. A pass whose hard-link line did
// not run is not a failure: it needs Verify safety again.

/** What the page knows about each tool's record time, and which toasts a fresh `/agents` list earns.
 *  `known` is a Map of tool id to record time, or `null` when there is no baseline yet (the first
 *  fetch failed): then the list only seeds it and nothing toasts, since nothing says what changed.
 *  Every tool whose record changed gets its own toast (changes arrive debounced, so two tools can
 *  finish in one window, and a reconnect carries no tool at all); `newKnown` is decided after all of
 *  them. Returns `{ toasts, known }`. */
export function reconcile(known, agents) {
  // A tool still verifying keeps its old known time: the record is saved (and announced) while the
  // flag is still set, so recording the new time now would absorb the toast for good.
  const next = new Map(agents.map((a) => [a.id, a.verifying && known?.has(a.id) ? known.get(a.id) : a.verification?.at]));
  if (!known) return { toasts: [], known: next };
  const toasts = agents.map((a) => verifyToast(a, known.get(a.id))).filter(Boolean);
  return { toasts, known: next };
}

/** Run `fn` one at a time: a call while one is running waits and, with others that arrive meanwhile,
 *  becomes one more run with the latest arguments. The page's change handler is called without
 *  waiting for the previous run, and two overlapping fetches could finish out of order and move
 *  `known` backwards. */
export function serialized(fn) {
  let running = false;
  let queued = null;
  const run = async (args) => {
    running = true;
    try {
      await fn(...args);
    } finally {
      running = false;
    }
    if (queued) {
      const next = queued;
      queued = null;
      await run(next);
    }
  };
  return (...args) => {
    if (running) {
      queued = args;
      return Promise.resolve();
    }
    return run(args);
  };
}

/** `a` is an AgentStatus from `/agents`; `knownAt` the record time the page last saw for it (or undefined). */
export function verifyToast(a, knownAt) {
  const ver = a?.verification;
  if (!ver || a.verifying || !a.verified_current || ver.at === knownAt) return null;
  if (a.verification_trusted) return { text: `${a.name} verified: every safety check passed`, kind: "ok" };
  if (ver.passed) return { text: `${a.name} passed, but its hard-link check did not run: press Verify safety again`, kind: "warn" };
  return { text: `${a.name} failed a safety check; Hangar will not run it until this passes`, kind: "bad" };
}
