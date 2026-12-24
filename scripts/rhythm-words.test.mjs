// Self-test for the words of the digest time and quiet hours suggestions (ui/rhythm.js, #76): `node --test scripts/`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { resolve } from "node:path";

const m = await import(resolve(import.meta.dirname, "../crates/server/ui/rhythm.js"));
const status = (o = {}) => ({ log_on: true, skipped: [], digest_set: true, have: { decision_days: 12, action_days: 20, actions: 200, days_seen: 25 }, need_digest_days: 8, need_quiet_days: 14, need_quiet_actions: 30, ...o });

test("with the friction log off the page says why nothing is suggested", () => {
  const s = m.rhythmStatus(status({ log_on: false, have: null }));
  assert.equal(s[0], "warn");
  assert.match(s[2], /friction log is off/);
  assert.equal(m.rhythmStatus(status({ log_on: false }), { offered: 2 })[0], "warn", "still said while something older is shown");
});

test("too little data says how much there is and how much is needed, and offers and applied rows speak for themselves", () => {
  const few = m.rhythmStatus(status({ have: { decision_days: 5, action_days: 9, actions: 21, days_seen: 9 } }));
  assert.equal(few[1], "Not enough of your own times yet.");
  assert.match(few[2], /needs 8 days on which you decided a draft \(you have 5\)/);
  assert.match(few[2], /need 14 days of use and 30 things you did \(you have 9 days and 21\)/);
  assert.match(m.rhythmStatus(status({ digest_set: false, have: { decision_days: 0, action_days: 0, actions: 0, days_seen: 1 } }))[2], /set one above/);
  assert.equal(m.rhythmStatus(status(), { offered: 1 }), null);
  assert.equal(m.rhythmStatus(status())[0], "ok", "enough data and nothing to suggest");
  assert.equal(m.rhythmStatus(status({ skipped: ["alerts.digest", "alerts.quiet"] }))[1], "You told Hangar not to suggest these.");
  const one = m.rhythmStatus(status({ skipped: ["alerts.digest"], have: { decision_days: 0, action_days: 0, actions: 0, days_seen: 1 } }));
  assert.doesNotMatch(one[2], /digest/, "a skipped facet is not asked for");
});

test("titles and lines read from the facts", () => {
  const digest = { facet: "alerts.digest", from: "09:00", to: "08:00", from_words: "09:00", to_words: "08:00", rhythm: { kind: "digest" } };
  const quiet = { facet: "alerts.quiet.slack", from_words: "off", to_words: "21:30 to 08:00 every night", rhythm: { kind: "quiet", target: "slack", target_name: "Slack" } };
  assert.equal(m.rhythmTitle(digest), "Move the digest to 08:00");
  assert.equal(m.rhythmTitle(quiet), "Quiet hours for Slack: 21:30 to 08:00 every night");
  assert.deepEqual(m.rhythmLines(digest), [["-", "digest_at: 09:00"], ["+", "digest_at: 08:00"]]);
  assert.deepEqual(m.rhythmLines(quiet), [["-", "slack_quiet: off"], ["+", "slack_quiet: 21:30 to 08:00 every night"]]);
  assert.ok(m.isRhythm(quiet) && !m.isRhythm({ facet: "trigger.routine" }));
});
