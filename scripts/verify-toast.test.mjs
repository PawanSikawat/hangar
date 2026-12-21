// Self-test for the AI tools page's verify toast (ui/verify-toast.js): `node --test scripts/`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { verifyToast } from "../crates/server/ui/verify-toast.js";

const agent = (over = {}) => ({
  name: "Codex",
  verifying: false,
  verified_current: true,
  verification_trusted: true,
  verification: { at: "2026-12-22T10:00:00Z", passed: true },
  ...over,
});

test("a check that just finished for the installed version toasts its result", () => {
  assert.deepEqual(verifyToast(agent(), "2026-12-21T10:00:00Z")?.kind, "ok");
  assert.equal(verifyToast(agent({ verification_trusted: false, verification: { at: "t2", passed: false } }), "t1")?.kind, "bad");
});

test("a pass whose hard-link line did not run asks for another check, never says failed", () => {
  const t = verifyToast(agent({ verification_trusted: false }), "t0");
  assert.equal(t?.kind, "warn");
  assert.match(t.text, /did not run/);
  assert.doesNotMatch(t.text, /failed/);
});

test("nothing is said for an unchanged record, an old-version record, or a check still running", () => {
  const a = agent();
  assert.equal(verifyToast(a, a.verification.at), null, "an agents change that is not a check (saving defaults)");
  assert.equal(verifyToast(agent({ verified_current: false }), "t0"), null, "the tool updated: the record is for another version");
  assert.equal(verifyToast(agent({ verified_current: false, verification_trusted: false, verification: { at: "t2", passed: true } }), "t0"), null, "an older probe's pass is not a failure");
  assert.equal(verifyToast(agent({ verifying: true }), "t0"), null);
  assert.equal(verifyToast(agent({ verification: null }), "t0"), null);
});
