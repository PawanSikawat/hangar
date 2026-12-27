// The review's findings on away mode's words and form (#71): `node --test scripts/`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { awayBanner, awayCard, awayForm, backMessages, localInput, unreadText, whenText } from "../crates/server/ui/away.js";
import { desktopWords } from "../crates/server/ui/desktop.js";
import { v } from "../crates/server/ui/components.js";

const now = new Date(2026, 11, 22, 10, 0, 0); // Tuesday 22 December 2026, 10:00 local

test("a moment is worded with the server's thresholds: today, tomorrow, a weekday within six days, then the date", () => {
  assert.equal(whenText(new Date(2026, 11, 22, 18, 5), now), "today 18:05");
  assert.equal(whenText(new Date(2026, 11, 22, 9, 0), now), "today 09:00", "a moment that has passed says today, as the server does");
  assert.equal(whenText(new Date(2026, 11, 23, 9, 0), now), "tomorrow 09:00");
  assert.equal(whenText(new Date(2026, 11, 25, 18, 0), now), "Friday 18:00");
  assert.equal(whenText(new Date(2026, 11, 28, 9, 0), now), "Monday 09:00", "six days ahead is still a weekday");
  assert.equal(whenText(new Date(2026, 11, 29, 9, 0), now), "29 Dec 09:00", "seven days ahead is a date");
  assert.equal(whenText(new Date(2027, 0, 4, 9, 0), now), "4 Jan 2027 09:00", "another year says it");
  assert.equal(whenText(new Date(2026, 11, 23, 0, 30), new Date(2026, 11, 22, 23, 50)), "tomorrow 00:30", "by calendar day, not by hours");
});

test("a datetime-local input holds the running period's own end", () => {
  assert.equal(localInput(new Date(2026, 11, 24, 14, 0).toISOString()), "2026-12-24T14:00");
  assert.equal(localInput(new Date(2027, 0, 4, 9, 5).toISOString()), "2027-01-04T09:05");
});

test("the form names the period it was drawn from, and has the line the problem is said in", () => {
  const drawn = v(awayForm({ episode: "e-1" }));
  assert.match(drawn, /<input type="hidden" name="episode" value="e-1">/);
  assert.match(drawn, /data-away-error/);
  assert.match(v(awayForm({})), /name="episode" value=""/, "none: drawn with nothing running");
  assert.match(v(awayForm({ preset: "pick", at: "2026-12-24T14:00" })), /value="2026-12-24T14:00"/, "Change… shows the running end");
  assert.match(v(awayBanner({ until_when: "Friday 18:00", critical_through: true, episode: "e-1" })), /data-episode="e-1"/, "Back now names its period");
});

test("the desktop target is called what the platform calls it", () => {
  const mac = v(awayForm({ words: desktopWords("macos") }));
  const linux = v(awayForm({ words: desktopWords("linux") }));
  assert.match(mac, /every channel and this Mac/);
  assert.match(linux, /every channel and this computer/);
  assert.ok(!linux.includes("this Mac"));
  assert.match(v(backMessages({ words: desktopWords("linux") })), /This computer/);
  assert.ok(!v(backMessages({ words: desktopWords("linux") })).includes("This Mac"));
  const card = v(awayCard({ on: false, deadlines: [], held: "", words: desktopWords("linux") }));
  assert.ok(!card.includes("This Mac") && !card.includes("this Mac"), "nothing on the card says Mac off macOS");
  const onCard = v(awayCard({ on: true, until_when: "Friday 18:00", started_when: "today 08:00", critical_through: true, held: "", episode: "e-1", words: desktopWords("linux") }));
  assert.match(onCard, /data-episode="e-1"/);
});

test("part of what waits could not be read: a warning names it, and an empty list is not read as nothing lapses (#88)", () => {
  const read = (m) => v(awayForm(m));
  // Nothing found and everything read: the true empty state.
  const none = read({ deadlines: [], unread: [] });
  assert.match(none, /No waiting draft has a deadline, so nothing will lapse while you are away\./);
  assert.ok(!none.includes("Could not read"));
  // Part of it unread, nothing listed: the warning, in the server's words with no counts, and no empty state.
  const both = read({ deadlines: [], unread: ["waiting drafts", "held alerts"] });
  assert.match(both, /Could not read the waiting drafts or the held alerts; some deadlines may be missing\. Nothing is listed below, which does not mean nothing will lapse\./);
  assert.match(both, /class="away-unread" role="status"/);
  assert.ok(!both.includes("nothing will lapse while you are away"), "the empty line is not drawn beside the warning");
  // Part unread, some listed: the warning alone.
  const some = read({ deadlines: [{ when: "Friday 08:00", subject: "Reply", automation: "pr-review", inside: true }], unread: ["waiting drafts"] });
  assert.match(some, /Could not read the waiting drafts; some deadlines may be missing\./);
  assert.ok(!some.includes("Nothing is listed below"));
  assert.ok(!some.includes("nothing will lapse"));
  // All read, some listed: no note at all. A server that sends no `unread` is read as all read.
  const listed = read({ deadlines: [{ when: "Friday 08:00", subject: "Reply", automation: "pr-review", inside: true }] });
  assert.ok(!listed.includes("away-unread") && !listed.includes("away-none"));
});

test("the unread labels are the server's own words, escaped", () => {
  assert.equal(unreadText(["held alerts"]), "Could not read the held alerts; some deadlines may be missing.");
  assert.ok(!v(awayForm({ unread: ["<b>x</b>"] })).includes("<b>x</b>"));
});
