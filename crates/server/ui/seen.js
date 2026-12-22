// When the owner has actually looked at Today (#49). "Since you were last here" moves forward only when
// the page was on screen: after a few seconds with the page visible, or when the owner leaves it having
// seen it for a moment. A background refresh, a hidden tab and a page left at once never count, so news
// does not vanish unread. Pure (the clock, the timers and the visibility are arguments), so a test runs it.

/** Visible this long with one draw on screen: it was looked at. */
export const SEEN_AFTER_MS = 4000;
/** Leaving counts only if the last draw was visible at least this long. */
export const LEAVE_AFTER_MS = 1500;

/**
 * `send(at)` is called with the `generated_at` of the Today that was looked at, at most once per draw.
 * Call `drawn(at)` after each draw (the first and every refresh), `visibility()` when the tab's visibility
 * changes, and `leave()` when the page is left.
 */
export function seenTracker({ send, visible, now, setTimer, clearTimer, afterMs = SEEN_AFTER_MS, leaveMs = LEAVE_AFTER_MS }) {
  let shown = null; // the draw on screen
  let sent = null; // the draw already reported
  let since = null; // when the draw became visible, or null while it is hidden
  let timer = null;
  let disposed = false;
  const stop = () => {
    if (timer !== null) clearTimer(timer);
    timer = null;
  };
  const report = () => {
    if (shown !== null && shown !== sent) {
      sent = shown;
      send(shown);
    }
  };
  const arm = () => {
    stop();
    if (shown === null || shown === sent) return;
    if (!visible()) {
      since = null;
      return;
    }
    since = since ?? now();
    timer = setTimer(() => {
      timer = null;
      report();
    }, afterMs);
  };
  return {
    drawn(at) {
      if (disposed) return;
      shown = at;
      since = null; // a new draw is looked at from now, however long the page was open
      arm();
    },
    visibility() {
      if (visible()) arm();
      else {
        stop();
        since = null;
      }
    },
    leave() {
      stop();
      disposed = true;
      if (visible() && since !== null && now() - since >= leaveMs) report();
      shown = null;
      since = null;
    },
  };
}
