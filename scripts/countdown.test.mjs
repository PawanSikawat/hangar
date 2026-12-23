// Self-test for the countdown's pure page parts (ui/countdown.js, #75): `node --test scripts/`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { cdWords, cdLeft, nextPoll, tallyCells, cdPausedLine, cdResumeSends, HOLD } from "../crates/server/ui/countdown.js";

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
