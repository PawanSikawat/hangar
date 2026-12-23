// Self-test for snooze and quiet hours' pure side (ui/quiet.js): `node --test scripts/`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { DAYS, PRESETS, daysText, heldText, isTime, keyOf, limitNote, quietBody, quietText, snoozeBody, snoozedToast, chatName, snoozedWord } from "../crates/server/ui/quiet.js";

test("a snooze asks for a preset, or a picked time in the future, and silences critical alerts only when told to", () => {
  const now = new Date("2026-12-22T10:00:00Z");
  assert.deepEqual(snoozeBody("draft", "d1", { until: "3h" }, now), { kind: "draft", id: "d1", silence_critical: false, preset: "3h" });
  assert.equal(snoozeBody("need", "held:a", { until: "tomorrow", silence_critical: true }, now).silence_critical, true);
  assert.equal(snoozeBody("need", "held:a", { until: "tomorrow", silence_critical: "yes" }, now).silence_critical, false, "only an explicit tick");
  assert.equal(snoozeBody("draft", "d1", {}, now).preset, "3h", "the default");
  const picked = snoozeBody("draft", "d1", { until: "pick", at: "2026-12-22T14:00:00Z" }, now);
  assert.equal(picked.until, "2026-12-22T14:00:00.000Z");
  assert.ok(!("preset" in picked));
  assert.match(snoozeBody("draft", "d1", { until: "pick", at: "" }, now).error, /Pick a day/);
  assert.match(snoozeBody("draft", "d1", { until: "pick", at: "2026-12-22T09:00:00Z" }, now).error, /future/);
  assert.equal(keyOf("need", "held:a"), "need:held:a");
  assert.ok(PRESETS.some(([v]) => v === "pick") && PRESETS.length === 5);
});

test("what the dialog says about a hold or a deadline, and what the toast says when the time was cut short", () => {
  assert.match(limitNote({ held: true })[0], /at most 4 hours/);
  assert.match(limitNote({ held: true })[1], /stays held and blocked/);
  assert.match(limitNote({ deadline: "Wed 09:00" })[0], /Not past Wed 09:00/);
  assert.equal(limitNote({}), null);
  assert.equal(snoozedToast({ clamped: null }, "Tue 14:10"), "Snoozed until Tue 14:10");
  assert.equal(snoozedToast({ clamped: "Snoozed only until its deadline." }, "Tue 14:10"), "Snoozed until Tue 14:10 · Snoozed only until its deadline");
});

test("days read as words", () => {
  assert.equal(DAYS.length, 7);
  assert.equal(daysText([]), "never");
  assert.equal(daysText([0, 1, 2, 3, 4, 5, 6]), "every day");
  assert.equal(daysText([4, 0, 1, 2, 3]), "Mon to Fri");
  assert.equal(daysText([5, 6]), "Sat, Sun");
  assert.equal(daysText([0, 2, 4]), "Mon, Wed, Fri");
  assert.equal(daysText([9, 1]), "Tue");
  assert.equal(quietText({ days: [0, 1, 2, 3, 4, 5, 6], start: "22:00", end: "07:00" }), "22:00 to 07:00, every day");
  assert.equal(quietText({ days: [], start: "22:00", end: "07:00" }), "off");
  assert.equal(quietText(null), "off");
  assert.equal(heldText(0), "nothing held");
  assert.equal(heldText(3), "3 held");
});

test("quiet hours are checked before they are sent, and critical alerts break through unless turned off", () => {
  assert.ok(isTime("00:00") && isTime("23:59") && !isTime("24:00") && !isTime("9:00") && !isTime("") && !isTime(undefined));
  const day = (...on) => Object.fromEntries(on.map((i) => [`day${i}`, true]));
  assert.deepEqual(quietBody({ start: "22:00", end: "07:00", ...day(5, 6) }), { days: [5, 6], start: "22:00", end: "07:00", critical_through: true });
  assert.equal(quietBody({ start: "22:00", end: "07:00", ...day(0), critical_through: false }).critical_through, false, "the explicit opt-out");
  assert.deepEqual(quietBody({ start: "bad", end: "bad" }).days, [], "no days: off, whatever the times");
  assert.match(quietBody({ start: "9", end: "07:00", ...day(0) }).error, /22:00 to 07:00/);
  assert.match(quietBody({ start: "07:00", end: "07:00", ...day(0) }).error, /differ/);
});

test("a snooze asked for in a chat is named from one table, and anything else is the Inbox's (#85)", () => {
  assert.equal(chatName("telegram"), "Telegram");
  assert.equal(chatName("slack"), "Slack");
  assert.equal(chatName("desktop"), null, "an unknown via is never called Telegram");
  assert.equal(chatName(null), null);
  assert.equal(snoozedWord({ via: "slack" }), "snoozed from Slack");
  assert.equal(snoozedWord({ via: null }), "snoozed");
});
