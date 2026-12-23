// Send unless you stop it (#75): the small pure parts the pages share, with no imports so `node --test scripts/` can
// run them (scripts/countdown.test.mjs). The Inbox, Today and the actions' cards draw with them.

/** A time of day, as the owner's browser writes it. */
export const hm = (iso) => new Date(iso).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });

/** Seconds left on a running countdown, never below 0. */
export const cdLeft = (c, now = Date.now()) => Math.max(0, Math.round((new Date(c.sends_at) - now) / 1000));

/** A time left in words: whole minutes up to an hour, then hours and the minutes beyond them, never "60 min" or
 *  "1 h 60 min" and never "1 h 0 min". */
export function cdWords(s) {
  if (s <= 0) return "any moment now";
  if (s < 60) return `${s} s`;
  const minutes = s < 3600 ? Math.ceil(s / 60) : Math.round(s / 60);
  const h = Math.floor(minutes / 60);
  const m = minutes % 60;
  if (h === 0) return `${m} min`;
  return m === 0 ? `${h} h` : `${h} h ${m} min`;
}

/** What holds a countdown that was not started by an open, in the words of the page (`why` of `POST /drafts/:id/seen`). */
export const HOLD = { quiet: "quiet hours", away: "away time", paused: "everything being paused", unreadable: "settings Hangar could not read" };

/** When the hold ends, in the words of the page: "quiet hours end", "away time ends". */
export const HOLD_END = { quiet: "quiet hours end", away: "away time ends", paused: "the pause ends", unreadable: "Hangar can read its settings again" };

/** Whether the open page should tell Hangar it is open on this draft: a countdown that has not started, and one a chat
 *  started whose Stop is that chat's (running, or paused because that Stop is gone), so the Inbox becomes its Stop. */
export function wantsPing(d) {
  const c = d?.countdown;
  if (!c || d.status !== "pending") return false;
  if (c.state === "awaiting") return true;
  const chat = c.delivered_via === "telegram" || c.delivered_via === "slack";
  return chat && (c.state === "running" || (c.state === "paused" && c.paused_for === "stop_gone"));
}

/** How long the page waits before it asks again after a hold: until it ends (a second past), at least a second, at most
 *  6 hours (a timer longer than 2^31-1 ms fires at once, and an away period can last 90 days); a hold with no known end
 *  (everything paused, settings unreadable) is asked about again every minute. An early fire just asks again and gets the
 *  same hold. */
export const HELD_SLOW_MS = 60_000;
export const HELD_MAX_MS = 6 * 3600 * 1000;
export function heldDelay(until, now = Date.now()) {
  if (!until) return HELD_SLOW_MS;
  return Math.min(HELD_MAX_MS, Math.max(1000, new Date(until).getTime() - now + 1000));
}

/** Whether a hold the last ping was told about is still on: the page does not ask again while it is. */
export const holdOn = (held, id, now = Date.now()) => !!held && held.id === id && (!held.until || now < new Date(held.until).getTime());

/** The time a paused countdown sends once it counts again, when it is known: when it resumes plus what it had left. */
export const cdResumeSends = (c) => (c.paused_until && c.resume_left_secs != null ? new Date(new Date(c.paused_until).getTime() + c.resume_left_secs * 1000) : null);

/** Today's words for a countdown that waits: "countdown paused until 07:00, 12 min left", as the mock draws it. */
export function cdPausedLine(c) {
  const left = cdWords(c.resume_left_secs ?? c.left_secs ?? 0);
  return c.paused_until ? `countdown paused until ${hm(c.paused_until)}, ${left} left` : `countdown paused, ${left} left`;
}

/** How long to wait before asking again once a countdown shows 0: at most every 5 seconds, then backing off to 30. */
export const nextPoll = (prev) => Math.min(30000, prev ? prev * 2 : 5000);

/** A friction tally's value and detail. The delayed send's two counts are counts, with the share as the detail:
 *  "14" sent, "3" stopped (18% of countdowns that ended), as the mock draws them; any other tally with a total is a rate. */
export function tallyCells(t, pct) {
  if (t.key === "trust.countdown_sent" || t.key === "trust.countdown_stopped") {
    return { value: String(t.n), detail: t.of ? `${pct(t.n, t.of)} of countdowns that ended (${t.n} of ${t.of})` : "" };
  }
  const detail = t.parts.length ? t.parts.map(([k, n]) => `${k} ${n}`).join(" · ") : t.of ? `${t.n} of ${t.of}` : "";
  return { value: t.of ? pct(t.n, t.of) : String(t.n), detail };
}
