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
const { v } = await import(join(dir, "components.js"));

const fig = (runs, sent_by_you, sent_on_own, closed, spend_usd, owner_secs) => ({ runs, sent_by_you, sent_on_own, closed, spend_usd, owner_secs });
const recap = (o = {}) => ({
  on: true, day: "monday", channel: "slack", channel_name: "Slack", send_time: "09:00", next_send: "Mon 28 Dec 09:00",
  this_week: { from_when: "Mon 14 Dec", to_when: "Sun 20 Dec", figures: fig(143, 21, 31, 6, 18.4, 5160), owner_words: "1 hour 26 minutes" },
  last_week: { from_when: "Mon 7 Dec", to_when: "Sun 13 Dec", figures: fig(131, 34, 12, 4, null, 7920), owner_words: "2 hours 12 minutes" },
  first_week: false, owner_time_note: null,
  next: { suggestion: { id: "s-1" }, headline: "Let Team note drafts from pr-digest send on their own", reason: "You approved 14 Team note drafts unchanged over 6 days.", effect_n: 14, effect_unit: "decisions" },
  others: 2, ...o,
});
const draw = (x) => v(r.recapCard(x));

test("off draws nothing: no card, and no card without a week", () => {
  assert.equal(draw(recap({ on: false })), "");
  assert.equal(draw(null), "");
  assert.equal(draw(recap({ this_week: null })), "");
});

test("this week and last week sit side by side, with the one next step and Accept", () => {
  const h = draw(recap());
  for (const t of ["143", "131", "Drafts you sent", "$18.40", "none reported", "1 hour 26 minutes", "2 hours 12 minutes", "Mon 14 Dec to Sun 20 Dec", "Mon 7 Dec to Sun 13 Dec beside it"]) assert.ok(h.includes(t), t);
  assert.ok(h.includes('data-recap-accept="s-1"') && h.includes("Accept"), "Accept carries the suggestion's id");
  assert.ok(h.includes("14 decisions · counted, not estimated") && h.includes('href="#/inbox/s-1"'));
  assert.ok(h.includes("2 other suggestions wait"));
  assert.ok(h.includes("Sent to Slack on Mondays at 09:00") && h.includes("Next: Mon 28 Dec 09:00"));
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

test("no suggestion with a measured count: no next step, nothing invented", () => {
  const h = draw(recap({ next: null, others: 1 }));
  assert.ok(h.includes("No change to suggest") && h.includes("1 other suggestion waits") && !h.includes("Accept"));
  assert.ok(draw(recap({ next: null, others: 0 })).includes("No change to suggest"));
});

test("a card with no channel says it is this card only", () => {
  const h = draw(recap({ channel: null, channel_name: null, next_send: null }));
  assert.ok(h.includes("Not sent anywhere: this card only"));
});

test("text from a definition or a run is escaped", () => {
  const n = recap().next;
  const h = draw(recap({ next: { ...n, headline: "<img src=x onerror=alert(1)> <b>x</b>", reason: "<script>alert(1)</script>" } }));
  assert.ok(!h.includes("<img") && !h.includes("<script") && !h.includes("<b>x"), h);
  assert.ok(h.includes("&lt;img src=x onerror=alert(1)&gt;") && h.includes("&lt;script&gt;"));
});

test("the message a channel gets is four counts, one fixed sentence and a link", () => {
  const c = { runs: 143, sent_by_you: 21, sent_on_own: 31, closed: 6 };
  assert.equal(
    r.recapMessage(c, false),
    "Hangar's weekly recap: 143 runs, 21 drafts sent by you, 31 drafts sent on their own, 6 cases closed. Open: http://127.0.0.1:7878/#/today",
  );
  assert.ok(r.recapMessage(c, true).includes(" A change that could need you less is suggested. Open: "));
  assert.ok(r.recapMessage({ runs: 1, sent_by_you: 1, sent_on_own: 0, closed: 1 }).includes("1 run, 1 draft sent by you, 0 drafts sent on their own, 1 case closed."));
});

test("the settings: off until a day, the channel waits for it, and the preview is counts only", () => {
  const targets = [["macos", "This Mac"], ["slack", "Slack"]];
  const off = v(r.recapSettings(recap({ on: false, day: null, channel: null, channel_name: null, next_send: null, this_week: null, next: null }), targets));
  assert.ok(off.includes("Off until you pick a day.") && off.includes("disabled") && !off.includes('data-recap="message"'));
  const on = v(r.recapSettings(recap(), targets));
  assert.ok(on.includes("Picking a day never sends at once: the first message is Mon 28 Dec 09:00."));
  assert.ok(on.includes('data-recap="message"') && on.includes("143 runs, 21 drafts sent by you") && on.includes("A change that could need you less is suggested."));
  assert.ok(on.includes('<option value="monday" selected>') || on.includes('value="monday" selected'), "the day is selected");
  assert.equal(r.RECAP_DAYS.length, 7);
  const cardOnly = v(r.recapSettings(recap({ channel: null, channel_name: null, next_send: null }), targets));
  assert.ok(cardOnly.includes("It is on Today from now on.") && !cardOnly.includes('data-recap="message"'));
});
