// Self-test for the countdown's pure page parts (ui/countdown.js, #75): `node --test scripts/`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { cdWords, cdLeft, nextPoll, tallyCells, cdPausedLine, cdResumeSends, HOLD, HOLD_END, wantsPing, holdOn, heldDelay, HELD_SLOW_MS, HELD_MAX_MS, seenState, seenStep, SEEN_MS, askOnce } from "../crates/server/ui/countdown.js";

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

// ---- the page's asking, as a pure state machine -------------------------------------------------------

/** Run events through `seenStep`, keeping the state and collecting every result. */
function run(events, now = Date.parse("2026-12-23T06:00:00Z")) {
  let state = seenState();
  const results = [];
  for (const ev of events) {
    const r = seenStep(state, ev, now);
    state = r.state;
    results.push(r);
  }
  return { state, results, last: results.at(-1) };
}
const render = (id = "d1", wants = true) => ({ type: "render", id, wants });
const answered = (hold, extra = {}) => ({ type: "answered", id: "d1", started: false, hold, ...extra });

test("opening an awaiting draft arms one ask, and a redraw before it fires does not arm another", () => {
  const { state, results } = run([render(), render()]);
  assert.deepEqual(results[0].arm, [{ timer: "seen", ms: SEEN_MS }]);
  assert.deepEqual(results[1].clear, ["seen"], "a plain ask is replaced by the next draw's");
  assert.deepEqual(results[1].arm, [{ timer: "seen", ms: SEEN_MS }]);
  assert.equal(state.seen.again, false);
});

test("a hold with no known end re-asks every minute; one with an end asks a second after it, and a long one at most 6 h apart", () => {
  const none = run([render(), { type: "seen-fired" }, answered({ why: "paused", until: null })]).last;
  assert.deepEqual(none.arm, [{ timer: "held", ms: 60000 }], "the timer is armed for a hold with a null end too");
  const soon = run([render(), { type: "seen-fired" }, answered({ why: "quiet", until: "2026-12-23T07:00:00Z" })]).last;
  assert.deepEqual(soon.arm, [{ timer: "held", ms: 3601000 }]);
  const away = run([render(), { type: "seen-fired" }, answered({ why: "away", until: "2027-03-23T06:00:00Z" })]).last;
  assert.deepEqual(away.arm, [{ timer: "held", ms: HELD_MAX_MS }]);
});

test("a redraw while a re-ask is on its way does not cancel it, whatever the hold's end", () => {
  for (const until of [null, "2027-03-23T06:00:00Z", "2026-12-23T07:00:00Z"]) {
    const { state, last } = run([
      render(), { type: "seen-fired" }, answered({ why: "quiet", until }),
      { type: "held-fired", id: "d1", wants: true, visible: true }, // the re-ask is armed (1.5 s)
      render(), // a redraw lands inside that window
    ]);
    assert.deepEqual(last.clear, [], `until ${until}: nothing is cancelled`);
    assert.deepEqual(last.arm, [], `until ${until}: and nothing is armed twice`);
    assert.equal(state.seen?.again, true, `until ${until}: the re-ask is still armed`);
  }
});

test("a redraw while a hold is on neither asks nor cancels what is armed", () => {
  const { state, last } = run([render(), { type: "seen-fired" }, answered({ why: "paused", until: null }), render(), render()]);
  assert.deepEqual([last.clear, last.arm], [[], []]);
  assert.equal(state.heldArmed, true, "the timer after the hold is still there");
});

test("a failed ask is tried again: after the hold's end, or in a minute when there is none", () => {
  const first = run([render(), { type: "seen-fired" }, { type: "failed", id: "d1" }]).last;
  assert.deepEqual(first.arm, [{ timer: "held", ms: 60000 }], "no hold known: a minute");
  const held = run([render(), { type: "seen-fired" }, answered({ why: "quiet", until: "2026-12-23T07:00:00Z" }),
    { type: "held-fired", id: "d1", wants: true, visible: true }, { type: "seen-fired" }, { type: "failed", id: "d1" }]).last;
  assert.deepEqual(held.arm, [{ timer: "held", ms: 3601000 }], "the hold is still on: asked about again when it ends");
  // And the chain goes on: that timer fires, the ask is armed again.
  const again = run([render(), { type: "seen-fired" }, { type: "failed", id: "d1" }, { type: "held-fired", id: "d1", wants: true, visible: true }]).last;
  assert.deepEqual(again.arm, [{ timer: "seen", ms: SEEN_MS }]);
  assert.equal(again.state.seen.again, true);
});

test("the timer after a hold asks only for the draft still open, with the tab shown and the draft still waiting", () => {
  const base = [render(), { type: "seen-fired" }, answered({ why: "paused", until: null })];
  assert.deepEqual(run([...base, { type: "held-fired", id: "d1", wants: true, visible: false }]).last.arm, [], "a hidden tab asks when it is shown");
  assert.deepEqual(run([...base, { type: "held-fired", id: "d2", wants: true, visible: true }]).last.arm, [], "another draft is open");
  assert.deepEqual(run([...base, { type: "held-fired", id: "d1", wants: false, visible: true }]).last.arm, [], "it no longer waits");
  const shown = run([...base, { type: "held-fired", id: "d1", wants: true, visible: false }, { type: "visible", id: "d1", wants: true }]).last;
  assert.deepEqual(shown.arm, [{ timer: "seen", ms: SEEN_MS }]);
});

test("an answer redraws the pane only when it changed what the page says", () => {
  const hold = { why: "quiet", until: "2026-12-23T07:00:00Z" };
  const first = run([render(), { type: "seen-fired" }, answered(hold)]).last;
  assert.equal(first.redraw, true, "a hold the page did not show yet");
  const same = run([render(), { type: "seen-fired" }, answered(hold), { type: "held-fired", id: "d1", wants: true, visible: true }, { type: "seen-fired" }, answered(hold)]).last;
  assert.equal(same.redraw, false, "the same hold again draws nothing");
  const changed = run([render(), { type: "seen-fired" }, answered(hold), { type: "seen-fired" }, answered({ why: "away", until: hold.until })]).last;
  assert.equal(changed.redraw, true);
  const started = run([render(), { type: "seen-fired" }, answered(hold), { type: "seen-fired" }, answered(null, { started: true })]);
  assert.equal(started.last.redraw, true);
  assert.deepEqual(started.last.clear, ["held"], "once it started there is no hold to wait out");
  assert.equal(started.state.held, null);
});

test("switching draft drops what was armed for the last one, and the old hold is not kept", () => {
  const { state, last } = run([render("d1"), { type: "seen-fired" }, answered({ why: "quiet", until: "2026-12-23T07:00:00Z" }), render("d2")]);
  assert.deepEqual(last.clear, ["held"]);
  assert.deepEqual(last.arm, [{ timer: "seen", ms: SEEN_MS }], "the new draft is asked about");
  assert.equal(state.held, null);
  assert.equal(state.id, "d2");
  // An answer that arrives for the draft the page has left changes nothing.
  const late = seenStep(state, { type: "answered", id: "d1", started: true, hold: { why: "quiet", until: null } });
  assert.deepEqual([late.arm, late.clear, late.redraw, late.state.held], [[], [], false, null]);
  // Leaving for no draft (an empty pane) clears the same.
  const empty = run([render("d1"), render(null, false)]).last;
  assert.deepEqual(empty.clear, ["seen"]);
});

test("a draft that no longer waits is not asked about, and leaving the page clears every timer", () => {
  const gone = run([render(), { type: "seen-fired" }, answered({ why: "paused", until: null }), render("d1", false)]);
  assert.deepEqual(gone.last.clear, ["held"]);
  assert.equal(gone.state.held, null);
  const left = run([render(), { type: "seen-fired" }, answered({ why: "paused", until: null }), { type: "held-fired", id: "d1", wants: true, visible: true }, { type: "teardown" }]);
  assert.deepEqual(left.last.clear, ["seen"]);
  assert.deepEqual(left.state, { ...seenState() });
  const both = run([render(), { type: "teardown" }]).last;
  assert.deepEqual(both.clear, ["seen"]);
  const heldToo = run([render(), { type: "seen-fired" }, answered({ why: "paused", until: null }), { type: "teardown" }]).last;
  assert.deepEqual(heldToo.clear, ["held"]);
});

test("a failed ask with the server down is never repeated faster than once a minute, and backs off to ten", () => {
  // The hold ended long ago: its end is no reason to ask again at once.
  let state = seenState();
  let at = Date.parse("2026-12-23T06:00:00Z");
  const step = (ev) => { const r = seenStep(state, ev, at); state = r.state; return r; };
  step(render());
  step({ type: "seen-fired" });
  step(answered({ why: "quiet", until: "2026-12-23T05:00:00Z" })); // already over when told
  const waits = [];
  for (let i = 0; i < 8; i += 1) {
    const fired = step({ type: "held-fired", id: "d1", wants: true, visible: true });
    assert.deepEqual(fired.arm, [{ timer: "seen", ms: SEEN_MS }]);
    step({ type: "seen-fired" });
    const failed = step({ type: "failed", id: "d1" });
    const [held] = failed.arm;
    assert.equal(held.timer, "held");
    waits.push(held.ms);
    at += SEEN_MS + held.ms;
  }
  assert.deepEqual(waits, [60000, 120000, 240000, 480000, 600000, 600000, 600000, 600000]);
  assert.ok(waits.every((ms) => ms >= 60000), "never more than once a minute");
  // A hold that is still on keeps asking when it ends, not sooner; and an answer ends the back-off.
  const live = run([render(), { type: "seen-fired" }, answered({ why: "quiet", until: "2026-12-23T07:00:00Z" }), { type: "seen-fired" }, { type: "failed", id: "d1" }]).last;
  assert.deepEqual(live.arm, [{ timer: "held", ms: 3601000 }]);
  const reset = run([render(), { type: "seen-fired" }, { type: "failed", id: "d1" }, { type: "seen-fired" }, { type: "failed", id: "d1" },
    { type: "seen-fired" }, answered({ why: "paused", until: null }), { type: "seen-fired" }, { type: "failed", id: "d1" }]).last;
  assert.deepEqual(reset.arm, [{ timer: "held", ms: 60000 }], "back to a minute after an answer");
});

test("the tab being shown while hidden-state events arrive, and an ask that fires after a draft switch, change nothing", () => {
  // `visible` for a draft that is not the one open, or one that no longer waits, asks nothing.
  const base = [render("d1"), { type: "seen-fired" }, answered({ why: "paused", until: null })];
  assert.deepEqual(run([...base, { type: "visible", id: "d2", wants: true }]).last.arm, []);
  assert.deepEqual(run([...base, { type: "visible", id: "d1", wants: false }]).last.arm, []);
  // The ask armed for d1 fires after the page moved to d2: the state keeps d2's own ask, and the fire only clears it.
  const { state, last } = run([render("d1"), render("d2"), { type: "seen-fired" }]);
  assert.deepEqual([last.arm, last.clear], [[], []]);
  assert.equal(state.id, "d2");
  assert.equal(state.seen, null);
});

test("an answer after the page was left changes nothing", () => {
  const { state, last } = run([render(), { type: "teardown" }, answered({ why: "quiet", until: null }, { started: true })]);
  assert.deepEqual([last.arm, last.clear, last.redraw], [[], [], false]);
  assert.deepEqual(state, seenState());
});

/** A page's side of one ask, with every outside thing faked and logged. */
function fakeIo(over = {}) {
  const log = [];
  const state = { mounted: true, visible: true };
  const draft = { id: "d1", seen: "s1", status: "pending", countdown: { state: "awaiting" } };
  const io = {
    draft,
    mounted: () => state.mounted,
    visible: () => state.visible,
    shownId: () => "d1",
    post: async (d) => { log.push(["post", d.id, d.seen]); return { started: false, why: "quiet", until: "2026-12-23T07:00:00Z" }; },
    dispatch: (ev) => { log.push(["dispatch", ev.type]); return state.mounted ? { redraw: true } : null; },
    reload: async () => { log.push(["reload"]); },
    redraw: async () => { log.push(["redraw"]); },
    ...over,
  };
  return { io, log, state };
}

test("an ask made and answered reloads and redraws, and asks with the draft's fingerprint", async () => {
  const { io, log } = fakeIo();
  assert.equal(await askOnce(io), "answered");
  assert.deepEqual(log, [["dispatch", "seen-fired"], ["post", "d1", "s1"], ["dispatch", "answered"], ["reload"], ["redraw"]]);
});

test("an ask is not made from a hidden tab, an unmounted page or a draft that no longer waits", async () => {
  for (const [name, mutate] of [
    ["hidden", (s) => { s.visible = false; }],
    ["unmounted", (s) => { s.mounted = false; }],
  ]) {
    const { io, log, state } = fakeIo();
    mutate(state);
    assert.equal(await askOnce(io), "skipped", name);
    assert.ok(!log.some(([k]) => k === "post"), name);
  }
  const { io, log } = fakeIo();
  io.draft.countdown = { state: "running", delivered_via: "inbox" };
  assert.equal(await askOnce(io), "skipped");
  assert.ok(!log.some(([k]) => k === "post"));
});

test("a page left while the ask was in flight is not reloaded or redrawn", async () => {
  const { io, log, state } = fakeIo({ post: async () => { state.mounted = false; return { started: true }; } });
  assert.equal(await askOnce(io), "unmounted");
  assert.deepEqual(log.map(([k]) => k), ["dispatch", "dispatch"], "seen-fired, then the answer (which was told nothing)");
});

test("a reload that fails after the ask was answered is not a failed ask", async () => {
  for (const which of ["reload", "redraw"]) {
    const { io, log } = fakeIo({ [which]: async () => { throw new Error("network"); } });
    assert.equal(await askOnce(io), "answered", which);
    assert.ok(!log.some(([k, t]) => k === "dispatch" && t === "failed"), `${which}: the hold is kept and not retried as a failure`);
  }
  // A failed ask itself is one.
  const { io, log } = fakeIo({ post: async () => { throw new Error("down"); } });
  assert.equal(await askOnce(io), "failed");
  assert.deepEqual(log.map(([k, t]) => t ?? k), ["seen-fired", "failed"]);
});
