// Which need Enter may act on, on the Today page (#49). A live event redraws the page and focus falls to the
// body; the first need may then be a different one, and Enter would press an answer the owner never saw (a
// test message sent to a channel, say). So Enter acts only on a need that has been first, with the same
// question and recommendation, for a moment since the owner could see it. A redraw that changes which need
// is first, or what is recommended for it, takes Enter away until the new one has been on screen that long.
// Pure (the timers and the visibility are arguments), so a test runs it.

/** The first need must have been on screen this long, unchanged, before Enter acts on it. */
export const TRUST_MS = 1500;

/**
 * `onTrust(id)` is called when the need `id` has become the one Enter acts on (the page then binds it as
 * primary). Call `drawn(id)` after every draw with the first need's identity (its key and recommended choice),
 * or null when there is none: it answers whether Enter may act on it right now. `visibility()` when the tab's
 * visibility changes; `leave()` when the page is left.
 */
export function firstNeed({ visible, setTimer, clearTimer, onTrust, trustMs = TRUST_MS }) {
  let id = null;
  let trusted = false;
  let timer = null;
  const stop = () => {
    if (timer !== null) clearTimer(timer);
    timer = null;
  };
  const arm = () => {
    stop();
    if (id === null || trusted || !visible()) return;
    timer = setTimer(() => {
      timer = null;
      if (id !== null && visible()) {
        trusted = true;
        onTrust(id);
      }
    }, trustMs);
  };
  return {
    drawn(next) {
      if (next !== id) {
        id = next;
        trusted = false;
      }
      arm();
      return trusted;
    },
    visibility() {
      // A hidden page earns nothing: the wait starts again when it is shown.
      if (visible()) arm();
      else stop();
    },
    leave() {
      stop();
      id = null;
      trusted = false;
    },
  };
}
