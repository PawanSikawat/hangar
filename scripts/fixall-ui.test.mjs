// Self-test for the page side of Fix all safe (ui/fixall.js, #74): `node --test scripts/`.
// The module runs against the real components and stubs of the browser pieces it touches.
import { test } from "node:test";
import assert from "node:assert/strict";
import { copyFileSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const ui = resolve(import.meta.dirname, "../crates/server/ui");
const dir = mkdtempSync(join(tmpdir(), "hangar-fixall-ui-"));
for (const f of ["components.js", "fixall.js"]) copyFileSync(join(ui, f), join(dir, f));
writeFileSync(
  join(dir, "api.js"),
  "export const calls = [];\nexport let next = [];\nexport const queue = (...r) => { next = r; };\nexport const api = async () => ({});\nexport async function post(path, body) { calls.push({ path, body }); const r = next.shift(); if (r instanceof Error) throw r; return r; }\n",
);
writeFileSync(
  join(dir, "page.js"),
  "export const toasts = [];\nexport let answer = { act: 'apply' };\nexport const setAnswer = (a) => { answer = a; };\nexport const toast = (text, tone, link) => { toasts.push({ text, tone, link }); };\nexport const dialog = async () => answer;\nexport const ago = (t, s = '') => t + s;\n",
);

// A page with buttons: one drawn disabled on purpose (class `dis`), one live.
const button = (cls = "") => ({ disabled: cls === "dis", classList: { contains: (c) => cls.split(" ").includes(c) } });
let buttons = [];
globalThis.document = { querySelectorAll: () => buttons };

const fixall = await import(join(dir, "fixall.js"));
const api = await import(join(dir, "api.js"));
const page = await import(join(dir, "page.js"));
const root = { querySelector: () => null, querySelectorAll: () => [] };
const fix = { id: "definition:knowledge/g/knowledge.yaml", kind: "definition", who: "g", file: "knowledge/g/knowledge.yaml", words: "Quote it", reason: "why", diff: [["@", "line 1"]], proof: "wording only", history: true, hash: "h" };
const reset = () => { api.calls.length = 0; page.toasts.length = 0; page.setAnswer({ act: "apply" }); buttons = [button("dis"), button(), button()]; };

test("a request ending never enables the button that was drawn disabled on purpose", async () => {
  reset();
  await fixall.once(async () => { assert.deepEqual(buttons.map((b) => b.disabled), [true, true, true], "every button is locked while it runs"); });
  assert.deepEqual(buttons.map((b) => b.disabled), [true, false, false], "Fix all safe (0) stays off");
});

test("a second click while a request runs does nothing, and the buttons are free again even after a failure", async () => {
  reset();
  let ran = 0;
  let release;
  const first = fixall.once(() => new Promise((r) => { ran++; release = r; }));
  await fixall.once(async () => { ran++; });
  assert.equal(ran, 1, "the second was ignored");
  release();
  await first;
  await assert.rejects(fixall.once(async () => { throw new Error("boom"); }), /boom/);
  assert.equal(buttons[1].disabled, false);
  await fixall.once(async () => { ran++; });
  assert.equal(ran, 2, "free again");
});

test("buttons drawn while a request runs are locked too", async () => {
  reset();
  let release;
  const running = fixall.once(() => new Promise((r) => { release = r; }));
  buttons = [button(), button()];
  fixall.bindFixAll(root, async () => {});
  assert.deepEqual(buttons.map((b) => b.disabled), [true, true]);
  release();
  await running;
  assert.deepEqual(buttons.map((b) => b.disabled), [false, false]);
});

test("a dropped connection on Apply does not say nothing was changed: it says it could not confirm, and looks again", async () => {
  reset();
  let looked = 0;
  api.queue({ fixes: [fix], left_out: [] }, new TypeError("network"));
  await fixall.openFixAll(async () => { looked++; });
  assert.equal(looked, 1, "the page draws the result card again");
  assert.match(page.toasts.at(-1).text, /Could not confirm what was applied: see the result card/);
  assert.equal(page.toasts.at(-1).tone, "warn");
  // An answer from the server does say it: nothing was written.
  reset();
  const refused = Object.assign(new Error("the file changed"), { status: 409 });
  api.queue({ fixes: [fix], left_out: [] }, refused);
  await fixall.openFixAll(async () => { looked++; });
  assert.match(page.toasts.at(-1).text, /^Not changed: the file changed/);
  assert.equal(looked, 2);
});

test("a dropped connection on Undo says it could not confirm, and looks again", async () => {
  reset();
  let looked = 0;
  api.queue(new TypeError("network"));
  await fixall.undoFixAll("b", null, async () => { looked++; });
  assert.match(page.toasts.at(-1).text, /Could not confirm what was undone/);
  assert.equal(looked, 1);
  reset();
  api.queue(Object.assign(new Error("nope"), { status: 404 }));
  await fixall.undoFixAll("b", "f", async () => { looked++; });
  assert.match(page.toasts.at(-1).text, /^Not undone: nope/);
});

test("a list that cannot be read never hides a good card and its Undo, except on the first load or on Retry", () => {
  reset();
  const good = { fixes: [], left_out: [], batches: [{ batch: "b" }] };
  const bad = { error: "the server did not answer" };
  assert.equal(fixall.adopt(good, bad), good, "the last good one stays");
  assert.match(page.toasts.at(-1).text, /could not be refreshed: the server did not answer/);
  assert.equal(page.toasts.at(-1).tone, "warn");
  assert.equal(fixall.adopt(null, bad), bad, "the first load shows the error card");
  assert.equal(fixall.adopt(bad, bad), bad);
  assert.equal(fixall.adopt(good, bad, true), bad, "Retry shows it");
  assert.equal(fixall.adopt(bad, good), good, "a list that can be read replaces anything");
});

test("a batch in which nothing was applied opens a dialog and a toast offers Undo all when something was", async () => {
  reset();
  api.queue({ fixes: [fix], left_out: [] }, { batch: "", applied: 0, refused: 1, results: [{ id: fix.id, words: "Fix g", who: "g", applied: false, why: "the file changed" }], batches: [] });
  await fixall.openFixAll(async () => {});
  assert.equal(page.toasts.length, 0, "no success toast: a dialog names what was refused");
  reset();
  api.queue({ fixes: [fix], left_out: [] }, { batch: "b1", applied: 1, refused: 0, results: [{ id: fix.id, applied: true }], batches: [] });
  await fixall.openFixAll(async () => {});
  const t = page.toasts.at(-1);
  assert.deepEqual([t.tone, t.link.label], ["ok", "Undo all"]);
});
