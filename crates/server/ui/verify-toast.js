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
  const next = new Map(agents.map((a) => [a.id, a.verification?.at]));
  if (!known) return { toasts: [], known: next };
  const toasts = agents.map((a) => verifyToast(a, known.get(a.id))).filter(Boolean);
  return { toasts, known: next };
}

/** `a` is an AgentStatus from `/agents`; `knownAt` the record time the page last saw for it (or undefined). */
export function verifyToast(a, knownAt) {
  const ver = a?.verification;
  if (!ver || a.verifying || !a.verified_current || ver.at === knownAt) return null;
  if (a.verification_trusted) return { text: `${a.name} verified: every safety check passed`, kind: "ok" };
  if (ver.passed) return { text: `${a.name} passed, but its hard-link check did not run: press Verify safety again`, kind: "warn" };
  return { text: `${a.name} failed a safety check; Hangar will not run it until this passes`, kind: "bad" };
}
