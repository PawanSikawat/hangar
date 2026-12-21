// The toast after a Verify safety check ends (AI tools page): pure, so a test can run it.
//
// A toast only for a check that actually just finished for the version installed now: the stored
// record changed since the page last looked (`knownAt`, the record's time) and is for the
// installed version (`verified_current`). A tool that updated (an old-version record) or an agents
// change that is not a check (saving model defaults) says nothing. A pass whose hard-link line did
// not run is not a failure: it needs Verify safety again.

/** `a` is an AgentStatus from `/agents`; `knownAt` the record time the page last saw for it (or undefined). */
export function verifyToast(a, knownAt) {
  const ver = a?.verification;
  if (!ver || a.verifying || !a.verified_current || ver.at === knownAt) return null;
  if (a.verification_trusted) return { text: `${a.name} verified: every safety check passed`, kind: "ok" };
  if (ver.passed) return { text: `${a.name} passed, but its hard-link check did not run: press Verify safety again`, kind: "warn" };
  return { text: `${a.name} failed a safety check; Hangar will not run it until this passes`, kind: "bad" };
}
