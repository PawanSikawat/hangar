// Self-test for away mode's pure side (ui/away.js, #71): `node --test scripts/`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { PRESETS, awayBody, awayBanner, awayCard, awayForm, backNote, deadlineList, insideAway, presetTime } from "../crates/server/ui/away.js";
import { v } from "../crates/server/ui/components.js";
import { todayBlock } from "../crates/server/ui/today.js";

const now = new Date(2026, 11, 22, 10, 0, 0); // Tuesday 22 December 2026, 10:00 local

test("a preset means a moment on the owner's local clock", () => {
  assert.deepEqual(presetTime("tomorrow", now), new Date(2026, 11, 23, 9, 0, 0));
  assert.deepEqual(presetTime("monday", now), new Date(2026, 11, 28, 9, 0, 0));
  assert.deepEqual(presetTime("week", now), new Date(2026, 11, 29, 10, 0, 0));
  assert.deepEqual(presetTime("monday", new Date(2026, 11, 28, 8, 0, 0)), new Date(2027, 0, 4, 9, 0, 0), "a Monday asks for the next one");
  assert.ok(PRESETS.some(([k]) => k === "pick"));
});

test("the request is a preset or a picked future time, and critical alerts break through unless the box is cleared", () => {
  assert.equal(awayBody({ until: "tomorrow" }, now).critical_through, true);
  assert.equal(awayBody({ until: "tomorrow", critical_through: false }, now).critical_through, false);
  assert.equal(awayBody({ until: "tomorrow", critical_through: "no" }, now).critical_through, true, "only an explicit clear");
  assert.equal(awayBody({}, now).until, presetTime("tomorrow", now).toISOString(), "the default");
  const picked = new Date(2026, 11, 24, 14, 0, 0);
  assert.equal(awayBody({ until: "pick", at: "2026-12-24T14:00" }, now).until, picked.toISOString());
  assert.match(awayBody({ until: "pick", at: "" }, now).error, /Pick a day/);
  assert.match(awayBody({ until: "pick", at: "2026-12-22T09:00" }, now).error, /future/);
});

test("the deadlines inside the period are the ones before its end", () => {
  const list = [{ at: "2026-12-23T12:00:00Z" }, { at: "2026-12-30T12:00:00Z" }];
  assert.deepEqual(insideAway(list, "2026-12-25T00:00:00Z"), [list[0]]);
  assert.deepEqual(insideAway(list, "2026-12-22T00:00:00Z"), []);
});

test("the switch says what happens to a deadline inside the period, and that nothing is decided", () => {
  const d = [{ when: "Thu 12:00", subject: "Re: vote", automation: "release-vote", inside: true }, { when: "Mon 10:00", subject: "Digest", automation: "", inside: false }];
  const on = v(deadlineList(d, true));
  assert.match(on, /1 waiting draft has a deadline before you are back/);
  assert.match(on, /last hour, then breaks through/);
  assert.match(on, /stays waiting/);
  assert.match(on, /while you are away/);
  const off = v(deadlineList(d, false));
  assert.match(off, /Critical alerts are off for this period, so its reminder waits too/);
  assert.match(v(deadlineList([{ ...d[1] }], true)), /No waiting draft has a deadline before you are back/);
  assert.equal(v(deadlineList([], true)), "");
  assert.match(v(awayForm({ deadlines: d })), /Nothing is decided for you/);
  assert.match(v(awayForm({ deadlines: d })), /Reminders about stale cases wait too/);
});

test("text from a draft is escaped", () => {
  const html = v(deadlineList([{ when: "x", subject: "<img src=x onerror=alert(1)>", automation: "a", inside: true }], true));
  assert.ok(!html.includes("<img"));
});

test("the banner and the card show the state, and the buttons are the ones every page wires", () => {
  const banner = v(awayBanner({ until_when: "Fri 18:00", critical_through: false }));
  assert.match(banner, /Away until Fri 18:00/);
  assert.match(banner, /critical alerts wait too/);
  assert.match(banner, /data-away="end"/);
  assert.match(banner, /data-away="change"/);
  const on = v(awayCard({ on: true, until_when: "Fri 18:00", started_when: "Mon 18:00", critical_through: true, held: "4 alerts are" }));
  assert.match(on, /4 alerts are held/);
  assert.match(on, /Back now/);
  const off = v(awayCard({ on: false, deadlines: [], held: "" }));
  assert.match(off, /data-away="start"/);
  assert.match(off, /Hangar, welcome back/);
  const broken = v(awayCard({ on: false, deadlines: [], error: "state/away.json cannot be read" }));
  assert.match(broken, /Away cannot be read/);
});

test("Today after a return is one list: what went out and ended first, then what waits, with the deadline that put it there", () => {
  const away = { state: "back", started_when: "Mon 18:00", over_when: "Fri 09:00", ended_early: true };
  assert.match(v(backNote(away, 2)), /you ended it/);
  assert.match(v(backNote(away, 1)), /1 thing waits/);
  assert.match(v(backNote(away, 0)), /Nothing waits for you/);
  const line = (kind, title, o = {}) => ({ kind, title, detail: "", automation: null, when: "x", href: "#", need: null, ...o });
  const t = {
    since_known: true, since_when: "Mon 18:00", quiet: null, away,
    now: { lines: [line("draft", "Re: vote", { deadline_when: "Thu 12:00" })], more: 0, unreadable: [] },
    news: { lines: [line("auto_sent", "Release note")], counts: [], capped: [], total: 1, unreadable: [] },
    next: { lines: [], more: 0, unreadable: [] },
  };
  const page = v(todayBlock(t, {}));
  assert.ok(page.indexOf("While you were away") < page.indexOf("Waiting for you"), "what happened first, then what waits");
  assert.match(page, /deadline Thu 12:00/);
  assert.match(page, /soonest deadline first/);
  // Not back: the page is as it was, and the Away… switch is on it; while away the banner has the buttons instead.
  const plain = v(todayBlock({ ...t, away: null }, {}));
  assert.ok(plain.indexOf("Now") < plain.indexOf("Since you were last here"));
  assert.match(plain, /data-away="start"/);
  assert.ok(!v(todayBlock({ ...t, away: { state: "on" } }, {})).includes('data-away="start"'));
});
