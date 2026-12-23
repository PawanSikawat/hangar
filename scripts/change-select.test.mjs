import test from "node:test";
import assert from "node:assert/strict";
import { select, summaryLine, wideningLink, firstUnticked, costLine, againLabel, anywayOffered, refusalPlan } from "../crates/server/ui/change-select.js";

const c = (id, widening = [], depends_on = []) => ({ id, widening: widening.map((w) => ({ words: w })), depends_on });
const changes = [c("1"), c("2"), c("3", ["a host"]), c("4", ["a level"]), c("5", ["auto"]), c("6", [], ["3"]), c("7", [], ["9"])];

test("a widening change is in only when ticked, and a change that needs a left-out one is left out with it", () => {
  const none = select(changes, new Set());
  assert.deepEqual(none.included, ["1", "2"]);
  assert.deepEqual(none.left_out.map((l) => [l.id, l.why, l.needs]), [["3", "not_ticked", null], ["4", "not_ticked", null], ["5", "not_ticked", null], ["6", "needs", "3"], ["7", "needs", "9"]]);
  const one = select(changes, new Set(["3"]));
  assert.deepEqual(one.included, ["1", "2", "3", "6"]);
  assert.deepEqual([one.applying, one.of, one.widening_offered, one.widening_ticked], [4, 7, 3, 1]);
  assert.deepEqual(select(changes, new Set(["6"])).included, ["1", "2"], "a tick on a plain change means nothing");
});

test("a chain is left out from its first link", () => {
  const chain = [c("1", ["host"]), c("2", [], ["1"]), c("3", [], ["2"])];
  assert.deepEqual(select(chain, new Set()).included, []);
  assert.deepEqual(select(chain, new Set(["1"])).included, ["1", "2", "3"]);
});

test("the summary line names what is left out and why", () => {
  assert.equal(summaryLine(select([c("1")], new Set())), "Applying 1 of 1 change.");
  assert.equal(summaryLine(select(changes, new Set(["3"]))), "Applying 4 of 7 changes. Left out: 4, 5 (not ticked) and 7 (needs 9).");
  assert.equal(summaryLine(select(changes, new Set())), "Applying 2 of 7 changes. Left out: 3, 4, 5 (not ticked) and 6 (needs 3) and 7 (needs 9).");
});

test("the footer link, the first unticked change, the cost and the button that asks again", () => {
  assert.equal(wideningLink(select(changes, new Set(["4"]))), "3 widening, 1 ticked");
  assert.equal(wideningLink(select([c("1")], new Set())), "");
  assert.equal(firstUnticked(changes, new Set(["3"])), "4");
  assert.equal(firstUnticked(changes, new Set(["3", "4", "5"])), null);
  assert.equal(costLine({ max_usd: 0.15, tool: "Claude Code" }), "at most $0.15 on Claude Code");
  assert.equal(costLine({ max_usd: null, tool: "Codex" }), "Codex reports no cost; the call stops after 3 minutes");
  assert.equal(againLabel({ max_usd: 0.15 }, 0), "Propose again");
  assert.equal(againLabel({ max_usd: 0.15 }, 2), "Propose again with 2 suggestions (up to $0.15)");
  assert.equal(againLabel({ max_usd: null }, 1), "Propose again with 1 suggestion (another call)");
});

test("Apply anyway is offered only for a failed try with no widening change in", () => {
  assert.equal(anywayOffered({ anyway: true, passed: false }, { widening_ticked: 0 }), true);
  assert.equal(anywayOffered({ anyway: true, passed: false }, { widening_ticked: 1 }), false);
  assert.equal(anywayOffered({ anyway: true, passed: true }, { widening_ticked: 0 }), false);
  assert.equal(anywayOffered({ anyway: false, passed: false }, { widening_ticked: 0 }), false);
});

test("a refusal that left files changed never says they are as before and never offers to propose again", () => {
  const stuck = refusalPlan("stuck");
  assert.deepEqual([stuck.tone, stuck.asBefore, stuck.again, stuck.back, stuck.files], ["bad", false, false, false, true]);
  const noLoad = refusalPlan("no_load");
  assert.deepEqual([noLoad.tone, noLoad.asBefore, noLoad.again, noLoad.cards], ["bad", true, true, true]);
  assert.deepEqual([refusalPlan("stale").again, refusalPlan("stale").asBefore], [true, false]);
  for (const other of ["verify", "untried", "widening", "io", null, undefined]) assert.deepEqual([refusalPlan(other).back, refusalPlan(other).again], [true, false], String(other));
});
