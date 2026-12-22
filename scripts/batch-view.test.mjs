// Self-test for the batch view's pure parts (ui/batch.js, #45): `node --test scripts/`.
// What is decided is what was on screen: a refresh can mark the snapshot stale, never change what is sent.
import { test } from "node:test";
import assert from "node:assert/strict";
import { freeze, isStale, members, request, staleness } from "../crates/server/ui/batch.js";

const draft = (id, hash = `h-${id}`) => ({ id, text_hash: hash, body: `text ${id}`, reaches: ["dev@example.org"] });
const group = (...drafts) => ({ key: "group:digest:reply", automation_id: "digest", action: "reply", drafts });

test("a draft that joins the group while it is open is never in the request", () => {
  const snap = freeze(group(draft("a"), draft("b")));
  const live = group(draft("a"), draft("b"), draft("c"));
  const stale = staleness(snap, live);
  assert.deepEqual(stale.added, ["c"]);
  assert.ok(isStale(stale));
  const body = request(snap, new Set(), stale, "approve");
  assert.deepEqual(body.drafts.map((d) => d.id), ["a", "b"], "only what was drawn");
});

test("the request carries the hash of the text that was drawn, not the live one", () => {
  const snap = freeze(group(draft("a", "old"), draft("b")));
  const live = group(draft("a", "new"), draft("b"));
  const stale = staleness(snap, live);
  assert.deepEqual(stale.changed, ["a"]);
  assert.deepEqual(request(snap, new Set(), stale, "approve").drafts, [{ id: "b", text_hash: "h-b" }], "a changed draft is left out");
  const bare = request(snap, new Set(), { added: [], changed: [], gone: [] }, "approve");
  assert.equal(bare.drafts.find((d) => d.id === "a").text_hash, "old", "even unmarked, the drawn hash is sent");
});

test("taken out, changed and gone drafts are not decided; the snapshot is a copy", () => {
  const live = group(draft("a"), draft("b"), draft("c"), draft("d"));
  const snap = freeze(live);
  live.drafts[0].text_hash = "mutated";
  live.drafts.pop();
  assert.equal(snap.drafts[0].text_hash, "h-a", "freezing copies");
  const stale = staleness(snap, group(draft("a", "changed"), draft("b"), draft("d")));
  assert.deepEqual([stale.changed, stale.gone, stale.added], [["a"], ["c"], []]);
  assert.deepEqual(members(snap, new Set(["d"]), stale).map((d) => d.id), ["b"]);
  assert.deepEqual(request(snap, new Set(["b"]), stale, "reject", "no").drafts, [{ id: "d", text_hash: "h-d" }]);
  assert.equal(request(snap, new Set(), stale, "reject", "").reason, null);
});

test("an unchanged group is not stale, and a missing live group makes everything gone", () => {
  const snap = freeze(group(draft("a")));
  assert.ok(!isStale(staleness(snap, group(draft("a")))));
  assert.deepEqual(staleness(snap, undefined).gone, ["a"]);
});
