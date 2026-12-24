// Self-test for the words of the digest time and quiet hours suggestions (ui/rhythm.js, #76): `node --test scripts/`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { resolve } from "node:path";

const m = await import(resolve(import.meta.dirname, "../crates/server/ui/rhythm.js"));
const status = (o = {}) => ({ log_on: true, skipped: [], digest_set: true, have: { decision_days: 12, action_days: 20, actions: 200, days_seen: 25 }, need_digest_days: 8, need_quiet_days: 14, need_quiet_actions: 30, ...o });
const little = { decision_days: 5, action_days: 9, actions: 21, days_seen: 9 };
const text = (notes) => notes.map((n) => `${n[1]} ${n[2]}`).join(" | ");

test("with the friction log off the page says why nothing is suggested, and says only that", () => {
  const s = m.rhythmStatus(status({ log_on: false, have: null }));
  assert.equal(s.length, 1);
  assert.equal(s[0][0], "warn");
  assert.match(s[0][2], /friction log is off/);
  assert.equal(m.rhythmStatus(status({ log_on: false }), { covered: new Set(["digest"]) })[0][0], "warn", "still said while something older is shown");
});

test("too little data says how much there is and how much is needed, one line for each facet", () => {
  const notes = m.rhythmStatus(status({ have: little }));
  assert.equal(notes.length, 2);
  assert.match(notes[0][1], /Not enough decisions yet for a digest time/);
  assert.match(notes[0][2], /needs 8 days on which you decided a draft \(you have 5\)/);
  assert.match(notes[1][2], /Quiet hours need 14 days of use and 30 things you did \(you have 9 days and 21\)/);
});

test("no digest set has its own title, not the 'not enough data' one", () => {
  const notes = m.rhythmStatus(status({ digest_set: false }));
  assert.equal(notes.length, 1);
  assert.equal(notes[0][1], "No digest time is set.");
});

test("the line for a facet that still lacks data stays while the other has an offer; an old applied row stops hiding it", () => {
  const digestOffered = m.covered([{ facet: "alerts.digest", status: "pending", created_at: "2026-12-01T00:00:00Z" }]);
  const notes = m.rhythmStatus(status({ have: { ...little, decision_days: 12 } }), { covered: digestOffered });
  assert.equal(notes.length, 1);
  assert.match(notes[0][2], /Quiet hours need 14 days/, "quiet hours lack data while the digest has an offer");
  const now = Date.parse("2026-12-24T00:00:00Z");
  const recent = m.covered([{ facet: "alerts.digest", status: "applied", decided_at: "2026-12-10T00:00:00Z" }], now);
  const old = m.covered([{ facet: "alerts.digest", status: "applied", decided_at: "2026-11-10T00:00:00Z" }], now);
  assert.ok(recent.has("digest") && !old.has("digest"), "30 days");
  assert.equal(m.covered([{ facet: "alerts.quiet.slack", status: "dismissed", created_at: "2026-12-23T00:00:00Z" }], now).size, 0);
});

test("enough data and nothing to suggest says so, and how often Hangar looks", () => {
  const notes = m.rhythmStatus(status());
  assert.equal(notes[0][0], "ok");
  assert.match(notes[0][2], /when you open this page, and every 15 minutes while it runs/);
  assert.equal(m.rhythmStatus(status({ skipped: ["alerts.digest", "alerts.quiet"] }))[0][1], "You told Hangar not to suggest these.");
  const one = m.rhythmStatus(status({ skipped: ["alerts.digest"], have: { decision_days: 0, action_days: 0, actions: 0, days_seen: 20 } }));
  assert.doesNotMatch(text(one), /digest time/, "a skipped facet is not asked for");
});

test("titles, lines, what Undo puts back and whether it is offered read from the facts", () => {
  const digest = { facet: "alerts.digest", status: "applied", from: "09:00", to: "08:00", from_words: "09:00", to_words: "08:00", rhythm: { kind: "digest", holds: true } };
  const quiet = { facet: "alerts.quiet.slack", status: "applied", from_words: "off", to_words: "21:30 to 08:00 every night", rhythm: { kind: "quiet", target: "slack", target_name: "Slack", holds: false } };
  assert.equal(m.rhythmTitle(digest), "Move the digest to 08:00");
  assert.equal(m.rhythmTitle(quiet), "Quiet hours for Slack: 21:30 to 08:00 every night");
  assert.equal(m.rhythmDone(digest), "Digest at 08:00");
  assert.deepEqual(m.rhythmLines(digest), [["-", "digest_at: 09:00"], ["+", "digest_at: 08:00"]]);
  assert.deepEqual(m.rhythmLines(quiet), [["-", "slack_quiet: off"], ["+", "slack_quiet: 21:30 to 08:00 every night"]]);
  assert.equal(m.rhythmBack(digest), "the digest back to 09:00");
  assert.equal(m.rhythmBack(quiet), "quiet hours back to off", "never 'puts off back'");
  assert.ok(m.canUndo(digest) && !m.canUndo(quiet), "only while the setting still holds what was written");
  assert.ok(!m.canUndo({ ...digest, status: "undone" }));
  assert.ok(m.isRhythm(quiet) && !m.isRhythm({ facet: "trigger.routine" }));
});

test("the History fold stays open once the owner opened it or decided something, and a page without storage forgets", () => {
  assert.equal(m.historyWanted(), false, "no storage: closed");
  m.wantHistory(true);
  const mem = new Map();
  globalThis.sessionStorage = { getItem: (k) => mem.get(k) ?? null, setItem: (k, v) => mem.set(k, v) };
  assert.equal(m.historyWanted(), false);
  m.wantHistory(true);
  assert.equal(m.historyWanted(), true);
  m.wantHistory(false);
  assert.equal(m.historyWanted(), false);
  globalThis.sessionStorage = { getItem: () => { throw new Error("blocked"); }, setItem: () => { throw new Error("blocked"); } };
  m.wantHistory(true);
  assert.equal(m.historyWanted(), false, "storage that throws is no storage");
  delete globalThis.sessionStorage;
});
