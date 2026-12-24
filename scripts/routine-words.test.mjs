// Self-test for the words of a routine's schedule offer (ui/suggest.js, #77): `node --test scripts/`.
// The module runs against stubs of the parts that need a browser; the helpers need none.
import { test } from "node:test";
import assert from "node:assert/strict";
import { copyFileSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const ui = resolve(import.meta.dirname, "../crates/server/ui");
const dir = mkdtempSync(join(tmpdir(), "hangar-routine-words-"));
copyFileSync(join(ui, "suggest.js"), join(dir, "suggest.js"));
copyFileSync(join(ui, "components.js"), join(dir, "components.js"));
copyFileSync(join(ui, "rhythm.js"), join(dir, "rhythm.js"));
writeFileSync(join(dir, "share.js"), "export const isShare = (x) => x.facet === 'guideline.merge';\nexport const changeMerge = async () => false;\n");
writeFileSync(join(dir, "api.js"), "export const post = async () => ({});\n");
writeFileSync(join(dir, "page.js"), "export const dialog = async () => null, toast = () => {};\n");
writeFileSync(join(dir, "question.js"), "export const questionOf = () => '';\n");
writeFileSync(join(dir, "question-bind.js"), "export const bindQuestion = () => {};\n");

const s = await import(join(dir, "suggest.js"));
const facts = (o = {}) => ({ routine: { per_month: 21.75, cost_usd: 4.35, cap_usd: null, cap_in: null, next_run: null, after: null, ...o } });

test("the runs a month are a whole number and the card renders before the facts are there", () => {
  assert.equal(s.routineCost(facts()), "about 22 runs a month, about $4.35 a month");
  assert.equal(s.routineCost(facts({ cost_usd: null })), "about 22 runs a month; its runs report no cost");
  assert.equal(s.routineCost({}), "", "no facts: nothing, never undefined");
  assert.equal(s.routineBudget({}), "");
  assert.equal(s.routineCap({}), "");
  assert.equal(s.routineAfter({}), "");
  assert.equal(s.routineNext({}), "");
  assert.equal(s.routinePerRun({}), null);
  assert.ok(Math.abs(s.routinePerRun(facts()) - 0.2) < 1e-9);
});

test("no cap at all says so, and a cap names its file", () => {
  assert.equal(s.routineBudget(facts()), "No monthly budget applies.");
  assert.equal(s.routineCap(facts()), "");
  const own = facts({ cap_usd: 3, cap_in: "automation.yaml" });
  assert.equal(s.routineBudget(own), "Its monthly budget is $3.00 (budget.monthly_usd in automation.yaml).");
  assert.match(s.routineCap(own), /budget\.monthly_usd in automation\.yaml\), so about \$1\.35 of that would stop at the cap/);
  const home = facts({ cap_usd: 3, cap_in: "hangar.yaml" });
  assert.match(s.routineCap(home), /in hangar\.yaml/);
  assert.equal(s.routineCap(facts({ cap_usd: 10, cap_in: "hangar.yaml" })), "", "under the cap: no warning");
});

test("the lines are the exact entry out and the exact line in, and a file with no trigger shows only the new one", () => {
  const to = 'trigger: { type: schedule, cron: "0 9 * * 1-5", catch_up: skip }';
  assert.deepEqual(s.routineLines({ from: "trigger: { type: manual }", to }), [["-", "trigger: { type: manual }"], ["+", to]]);
  assert.deepEqual(s.routineLines({ from: "trigger:\n  # note\n  type: manual", to }), [["-", "trigger:"], ["-", "  # note"], ["-", "  type: manual"], ["+", to]]);
  assert.deepEqual(s.routineLines({ from: "", to }), [["+", to]]);
});

test("the time of day of the starts is shown in local time", () => {
  const at = (h, m) => new Date(2026, 11, 24, h, m).toISOString();
  assert.equal(s.timeSpan([at(9, 40), at(9, 0), at(9, 12)]), "09:00 and 09:40");
  assert.equal(s.timeSpan([]), "");
});

test("the route of a chain and the next run are words, and a missing one is nothing", () => {
  assert.match(s.routineAfter(facts({ after: { name: "Prep", starts: 9, of: 10 } })), /right after Prep finishes \(9 of 10 times\)/);
  assert.match(s.routineNext(facts({ next_run: new Date(2026, 11, 25, 9, 0).toISOString() })), /09:00/);
});
