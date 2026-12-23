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

/** How long the page is open on a draft before it tells Hangar so. */
export const SEEN_MS = 1500;

/** The state of the page's "I am open on this draft" asking. */
export const seenState = () => ({
  id: null, // the draft the page is on
  held: null, // the hold the server last reported for it: { id, why, until }
  seen: null, // the ask that is armed (1.5 s from firing): { again } (true for a re-ask), or null
  heldArmed: false, // the timer that asks again after a hold is armed
  fails: 0, // asks in a row that could not be made (the back-off)
});

/** How long to wait to ask again after a failed ask: when the hold ends if it still lasts, else a minute, doubling to ten. */
export function retryDelay(held, fails, now = Date.now()) {
  if (held?.until && new Date(held.until).getTime() > now) return heldDelay(held.until, now);
  return Math.min(10 * 60_000, HELD_SLOW_MS * 2 ** Math.min(fails, 10));
}

/**
 * The page's timers as a pure decision: given an event and the state, what to clear and what to arm, and whether to draw
 * the pane again. The page applies the result and does nothing else with timers (so a rule here is a rule on the page).
 *
 * Events (all carry `id`, the draft the page is on now, or null):
 *   render       the pane was drawn            { wants }  wants: the draft is one to tell Hangar about (`wantsPing`)
 *   visible      the tab was shown             { wants }
 *   held-fired   the timer after a hold fired  { wants, visible }
 *   seen-fired   the armed ask's time came (the page then asks, if it still may)
 *   answered     the server answered           { started, hold }  hold: { why, until } or null
 *   failed       the ask could not be made
 *   teardown     the page was left
 *
 * Result: `{ state, clear: ["seen" | "held"], arm: [{ timer, ms }], redraw }`.
 */
export function seenStep(s, ev, now = Date.now()) {
  const state = { ...s };
  const out = { state, clear: [], arm: [], redraw: false };
  const clearSeen = () => { if (state.seen) out.clear.push("seen"); state.seen = null; };
  const clearHeld = () => { if (state.heldArmed) out.clear.push("held"); state.heldArmed = false; };
  const armSeen = (again) => { clearSeen(); state.seen = { again }; out.arm.push({ timer: "seen", ms: SEEN_MS }); };
  const armHeld = (ms) => { clearHeld(); state.heldArmed = true; out.arm.push({ timer: "held", ms }); };
  switch (ev.type) {
    case "render":
      if (state.id !== ev.id) {
        // Another draft (or none): what was armed for the last one is not this one's.
        if (state.held && state.held.id !== ev.id) state.held = null;
        clearHeld();
        clearSeen();
        state.id = ev.id;
      }
      if (!ev.wants) { clearSeen(); clearHeld(); state.held = null; break; }
      // A re-ask that is on its way is never cancelled by a redraw, and a hold the server reported keeps the page quiet
      // (both are checked before anything is cleared).
      if (state.seen?.again || holdOn(state.held, ev.id, now)) break;
      armSeen(false);
      break;
    case "visible":
      if (!ev.wants || state.id !== ev.id) break;
      clearHeld();
      armSeen(true);
      break;
    case "held-fired":
      state.heldArmed = false;
      if (ev.wants && ev.visible && state.id === ev.id) armSeen(true);
      break;
    case "seen-fired":
      state.seen = null;
      break;
    case "answered": {
      if (state.id !== ev.id) break;
      const before = JSON.stringify(state.held);
      state.fails = 0;
      state.held = ev.hold ? { id: ev.id, why: ev.hold.why, until: ev.hold.until || null } : null;
      // The hold ends by itself: ask again once it has (every minute when its end is not known, at most 6 hours apart).
      if (state.held) armHeld(heldDelay(state.held.until, now)); else clearHeld();
      out.redraw = !!ev.started || JSON.stringify(state.held) !== before;
      break;
    }
    case "failed":
      if (state.id !== ev.id) break;
      // A network blip or a restart does not end the asking: try again after the hold's end if it still lasts, and
      // otherwise after a minute, then two, up to ten (a server that is down is not asked every few seconds).
      armHeld(retryDelay(state.held, state.fails, now));
      state.fails += 1;
      break;
    case "teardown":
      clearSeen();
      clearHeld();
      state.id = null;
      state.held = null;
      break;
    default:
      break;
  }
  return out;
}

/**
 * One ask, as the page makes it, with everything outside (the network, the pane, the clock) passed in so it can be tested:
 * `io` has `draft` (what is shown), `mounted()`, `visible()`, `shownId()`, `post(draft)`, `dispatch(event)` (the page's
 * `seenStep` applied; null once the page was left), `reload()` and `redraw()`.
 * Returns "skipped", "failed", "unmounted" or "answered".
 */
export async function askOnce(io) {
  const d = io.draft;
  io.dispatch({ type: "seen-fired" });
  // A hidden tab, a page that was left or a draft that no longer waits is not asked about; a tab shown again asks.
  if (!io.mounted() || !d || !io.visible() || !wantsPing(d)) return "skipped";
  // Only the ask itself can fail it: an error reloading afterwards says nothing about the answer that was got.
  let a;
  try {
    a = await io.post(d);
  } catch {
    io.dispatch({ type: "failed", id: d.id });
    return "failed";
  }
  const hold = a && !a.started && HOLD[a.why] ? { why: a.why, until: a.until || null } : null;
  const r = io.dispatch({ type: "answered", id: d.id, started: !!a?.started, hold });
  // The page was left while the ask was on its way: nothing is reloaded or drawn on a page that is gone.
  if (!r) return "unmounted";
  try {
    await io.reload();
    // Drawn again only when the answer changed what the page says, through the path that keeps what is being typed.
    if (r.redraw && io.mounted() && io.shownId() === d.id) await io.redraw();
  } catch {
    // The page catches up with the next update; the hold the server reported stands.
  }
  return "answered";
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
