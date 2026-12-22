// The keys and the bookkeeping of a question (#46), apart from the page so they can be tested
// without one. No imports: nothing here reads the DOM except through what it is handed.
//
// What a key does:
//  - Enter accepts the recommended choice, if there is one. With none, Enter does nothing.
//  - 1..9 choose the nth choice, recommended or not.
//  - Neither acts while the owner is typing, while a dialog is open, with a modifier held, when a
//    list row other than the open one is highlighted (that Enter opens the row first), or when focus
//    is on something else (a link or another button keeps its own Enter).
//  - A held key (`repeat`) never decides: it is swallowed, so one press is one decision. That holds
//    with a dialog open too: a held Enter that opened a confirmation must not auto-repeat into its
//    focused button (`enterGate` below keeps any dialog from taking the Enter that opened it).

/** The choice a key means, `{ swallow: true }` for a repeat to ignore, or null (not ours). */
export function keyAction(ev, { recommended = null, ids = [], target = "none", typing = false, dialog = false, rowHighlighted = false } = {}) {
  if (ev.metaKey || ev.ctrlKey || ev.altKey) return null;
  const n = /^[1-9]$/.test(ev.key) ? Number(ev.key) : 0;
  // A repeat of a deciding key is never let through to what has focus (a dialog's confirm button included),
  // unless the owner is typing in a field.
  if (ev.repeat && !typing && (ev.key === "Enter" || (n && n <= ids.length))) return { swallow: true };
  if (typing || dialog) return null;
  if (ev.key === "Enter") {
    // Another control's own Enter (a link, a field); a highlighted row's Enter opens that row.
    if (target === "other" || rowHighlighted) return null;
    // Another choice's button, reached with Tab: its own click, once.
    if (target === "choice") return ev.repeat ? { swallow: true } : null;
    if (!recommended) return null;
    return ev.repeat ? { swallow: true } : { choice: recommended };
  }
  if (!n || n > ids.length || target === "other") return null;
  return ev.repeat ? { swallow: true } : { choice: ids[n - 1] };
}

/** Press a choice by clicking its button: the one path every way of answering takes. False when there is no live button. */
export function press(root, id) {
  if (!/^[a-z_]+$/.test(id)) return false;
  const b = root.querySelector(`[data-q="${id}"]`);
  if (!b || b.disabled) return false;
  b.click();
  return true;
}

const inFlight = new Set();

/**
 * Run `fn` for the question `key` unless an answer to it is still being carried out. The set lives here, not in
 * one binding: a live redraw during a slow answer (a re-check, a test message) draws the question again and binds
 * it anew, and a second press on that new block must not post the same thing again. One answer at a time per
 * question, whichever choice it was. Returns `{ ran: false }` when one was in flight, else `{ ran: true, value }`.
 */
export async function guarded(key, fn) {
  if (inFlight.has(key)) return { ran: false };
  inFlight.add(key);
  try {
    return { ran: true, value: await fn() };
  } finally {
    inFlight.delete(key);
  }
}

/** How long a decision keeps a redraw of the same question from counting as a new one, in ms. */
const SETTLE_MS = 10000;

/**
 * Times one question at a time for the friction log. `record(kind, fields)` takes `question.resolved`
 * (element: the kind, count: 1 when a recommendation was shown, flag: it was the one taken, duration_ms)
 * and `question.left` (the same, for a question opened and left with no answer).
 */
export function session(record, clock) {
  let cur = null;
  let last = { key: "", at: -Infinity };
  const fields = (c, extra = {}) => ({ element: c.kind, count: c.shown ? 1 : 0, duration_ms: Math.round(clock() - c.at), ...extra });
  return {
    /** The question `key` of `kind` is on screen. True when it is new (to focus it); a redraw of the same one is not. */
    open(key, kind, shown) {
      if (cur && cur.key === key) { cur.shown = shown; return false; }
      // The one just decided, drawn again while the page catches up, is not a new question.
      if (last.key === key && clock() - last.at < SETTLE_MS) return false;
      this.leave();
      cur = { key, kind, shown, at: clock() };
      return true;
    },
    /** A choice was pressed: the question is answered (a cancelled dialog is not an answer). */
    resolve(choice, recommended) {
      if (!cur) return;
      record("question.resolved", fields(cur, { flag: choice === recommended }));
      last = { key: cur.key, at: clock() };
      cur = null;
    },
    /** The page moved on: a question opened and never answered is recorded as left. */
    leave() {
      if (!cur) return;
      record("question.left", fields(cur, { flag: false }));
      cur = null;
    },
  };
}

/**
 * Keeps a dialog from taking the Enter that opened it, or a held one. Wire `down`/`up` to every keydown and
 * keyup (capture) and `lost` to the window losing focus; call `opened()` as each dialog opens and ask
 * `allows(ev)` of each keydown it would get. An Enter is allowed once it is a fresh press: not a repeat, and
 * not the one still held when the dialog opened.
 */
export function enterGate() {
  let held = false;
  let stale = false;
  return {
    down(ev) { if (ev.key === "Enter") held = true; },
    up(ev) { if (ev.key === "Enter") { held = false; stale = false; } },
    lost() { held = false; stale = false; },
    opened() { stale = held; },
    allows(ev) { return ev.key !== "Enter" || !(ev.repeat || stale); },
  };
}
