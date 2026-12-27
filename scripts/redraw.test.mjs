// Self-test for in-place redraws and stale answers (ui/redraw.js): `node --test scripts/`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { serialDraw, stamp, slotFor, latestAsk } from "../crates/server/ui/redraw.js";

const gate = () => { let go; const p = new Promise((r) => { go = r; }); return { p, go }; };

test("only the first draw may show a skeleton", async () => {
  const seen = [];
  const d = serialDraw(async (first) => { seen.push(first); });
  await d.run();
  await d.live();
  await d.live();
  assert.deepEqual(seen, [true, false, false]);
});

test("draws never overlap: one asked for while another is out runs once afterwards", async () => {
  const seen = [];
  const gates = [gate(), gate()];
  let open = 0;
  let worst = 0;
  const d = serialDraw(async () => {
    const n = seen.length;
    seen.push(n);
    worst = Math.max(worst, ++open);
    await gates[n]?.p;
    open--;
  });
  const first = d.run();
  d.live(); d.live(); d.run();
  assert.equal(seen.length, 1, "the second waits");
  gates[0].go();
  await Promise.resolve();
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(seen.length, 2, "the three asks while busy became one run");
  gates[1].go();
  await first;
  assert.equal(seen.length, 2);
  assert.equal(worst, 1);
});

test("a live draw is held while the owner edits, a direct one is not", async () => {
  let editing = true;
  const held = [];
  const hold = (run) => { if (editing) { held.push(run); return undefined; } return run(); };
  const drawn = [];
  const d = serialDraw(async (f) => { drawn.push(f); }, hold);
  await d.run();
  d.live();
  assert.deepEqual(drawn, [true], "held");
  editing = false;
  await held.pop()();
  assert.deepEqual(drawn, [true, false]);
});

test("a failing draw does not stop the next one", async () => {
  let n = 0;
  const d = serialDraw(async () => { if (n++ === 0) throw new Error("x"); });
  await assert.rejects(d.run());
  await d.run();
  assert.equal(n, 2);
});

test("an answer is dropped once its pane was drawn again", () => {
  const pane = {};
  const a = stamp(pane);
  assert.ok(a());
  const b = stamp(pane);
  assert.ok(!a(), "the older render is stale");
  assert.ok(b());
  assert.ok(stamp({})(), "another pane is independent");
});

test("a late Derive or Reindex draws only into the page of its own pack", () => {
  const slot = { dataset: { pack: "b" } };
  const host = { querySelector: (q) => (q === "#index-slot" ? slot : null) };
  assert.equal(slotFor(host, "a"), null, "pack B is open: A's cards are not drawn into it");
  assert.equal(slotFor(host, "b"), slot);
  assert.equal(slotFor({ querySelector: () => null }, "a"), null, "no pack page open");
});

test("only the latest ask of a list draws: a slow answer to an older search is dropped (A07-F008)", async () => {
  const ask = latestAsk();
  const slow = gate();
  const fast = gate();
  let shown = null;
  const refresh = async (q, g, rows) => {
    const fresh = ask();
    await g.p;
    if (!fresh()) return;
    shown = { q, rows };
  };
  const a = refresh("a", slow, 400);
  const ab = refresh("ab", fast, 12);
  fast.go();
  await ab;
  slow.go();
  await a;
  assert.deepEqual(shown, { q: "ab", rows: 12 });
  const solo = ask();
  assert.ok(solo(), "an ask nobody has overtaken draws");
});
