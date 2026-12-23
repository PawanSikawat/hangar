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
