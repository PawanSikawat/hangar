// Self-test for finding an Inbox link's item (ui/lookup.js): `node --test scripts/`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { findDecided } from "../crates/server/ui/lookup.js";

const reads = (o = {}) => {
  const calls = [];
  const note = (name, v) => async (...a) => { calls.push(name); return typeof v === "function" ? v(...a) : v; };
  return { calls, proposals: note("proposals", o.proposals ?? []), suggestions: note("suggestions", o.suggestions ?? []), draft: note("draft", o.draft ?? undefined) };
};

test("a decided proposal is found without asking for a draft by that id", async () => {
  const r = reads({ proposals: [{ id: "p1" }] });
  assert.deepEqual(await findDecided("p1", r), { kind: "proposal", item: { id: "p1" } });
  assert.deepEqual(r.calls, ["proposals"]);
});

test("a settled suggestion is found without asking for a draft by that id", async () => {
  const r = reads({ suggestions: [{ id: "s1" }] });
  assert.deepEqual(await findDecided("s1", r), { kind: "suggestion", item: { id: "s1" } });
  assert.deepEqual(r.calls, ["proposals", "suggestions"]);
});

test("a draft older than the lists is read by id, last", async () => {
  const r = reads({ draft: (id) => ({ id }) });
  assert.deepEqual(await findDecided("d1", r), { kind: "draft", item: { id: "d1" } });
  assert.deepEqual(r.calls, ["proposals", "suggestions", "draft"]);
});

test("an id nothing holds is null", async () => {
  assert.equal(await findDecided("x", reads()), null);
});
