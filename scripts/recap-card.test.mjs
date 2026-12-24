// Self-test for the weekly recap's card and settings (ui/recap.js, #79): `node --test scripts/`.
// The module only imports components.js, so it runs here with no browser.
import { test } from "node:test";
import assert from "node:assert/strict";
import { copyFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const ui = resolve(import.meta.dirname, "../crates/server/ui");
const dir = mkdtempSync(join(tmpdir(), "hangar-recap-card-"));
for (const f of ["recap.js", "components.js"]) copyFileSync(join(ui, f), join(dir, f));
const r = await import(join(dir, "recap.js"));
const { v, esc } = await import(join(dir, "components.js"));

const fig = (runs, sent_by_you, sent_on_own, closed, spend_usd, owner_secs) => ({ runs, sent_by_you, sent_on_own, closed, spend_usd, owner_secs });
const MSG = "Hangar's weekly recap: 143 runs, 21 drafts sent by you, 31 drafts sent on their own, 6 cases closed. Open: http://127.0.0.1:7878/#/today";
const recap = (o = {}) => ({
  on: true, day: "monday", channel: "slack", channel_name: "Slack", channel_ready: true, send_time: "09:00", send_time_from: "the digest time",
  next_send: "Mon 28 Dec 09:00", message: MSG, message_title: "Hangar: your weekly recap",
  this_week: { from_when: "Mon 14 Dec", to_when: "Sun 20 Dec", figures: fig(143, 21, 31, 6, 18.4, 5160), owner_words: "1 hour 26 minutes" },
  last_week: { from_when: "Mon 7 Dec", to_when: "Sun 13 Dec", figures: fig(131, 34, 12, 4, null, 7920), owner_words: "2 hours 12 minutes" },
  first_week: false, owner_time_note: null,
  next: { suggestion: { id: "s-1" }, headline: "Let Team note drafts from pr-digest send on their own", reason: "You approved 14 Team note drafts unchanged over 6 days.", effect_n: 14, effect_unit: "decisions" },
  others: 2, ...o,
});
const draw = (x) => v(r.recapCard(x));
const TARGETS = [["macos", "This Mac"], ["slack", "Slack"]];

test("off draws nothing: no card, and no card without a week", () => {
  assert.equal(draw(recap({ on: false })), "");
  assert.equal(draw(null), "");
  assert.equal(draw(recap({ this_week: null })), "");
});

test("last week and the week before sit side by side, with the one next step and Accept", () => {
  const h = draw(recap());
  for (const t of ["Weekly recap", "The week before", "143", "131", "Drafts you sent", "$18.40", "none reported", "1 hour 26 minutes", "2 hours 12 minutes", "Mon 14 Dec to Sun 20 Dec", "Mon 7 Dec to Sun 13 Dec beside it"]) assert.ok(h.includes(t), t);
  assert.ok(h.includes('data-recap-accept="s-1"') && h.includes("Accept"), "Accept carries the suggestion's id");
  assert.ok(h.includes("14 decisions · counted, not estimated") && h.includes('href="#/inbox/s-1"'));
  assert.ok(h.includes("2 other suggestions wait"));
  assert.ok(h.includes("Sent to Slack on Mondays at 09:00 (the digest time)") && h.includes("Next: Mon 28 Dec 09:00"));
  assert.ok(h.includes("Runs are counted by when they started; spend is every AI-tool call, evals and trials too"), "what the figures count");
});

test("the first week has nothing to compare with, and a dash is not a zero", () => {
  const h = draw(recap({ first_week: true, last_week: null }));
  assert.ok(h.includes("First week: Hangar has nothing from the week before"));
  assert.ok(!h.includes("beside it") && h.includes("—"));
  assert.deepEqual(r.figureRows(recap({ last_week: null, first_week: true }))[0], ["Runs", "143", "—"]);
});

test("with the friction log off the owner's time is left out and says why", () => {
  const off = recap({ owner_time_note: "The friction log is off, so your own time on Hangar is not counted." });
  off.this_week.owner_words = null;
  off.last_week.owner_words = null;
  const h = draw(off);
  assert.ok(h.includes("left out") && h.includes("The friction log is off"));
  assert.ok(!h.includes("minutes"), "no figure for the time");
});

test("a log turned on during the week leaves that week's time out and says so, the other week keeps its own", () => {
  const partial = recap({ owner_time_note: "The friction log was turned on after a week began, so your time for that week is left out: it would be only a part of it." });
  partial.last_week.owner_words = null;
  const h = draw(partial);
  assert.ok(h.includes('data-recap="time-gap"') && h.includes("turned on after a week began"));
  assert.ok(h.includes("1 hour 26 minutes") && h.includes("left out"), "this week's time stays, the week before is left out");
  assert.ok(draw(recap({ this_week: { ...recap().this_week, owner_words: "at least 1 hour 26 minutes" } })).includes("at least 1 hour 26 minutes"));
});

test("no suggestion with a measured count: no next step, nothing invented", () => {
  const h = draw(recap({ next: null, others: 1 }));
  assert.ok(h.includes("No change to suggest") && h.includes("1 other suggestion waits") && !h.includes("Accept"));
  assert.ok(draw(recap({ next: null, others: 0 })).includes("No change to suggest"));
});

test("a card with no channel says it is this card only; a channel that is gone says nothing is sent", () => {
  assert.ok(draw(recap({ channel: null, channel_name: null, next_send: null })).includes("Not sent anywhere: this card only"));
  const h = draw(recap({ channel_ready: false, next_send: null }));
  assert.ok(h.includes("Slack is no longer set up, so nothing is sent.") && !h.includes("Sent to Slack"));
});

test("text from a definition, a note or a channel name is escaped", () => {
  const n = recap().next;
  const h = draw(recap({
    next: { ...n, headline: "<img src=x onerror=alert(1)> <b>x</b>", reason: "<script>alert(1)</script>" },
    owner_time_note: "<b>note</b><img src=y onerror=alert(2)>", channel_name: "<i>Slack</i>",
  }));
  assert.ok(!/<img|<script|<b>note|<i>Slack/.test(h), h);
  for (const t of ["&lt;img src=x onerror=alert(1)&gt;", "&lt;script&gt;", "&lt;b&gt;note&lt;/b&gt;", "&lt;i&gt;Slack&lt;/i&gt;"]) assert.ok(h.includes(t), t);
  const s = v(r.recapSettings(recap({ channel_name: "<i>Slack</i>", message: "<img src=z onerror=alert(3)>" }), TARGETS));
  assert.ok(!/<img|<i>Slack/.test(s) && s.includes("&lt;img src=z"), "the example message is text too");
});

test("the settings: off until a day, the channel waits for it, and the example is the message the engine built", () => {
  const off = v(r.recapSettings(recap({ on: false, day: null, channel: null, channel_name: null, next_send: null, message: null, this_week: null, next: null }), TARGETS));
  assert.ok(off.includes("Off until you pick a day.") && /id="recap-channel"[^>]*disabled/.test(off) && !off.includes('data-recap="message"'));
  const on = v(r.recapSettings(recap(), TARGETS));
  assert.ok(on.includes("Picking a day never sends at once: the first message is Mon 28 Dec 09:00."));
  assert.ok(on.includes('data-recap="message"') && on.includes(esc(MSG)), "the text shown is the text given, word for word");
  assert.ok(on.includes("Example: what Slack gets") && on.includes("with last week's counts"));
  assert.ok(on.includes("at 09:00 (the digest time)") && on.includes("a recap they held is sent when they end"));
  assert.ok(!on.includes("Hangar: your weekly recap"), "the notification's title is for this Mac only");
  assert.ok(v(r.recapSettings(recap({ channel: "macos", channel_name: "This Mac" }), TARGETS)).includes("under the title “Hangar: your weekly recap”"));
  assert.ok(on.includes('<option value="monday" selected>'), "the day is selected");
  assert.equal(r.RECAP_DAYS.length, 7);
  const cardOnly = v(r.recapSettings(recap({ channel: null, channel_name: null, next_send: null }), TARGETS));
  assert.ok(cardOnly.includes("It is on Today from now on.") && !cardOnly.includes('data-recap="message"'));
});

test("both selects are labelled, for a screen reader and for a click on the words", () => {
  const s = v(r.recapSettings(recap(), TARGETS));
  for (const id of ["recap-day", "recap-channel"]) {
    assert.ok(s.includes(`<label for="${id}">`) && new RegExp(`<select id="${id}" name="${id}" aria-label="Weekly recap: `).test(s), id);
  }
});

test("a channel that is no longer set up stays as a disabled choice, so changing the day clears nothing silently", () => {
  const s = v(r.recapSettings(recap({ channel: "teams", channel_name: "Teams", channel_ready: false, next_send: null }), TARGETS));
  assert.ok(s.includes('<option value="teams" selected disabled>Teams (no longer set up)</option>'), s);
  assert.ok(s.includes('data-recap="gone"') && s.includes("Teams is no longer set up, so nothing is sent."));
  assert.ok(!s.includes("the first message is null"), "no date for a channel that is gone");
  const ready = v(r.recapSettings(recap({ channel: "slack" }), TARGETS));
  assert.ok(!ready.includes("no longer set up"));
});

test("when the recap cannot be read the page still has a day and a channel, and Off", () => {
  const s = v(r.recapFallback(TARGETS));
  assert.ok(s.includes('data-recap="unreadable"') && s.includes("Could not read the recap"));
  assert.ok(s.includes('<option value="" selected>Off</option>') && s.includes('id="recap-day"') && s.includes('id="recap-channel"'));
  assert.ok(s.includes('<option value="slack">Slack</option>'));
});
