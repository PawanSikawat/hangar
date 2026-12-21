// Self-test for the page side of the friction log (ui/friction.js): `node --test scripts/`.
// The module runs against a stub of the few browser globals it touches and a stub `./api.js`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { copyFileSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const dir = mkdtempSync(join(tmpdir(), "hangar-friction-page-"));
copyFileSync(resolve(import.meta.dirname, "../crates/server/ui/friction.js"), join(dir, "friction.js"));
writeFileSync(join(dir, "api.js"), "export const sent = [];\nexport let answer = { recorded: 1, enabled: true };\nexport const setAnswer = (a) => { answer = a; };\nexport async function post(path, body) { sent.push({ path, body }); return answer; }\n");

const listeners = {};
globalThis.location = { hash: "#/overview" };
globalThis.window = { addEventListener: (k, f) => { listeners[k] = f; } };
globalThis.document = { addEventListener() {}, querySelector: () => null, visibilityState: "visible" };
globalThis.setInterval = () => 0;
globalThis.MutationObserver = class { observe() {} };
// A clock the test owns: durations are exact, however loaded the machine is.
let fakeNow = 1000;
Object.defineProperty(globalThis, "performance", { value: { now: () => fakeNow }, configurable: true });
const advance = (ms) => { fakeNow += ms; };

const page = await import(join(dir, "friction.js"));
const api = await import(join(dir, "api.js"));
const go = (hash) => { location.hash = hash; listeners.hashchange(); };
const sentKinds = () => api.sent.flatMap((s) => s.body.events.map((e) => e.kind));
const A = "aaaaaaaa11111111";
const B = "bbbbbbbb22222222";

test("the time to decide runs from the latest arrival at a draft, a return to an earlier one included", async () => {
  page.startFriction();
  go(`#/inbox/${A}`);
  advance(30);
  go(`#/inbox/${B}`);
  advance(30);
  go(`#/inbox/${A}`); // back to A: its clock restarts here
  advance(60);
  page.noteRequest(`/drafts/${A}/approve`, "POST", 200);
  await page.flushFriction();
  const input = api.sent.flatMap((s) => s.body.events).find((e) => e.kind === "decision.input");
  assert.equal(input.entity, A);
  assert.equal(input.duration_ms, 60, "measured from the return to A, not from the first arrival (120) or from B (90)");
  assert.equal(sentKinds().filter((k) => k === "draft.seen").length, 2, "A and B, each seen once though A was visited twice");
});

test("only a server that says recording is off pauses the page, and turning it on resumes at once", async () => {
  api.sent.length = 0;
  page.record("click", { element: "x.one" });
  api.setAnswer({ recorded: 0, enabled: true }); // nothing kept, but recording is on: no pause
  await page.flushFriction();
  page.record("click", { element: "x.two" });
  api.setAnswer({ recorded: 0, enabled: false }); // off: pause
  await page.flushFriction();
  const before = api.sent.length;
  page.record("click", { element: "x.three" });
  await page.flushFriction();
  assert.equal(api.sent.length, before, "paused while it is off");
  page.resumeFriction();
  api.setAnswer({ recorded: 1, enabled: true });
  page.record("click", { element: "x.four" });
  await page.flushFriction();
  assert.equal(api.sent.length, before + 1, "resumed when it was turned on");
  assert.deepEqual(api.sent.at(-1).body.events.map((e) => e.element), ["x.four"], "what queued while it was off is gone");
});
