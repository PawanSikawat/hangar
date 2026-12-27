// Self-test for the Fix all safe card of the friction page (ui/views/friction.js, #74): `node --test scripts/`.
// The view runs against stubs of the modules that need a browser; its card helpers need none.
import { test } from "node:test";
import assert from "node:assert/strict";
import { copyFileSync, mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const ui = resolve(import.meta.dirname, "../crates/server/ui");
const dir = mkdtempSync(join(tmpdir(), "hangar-fixall-card-"));
mkdirSync(join(dir, "views"));
for (const f of ["components.js", "countdown.js", "oswords.js"]) copyFileSync(join(ui, f), join(dir, f));
copyFileSync(join(ui, "views/friction.js"), join(dir, "views/friction.js"));
writeFileSync(join(dir, "api.js"), "export const api = async () => ({}), post = api, put = api, del = api;\n");
writeFileSync(join(dir, "page.js"), "export const layout = () => ({}), load = async () => null, toast = () => {}, dialog = async () => null, confirmAction = async () => false;\n");
writeFileSync(join(dir, "shell.js"), "export const setCrumbs = () => {};\n");
writeFileSync(join(dir, "friction.js"), "export const resumeFriction = () => {};\n");

const { fixAllCard } = await import(join(dir, "views/friction.js"));
const { v } = await import(join(dir, "components.js"));
const tally = (key, n, of = null) => ({ key, n, of });
const summary = (rows) => ({ tallies: rows });
const text = (html) => v(html).replace(/<[^>]+>/g, " ").replace(/\s+/g, " ");

test("the card is drawn only once Fix all safe has been opened", () => {
  assert.equal(fixAllCard(summary([]), 30), "");
  const none = ["opened", "applied", "whole", "fixes", "refused", "refused_stale", "refused_no_load"].map((k) => tally(`fixall.${k}`, 0, k === "applied" || k === "whole" ? 0 : null));
  assert.equal(fixAllCard(summary(none), 30), "");
});

test("it shows the openings, how many were confirmed and went in whole, the fixes, and the refusals by why", () => {
  const s = summary([
    tally("fixall.opened", 5), tally("fixall.applied", 4, 5), tally("fixall.whole", 3, 4), tally("fixall.fixes", 11),
    tally("fixall.refused", 4), tally("fixall.refused_stale", 2), tally("fixall.refused_no_load", 1),
  ]);
  const t = text(fixAllCard(s, 30));
  assert.match(t, /Fix all safe/);
  assert.match(t, /Opened 5/);
  assert.match(t, /Applied 80% 4 of 5 previews were confirmed/);
  assert.match(t, /Applied whole 75% 3 of 4 batches had every fix go in/);
  assert.match(t, /Fixes applied together 11/);
  assert.match(t, /Refused 4 stale 2 · would not load 1 · other 1/);
  assert.match(t, /last 30 days/);
  assert.match(t, /never a file name or text/);
});

test("a tally that is zero is missing from the summary, and the card still draws", () => {
  // Only what is not zero arrives: one opening, one batch applied with one fix, nothing refused.
  const s = summary([tally("fixall.opened", 1), tally("fixall.applied", 1, 1), tally("fixall.fixes", 1)]);
  const t = text(fixAllCard(s, 30));
  assert.match(t, /Opened 1/);
  assert.match(t, /Applied 100% 1 of 1 previews were confirmed/);
  assert.match(t, /Applied whole – 0 of 0 batches/);
  assert.match(t, /Refused 0 stale 0 · would not load 0 · other 0/);
});

test("a rate with nothing to divide by is a dash, never NaN", () => {
  const s = summary([tally("fixall.opened", 2), tally("fixall.applied", 0, 0), tally("fixall.whole", 0, 0), tally("fixall.fixes", 0), tally("fixall.refused", 0), tally("fixall.refused_stale", 0), tally("fixall.refused_no_load", 0)]);
  const t = text(fixAllCard(s, 7));
  assert.match(t, /Applied – /);
  assert.doesNotMatch(t, /NaN/);
});
