// Self-test for the AI tools page's verify toast (ui/verify-toast.js): `node --test scripts/`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { reconcile, serialized, verifyToast } from "../crates/server/ui/verify-toast.js";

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

test("a tool still verifying keeps its old known time, so its result toasts when it is done", () => {
  const known = new Map([["claude", "t0"]]);
  // The record is saved and announced while the verifying flag is still set: nothing toasts, nothing is absorbed.
  const during = reconcile(known, list(["claude", "t1", { verifying: true }]));
  assert.deepEqual(during.toasts, []);
  assert.equal(during.known.get("claude"), "t0");
  const after = reconcile(during.known, list(["claude", "t1"]));
  assert.deepEqual(after.toasts.map((t) => t.kind), ["ok"]);
  assert.equal(after.known.get("claude"), "t1");
  // At the first list (no baseline) a tool that is verifying is seeded with its current record: its result still toasts later.
  const seeded = reconcile(null, list(["claude", "t0", { verifying: true }]));
  assert.deepEqual(reconcile(seeded.known, list(["claude", "t1"])).toasts.map((t) => t.kind), ["ok"]);
});

test("serialized runs one call at a time and re-runs once with the latest arguments", async () => {
  const log = [];
  const gates = [];
  const slow = serialized((n) => new Promise((resolve) => { log.push(`start ${n}`); gates.push(() => { log.push(`end ${n}`); resolve(); }); }));
  const a = slow(1);
  await slow(2); // arrives while 1 runs: queued
  await slow(3); // replaces 2: at most one queued
  assert.deepEqual(log, ["start 1"], "nothing overlaps");
  gates.shift()(); // 1 ends
  await new Promise((r) => setImmediate(r));
  assert.deepEqual(log, ["start 1", "end 1", "start 3"], "one more run, with the latest");
  gates.shift()();
  await a;
  assert.deepEqual(log, ["start 1", "end 1", "start 3", "end 3"]);
  // And it is usable again afterwards, and a failing run does not wedge it.
  const flaky = serialized(async (fail) => { if (fail) throw new Error("x"); });
  await assert.rejects(flaky(true));
  await flaky(false);
});
