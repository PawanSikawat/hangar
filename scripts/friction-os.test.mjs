// The friction page words its shortcut hints by the server's OS (T13-F009, #88): `node --test scripts/`.
// The view runs against stubs of the modules that need a browser, as fixall-card.test.mjs does.
import { test } from "node:test";
import assert from "node:assert/strict";
import { copyFileSync, mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const ui = resolve(import.meta.dirname, "../crates/server/ui");
const dir = mkdtempSync(join(tmpdir(), "hangar-friction-os-"));
mkdirSync(join(dir, "views"));
for (const f of ["components.js", "countdown.js", "oswords.js"]) copyFileSync(join(ui, f), join(dir, f));
copyFileSync(join(ui, "views/friction.js"), join(dir, "views/friction.js"));
writeFileSync(join(dir, "api.js"), "export const api = async () => ({}), post = api, put = api, del = api;\n");
writeFileSync(join(dir, "page.js"), "export const layout = () => ({}), load = async () => null, toast = () => {}, dialog = async () => null, confirmAction = async () => false;\n");
writeFileSync(join(dir, "shell.js"), "export const setCrumbs = () => {};\n");
writeFileSync(join(dir, "friction.js"), "export const resumeFriction = () => {};\n");

const { page } = await import(join(dir, "views/friction.js"));
const { v } = await import(join(dir, "components.js"));

const m = (key, label, p50 = 1000) => ({ key, label, area: "Area", unit: "ms", p50, p90: p50 * 2, n: 5, weekly: [p50] });
const summary = () => ({
  measures: [m("decide.seen_to_decided", "Time to decide"), m("decide.inputs", "Inputs"), m("wait.inbox_length", "Inbox"), m("wait.inbox_oldest", "Oldest"), m("nav.time_to_find", "Time to find with Go to… (⌘K)")],
  tallies: [], slowest: [], automations: [],
});
const draw = (events, os) => v(page({ enabled: true, events, since: null, retention_days: 180, summary: summary() }, os));

test("a measure the server words with ⌘K says Ctrl K on a server that is not a Mac", () => {
  assert.match(draw(5, "linux"), /Time to find with Go to… \(Ctrl K\)/);
  assert.ok(!draw(5, "linux").includes("⌘K"));
  assert.match(draw(5, "macos"), /Time to find with Go to… \(⌘K\)/);
});

test("the empty state names the key of the system", () => {
  assert.match(draw(0, "linux"), /open a page, press Ctrl K\. The numbers/);
  assert.match(draw(0, "macos"), /open a page, press ⌘K\. The numbers/);
  assert.match(draw(0, undefined), /press ⌘K/, "an answer without os keeps the Mac's words");
});
