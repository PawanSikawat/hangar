// Self-test for which need Enter may act on, on the Today page (ui/first-need.js): `node --test scripts/`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { firstNeed, TRUST_MS } from "../crates/server/ui/first-need.js";

function rig(visible = true) {
  const r = { t: 0, vis: visible, trusted: [], timers: new Map(), id: 0 };
  r.tracker = firstNeed({
    visible: () => r.vis,
    setTimer: (fn, ms) => { r.timers.set(++r.id, { fn, at: r.t + ms }); return r.id; },
    clearTimer: (id) => r.timers.delete(id),
    onTrust: (id) => r.trusted.push(id),
  });
  r.tick = (ms) => {
    r.t += ms;
    for (const [id, x] of [...r.timers]) if (x.at <= r.t) { r.timers.delete(id); x.fn(); }
  };
  return r;
}

test("a need first on screen is trusted for Enter only after a moment", () => {
  const r = rig();
  assert.equal(r.tracker.drawn("held:a|review"), false, "just drawn: Enter does nothing");
  r.tick(TRUST_MS - 1);
  assert.deepEqual(r.trusted, []);
  r.tick(1);
  assert.deepEqual(r.trusted, ["held:a|review"]);
  assert.equal(r.tracker.drawn("held:a|review"), true, "a redraw of the same need keeps it");
});

test("a redraw that puts another need first takes Enter away until the new one has been seen", () => {
  const r = rig();
  r.tracker.drawn("held:a|review");
  r.tick(TRUST_MS);
  // A live event: another need is now first. The owner never saw it.
  assert.equal(r.tracker.drawn("channel:slack|test"), false, "Enter must not press the new need's recommended answer");
  r.tick(TRUST_MS - 1);
  assert.deepEqual(r.trusted, ["held:a|review"], "not yet");
  r.tick(1);
  assert.deepEqual(r.trusted, ["held:a|review", "channel:slack|test"]);
});

test("the same need with another recommendation is a different thing to answer", () => {
  const r = rig();
  r.tracker.drawn("health:x|open");
  r.tick(TRUST_MS);
  assert.equal(r.tracker.drawn("health:x|recheck"), false);
});

test("a redraw that moves the need away and back does not keep the old trust", () => {
  const r = rig();
  r.tracker.drawn("a|x");
  r.tick(TRUST_MS);
  r.tracker.drawn("b|y");
  assert.equal(r.tracker.drawn("a|x"), false, "it was not first meanwhile: seen again from now");
});

test("a hidden tab earns no trust, and none is kept when nothing is first", () => {
  const r = rig(false);
  r.tracker.drawn("a|x");
  r.tick(60_000);
  assert.deepEqual(r.trusted, [], "hidden for a minute");
  r.vis = true;
  r.tracker.visibility();
  r.tick(TRUST_MS);
  assert.deepEqual(r.trusted, ["a|x"], "visible for the moment");
  assert.equal(r.tracker.drawn(null), false);
  r.tracker.leave();
  assert.equal(r.timers.size, 0);
});

test("hiding the tab before the moment is up cancels the wait", () => {
  const r = rig();
  r.tracker.drawn("a|x");
  r.tick(500);
  r.vis = false;
  r.tracker.visibility();
  r.tick(60_000);
  assert.deepEqual(r.trusted, []);
});

test("a page that redraws more often than the wait still earns trust for an unchanged need", () => {
  const r = rig();
  // A live event every 800 ms redraws the same first need: the wait must not start over each time.
  r.tracker.drawn("a|x");
  r.tick(800);
  assert.equal(r.tracker.drawn("a|x"), false);
  r.tick(800);
  assert.deepEqual(r.trusted, ["a|x"], "1.6 s after the first sight");
  assert.equal(r.tracker.drawn("a|x"), true);
});

test("a draw that finishes after the page was left starts nothing", () => {
  const r = rig();
  r.tracker.drawn("a|x");
  r.tracker.leave();
  assert.equal(r.tracker.drawn("b|y"), false);
  assert.equal(r.timers.size, 0, "no timer nothing would cancel");
  r.tick(60_000);
  assert.deepEqual(r.trusted, []);
});
