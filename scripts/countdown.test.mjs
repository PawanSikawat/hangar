// Self-test for the countdown's pure page parts (ui/countdown.js, #75): `node --test scripts/`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { cdWords, cdLeft, nextPoll, tallyCells, cdPausedLine, cdResumeSends, HOLD, HOLD_END, wantsPing, holdOn, heldDelay, HELD_SLOW_MS, HELD_MAX_MS } from "../crates/server/ui/countdown.js";

test("a time left reads in whole units and is never 60 minutes or an hour and 60 minutes", () => {
  assert.equal(cdWords(0), "any moment now");
  assert.equal(cdWords(-4), "any moment now");
  assert.equal(cdWords(45), "45 s");
  assert.equal(cdWords(60), "1 min");
  assert.equal(cdWords(1440), "24 min");
  assert.equal(cdWords(3599), "1 h", "59 min 59 s rounds up to the hour, not to 60 min");
  assert.equal(cdWords(3540), "59 min");
  assert.equal(cdWords(3600), "1 h", "never 1 h 0 min");
  assert.equal(cdWords(3629), "1 h");
  assert.equal(cdWords(3631), "1 h 1 min");
  assert.equal(cdWords(7170), "2 h", "1 h 59 min 30 s is 2 h, not 1 h 60 min");
  assert.equal(cdWords(7140), "1 h 59 min");
  assert.equal(cdWords(86400), "24 h");
});

test("the seconds left are counted to the send time and stop at zero", () => {
  const now = Date.parse("2026-12-23T14:00:00Z");
  assert.equal(cdLeft({ sends_at: "2026-12-23T14:30:00Z" }, now), 1800);
  assert.equal(cdLeft({ sends_at: "2026-12-23T13:00:00Z" }, now), 0);
});

test("asking again once a countdown reads zero waits at least 5 seconds and backs off to 30", () => {
  assert.deepEqual([0, 5000, 10000, 20000, 30000].map(nextPoll), [5000, 10000, 20000, 30000, 30000]);
});

test("the delayed send's two friction counts are counts with the share as detail, other tallies are rates", () => {
  const pct = (n, of) => `${Math.round((100 * n) / of)}%`;
  const sent = tallyCells({ key: "trust.countdown_sent", n: 14, of: 17, parts: [] }, pct);
  assert.deepEqual(sent, { value: "14", detail: "82% of countdowns that ended (14 of 17)" });
  assert.equal(tallyCells({ key: "trust.countdown_stopped", n: 3, of: 17, parts: [] }, pct).value, "3");
  assert.deepEqual(tallyCells({ key: "decide.approved", n: 3, of: 4, parts: [] }, pct), { value: "75%", detail: "3 of 4" });
  assert.deepEqual(tallyCells({ key: "x", n: 2, of: null, parts: [["a", 1]] }, pct), { value: "2", detail: "a 1" });
});

test("a paused countdown says when it resumes, what it has left, and when it then sends", () => {
  const c = { state: "paused", paused_until: "2026-12-23T07:00:00Z", resume_left_secs: 720, left_secs: 300 };
  assert.match(cdPausedLine(c), /^countdown paused until .+, 12 min left$/);
  assert.equal(cdResumeSends(c).toISOString(), "2026-12-23T07:12:00.000Z", "resume time plus the time it will have left");
  assert.equal(cdPausedLine({ state: "paused", left_secs: 300 }), "countdown paused, 5 min left");
  assert.equal(cdResumeSends({ state: "paused", resume_left_secs: 720 }), null, "no resume time, no send time");
});

test("every reason a draft's open can be held has its words", () => {
  for (const why of ["quiet", "away", "paused", "unreadable"]) assert.ok(HOLD[why], why);
});

test("the page asks the server it is open only for a countdown that waits, or whose Stop is a chat's", () => {
  const d = (state, extra = {}) => ({ status: "pending", countdown: { state, ...extra } });
  assert.equal(wantsPing(d("awaiting")), true);
  assert.equal(wantsPing(d("running", { delivered_via: "inbox" })), false, "the Inbox is already its Stop");
  assert.equal(wantsPing(d("running", { delivered_via: "macos" })), false);
  assert.equal(wantsPing(d("running", { delivered_via: "telegram" })), true, "opening it here makes the Inbox its Stop");
  assert.equal(wantsPing(d("paused", { delivered_via: "slack", paused_for: "stop_gone" })), true);
  assert.equal(wantsPing(d("paused", { delivered_via: "slack", paused_for: "quiet" })), false);
  assert.equal(wantsPing({ status: "sent", countdown: { state: "awaiting" } }), false);
  assert.equal(wantsPing({ status: "pending" }), false);
  for (const why of Object.keys(HOLD)) assert.ok(HOLD_END[why], why);
});

test("a hold the server reported keeps the page quiet until it ends, and never expires when it has no end", () => {
  const now = Date.parse("2026-12-23T06:00:00Z");
  const held = { id: "d1", why: "quiet", until: "2026-12-23T07:00:00Z" };
  assert.equal(holdOn(held, "d1", now), true);
  assert.equal(holdOn(held, "d2", now), false, "another draft");
  assert.equal(holdOn(held, "d1", Date.parse("2026-12-23T07:00:01Z")), false, "the hold is over");
  assert.equal(holdOn({ id: "d1", why: "paused", until: null }, "d1", now), true);
  assert.equal(holdOn(null, "d1", now), false);
});

test("a hold with no known end is asked about every minute, and no timer is longer than the browser allows", () => {
  const now = Date.parse("2026-12-23T06:00:00Z");
  // No end (everything paused, settings unreadable): the hold is "on" for good, so the page re-asks on a slow timer.
  assert.equal(holdOn({ id: "d1", why: "paused", until: null }, "d1", now + 10 * 86400e3), true);
  assert.equal(heldDelay(null, now), HELD_SLOW_MS);
  assert.equal(HELD_SLOW_MS, 60000);
  // An end: a second past it, never under a second, and clamped to 6 hours (90 days of away would overflow 2^31-1 ms).
  assert.equal(heldDelay("2026-12-23T07:00:00Z", now), 3601000);
  assert.equal(heldDelay("2026-12-23T05:00:00Z", now), 1000, "an end already past: asks at once, but not in a tight loop");
  assert.equal(heldDelay("2027-03-23T06:00:00Z", now), HELD_MAX_MS);
  assert.ok(heldDelay("2099-01-01T00:00:00Z", now) <= 2 ** 31 - 1);
  assert.ok(Object.keys(HOLD).every((why) => HOLD_END[why]), "every hold has words for its end");
});
