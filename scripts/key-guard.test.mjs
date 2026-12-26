// Self-test for the decision-key guard (ui/key-guard.js): `node --test scripts/`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { createGuard, heldKey, SETTLE_MS, QUIET_MS } from "../crates/server/ui/key-guard.js";

test("after a decision the next item is quiet for a short settle time, then keys act", () => {
  let t = 0;
  const g = createGuard(() => t);
  assert.ok(!g.quiet());
  g.arm(SETTLE_MS);
  assert.ok(g.quiet(), "a second press right after the first does nothing");
  t = SETTLE_MS - 1;
  assert.ok(g.quiet());
  t = SETTLE_MS;
  assert.ok(!g.quiet(), "once it has been on screen a moment, the same key acts");
});

test("a short settle never shortens a longer quiet period", () => {
  let t = 0;
  const g = createGuard(() => t);
  g.arm();
  g.arm(SETTLE_MS);
  t = SETTLE_MS + 1;
  assert.ok(g.quiet(), "the redraw quiet period still runs");
  t = QUIET_MS;
  assert.ok(!g.quiet());
});

test("a held key repeats only for j and k", () => {
  assert.ok(!heldKey({ key: "r", repeat: false }));
  assert.ok(heldKey({ key: "r", repeat: true }), "holding r does not start another run");
  assert.ok(heldKey({ key: "h", repeat: true }));
  assert.ok(!heldKey({ key: "j", repeat: true }), "moving down the list may repeat");
  assert.ok(!heldKey({ key: "k", repeat: true }));
});
