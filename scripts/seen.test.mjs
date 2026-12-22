// Self-test for when Today counts as looked at (ui/seen.js): `node --test scripts/`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { seenTracker, SEEN_AFTER_MS, LEAVE_AFTER_MS } from "../crates/server/ui/seen.js";

/** A tracker with a fake clock: `tick(ms)` moves time and fires due timers. */
function rig(visible = true) {
  const r = { t: 0, vis: visible, sent: [], timers: new Map(), id: 0 };
  r.tracker = seenTracker({
    send: (at) => r.sent.push(at),
    visible: () => r.vis,
    now: () => r.t,
    setTimer: (fn, ms) => { r.timers.set(++r.id, { fn, at: r.t + ms }); return r.id; },
    clearTimer: (id) => r.timers.delete(id),
  });
  r.tick = (ms) => {
    r.t += ms;
    for (const [id, x] of [...r.timers]) if (x.at <= r.t) { r.timers.delete(id); x.fn(); }
  };
  return r;
}

test("a draw seen for a few seconds is looked at, once", () => {
  const r = rig();
  r.tracker.drawn("t1");
  r.tick(SEEN_AFTER_MS - 1);
  assert.deepEqual(r.sent, [], "not yet");
  r.tick(1);
  assert.deepEqual(r.sent, ["t1"]);
  r.tick(60_000);
  assert.deepEqual(r.sent, ["t1"], "the same draw is never sent twice");
});

test("a page in a hidden tab is never looked at, however long, until it is shown", () => {
  const r = rig(false);
  r.tracker.drawn("t1");
  r.tick(10 * 60_000);
  assert.deepEqual(r.sent, []);
  r.tracker.leave();
  assert.deepEqual(r.sent, [], "and leaving a hidden page marks nothing");
  const s = rig(false);
  s.tracker.drawn("t1");
  s.vis = true;
  s.tracker.visibility();
  s.tick(SEEN_AFTER_MS);
  assert.deepEqual(s.sent, ["t1"], "shown for the few seconds");
});

test("hiding the tab cancels the wait", () => {
  const r = rig();
  r.tracker.drawn("t1");
  r.tick(2000);
  r.vis = false;
  r.tracker.visibility();
  r.tick(10 * 60_000);
  assert.deepEqual(r.sent, []);
});

test("a background refresh is looked at only for its own few seconds, and never marks what the owner did not see", () => {
  const r = rig();
  r.tracker.drawn("t1");
  r.tick(SEEN_AFTER_MS);
  assert.deepEqual(r.sent, ["t1"]);
  r.tracker.drawn("t2"); // news arrived on a refresh
  r.tick(SEEN_AFTER_MS - 1);
  r.tracker.leave(); // left an instant before it counted, having seen the refresh for a moment
  assert.deepEqual(r.sent, ["t1", "t2"], "seen for over the leave threshold");
  const q = rig();
  q.tracker.drawn("t1");
  q.tick(SEEN_AFTER_MS);
  q.tracker.drawn("t2");
  q.tick(LEAVE_AFTER_MS - 1);
  q.tracker.leave();
  assert.deepEqual(q.sent, ["t1"], "a refresh the owner left within a moment stays news");
});

test("leaving counts once the page was looked at for a moment, not before", () => {
  const quick = rig();
  quick.tracker.drawn("t1");
  quick.tick(LEAVE_AFTER_MS - 1);
  quick.tracker.leave();
  assert.deepEqual(quick.sent, [], "a page left at once");
  assert.equal(quick.timers.size, 0, "and its timer is gone");
  const looked = rig();
  looked.tracker.drawn("t1");
  looked.tick(LEAVE_AFTER_MS);
  looked.tracker.leave();
  assert.deepEqual(looked.sent, ["t1"]);
  looked.tick(60_000);
  assert.deepEqual(looked.sent, ["t1"], "no timer fires after leaving");
});

test("nothing is sent before anything was drawn", () => {
  const r = rig();
  r.tracker.visibility();
  r.tracker.leave();
  r.tick(60_000);
  assert.deepEqual(r.sent, []);
});

test("a draw that finishes after the page was left reports nothing", () => {
  const r = rig();
  r.tracker.leave();
  r.tracker.drawn("t1");
  r.tick(60_000);
  assert.deepEqual(r.sent, []);
  assert.equal(r.timers.size, 0);
});
