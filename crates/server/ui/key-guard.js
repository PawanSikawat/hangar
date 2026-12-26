// A quiet moment for decision keys after an item was drawn again under the owner's hands (#62). A key the
// owner meant for a text field (an `a` in a body) must never decide an item because a redraw moved focus
// off the field a moment before it landed. After such a redraw the single-key decisions (a, r, d, Enter on a
// recommendation, a digit) do nothing for a short while; typing in a focused field is unaffected, since the
// page's shortcuts never fire there. Pure (the clock is an argument), so a test runs it.

/** How long decision keys stay quiet after an item changed under the pane. */
export const QUIET_MS = 3000;

/** How long decision keys stay quiet after another item was opened for the owner (the next draft after a decision). */
export const SETTLE_MS = 1500;

/** A key that is being held down (auto-repeat) does one thing only on its first press: the list keys j and k keep
 *  moving, every other page key (one that decides, starts or changes something) ignores the repeats. */
export const heldKey = (e) => !!e.repeat && e.key !== "j" && e.key !== "k";

export function createGuard(now, quietMs = QUIET_MS) {
  let until = 0;
  return {
    /** An item was just drawn again because it changed. */
    arm(ms = quietMs) { until = Math.max(until, now() + ms); },
    /** Whether decision keys are quiet right now. */
    quiet() { return now() < until; },
  };
}

/** The one guard the page's decision keys ask. */
export const keyGuard = createGuard(() => performance.now());
