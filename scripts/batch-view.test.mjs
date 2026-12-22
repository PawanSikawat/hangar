// Self-test for the batch view's pure parts (ui/batch.js, #45): `node --test scripts/`.
// What is decided is what was on screen: a refresh can mark the snapshot stale, never change what is sent.
import { test } from "node:test";
import assert from "node:assert/strict";
import { freeze, inFlight, isStale, keepResult, members, reload, request, staleness } from "../crates/server/ui/batch.js";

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

test("reload keeps the take-outs: B and C taken out stay out", () => {
  const snap = freeze(group(draft("a"), draft("b"), draft("c")));
  const r = reload(snap, new Set(["b", "c"]), group(draft("a"), draft("b"), draft("c")));
  assert.deepEqual([...r.out].sort(), ["b", "c"]);
  assert.deepEqual(request(r.snapshot, r.out, { added: [], changed: [], gone: [] }, "approve").drafts.map((d) => d.id), ["a"]);
});

test("reload: a changed draft stays out, a gone one's take-out is dropped, a new one starts taken out", () => {
  const snap = freeze(group(draft("a"), draft("b", "old"), draft("c")));
  const r = reload(snap, new Set(["b", "c"]), group(draft("a"), draft("b", "new"), draft("d")));
  assert.deepEqual([...r.out].sort(), ["b", "d"]);
  assert.equal(r.snapshot.drafts.find((d) => d.id === "b").text_hash, "new", "the snapshot is the live group");
});

test("reload of a vanished group is null", () => {
  assert.equal(reload(freeze(group(draft("a"))), new Set(), undefined), null);
});

test("one decision at a time, and a later response never replaces an earlier result", () => {
  const g = inFlight();
  assert.equal(g.begin(), true);
  assert.equal(g.begin(), false, "a repeat while in flight is refused");
  g.end();
  assert.equal(g.begin(), true, "free again after the first ends");
  const first = { key: "k", decided: [1] };
  assert.equal(keepResult(first, { key: "k", decided: [] }, "k"), first);
  assert.deepEqual(keepResult(null, first, "k"), first);
});
