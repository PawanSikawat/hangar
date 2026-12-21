// Self-test for the AI tools page's verify toast (ui/verify-toast.js): `node --test scripts/`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { reconcile, verifyToast } from "../crates/server/ui/verify-toast.js";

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

const list = (...tools) => tools.map(([id, at, over]) => ({ id, name: id, verifying: false, verified_current: true, verification_trusted: true, verification: { at, passed: true }, ...over }));

test("two tools that finish in one debounce window both toast, and both are then known", () => {
  const known = new Map([["claude", "t0"], ["codex", "t0"], ["antigravity", "t0"]]);
  const r = reconcile(known, list(["claude", "t1"], ["codex", "t2"], ["antigravity", "t0"]));
  assert.deepEqual(r.toasts.map((t) => t.text), ["claude verified: every safety check passed", "codex verified: every safety check passed"]);
  assert.equal(r.known.get("claude"), "t1");
  assert.equal(r.known.get("codex"), "t2");
  assert.deepEqual(reconcile(r.known, list(["claude", "t1"], ["codex", "t2"], ["antigravity", "t0"])).toasts, [], "said once");
});

test("a reconnect or resync carries no tool: whatever finished meanwhile still toasts", () => {
  // The handler fetches /agents for a "*" change as for an agents change, then reconciles the whole list.
  const known = new Map([["claude", "t0"]]);
  const r = reconcile(known, list(["claude", "t5", { verification_trusted: false, verification: { at: "t5", passed: false } }]));
  assert.deepEqual(r.toasts.map((t) => t.kind), ["bad"]);
});

test("with no baseline the first list only seeds: nothing is toasted from stale results", () => {
  const first = reconcile(null, list(["claude", "t3"], ["codex", "t4"]));
  assert.deepEqual(first.toasts, []);
  assert.equal(first.known.get("codex"), "t4");
  assert.deepEqual(reconcile(first.known, list(["claude", "t3"], ["codex", "t4"])).toasts, [], "and the same list later says nothing");
});
