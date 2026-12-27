// Redrawing a page in place when something changes, and answers that arrive late. Pure (no DOM), so a test runs it.
//
// A page that redraws on every live event must not blank to a skeleton each time (the scroll, an open <details>
// and a button under the pointer are lost), must not run two draws at once (they could finish out of order and
// show an older state), and must wait while the owner is editing it. And an answer that was asked for one page
// must never be drawn into another.

/**
 * `draw(first)` as a page's one way to draw: `first` is true only for the first draw (the one that may show a
 * skeleton). Draws never overlap: one asked for while another is out runs once, after it, with the latest data.
 * `hold(run)` lets a live draw wait for the owner to finish editing (`heldWhileEditing(pane)`).
 * Returns `run()` (a draw, serialised: what the page's own handlers call) and `live()` (a draw for a live event).
 */
export function serialDraw(draw, hold = (run) => run()) {
  let first = true;
  let busy = null;
  let again = false;
  const run = () => {
    if (busy) { again = true; return busy; }
    busy = (async () => {
      try {
        do {
          again = false;
          const f = first;
          first = false;
          await draw(f);
        } while (again);
      } finally { busy = null; }
    })();
    return busy;
  };
  return { run, live: () => hold(run) };
}

/**
 * The identity of one render into `owner`: the returned function says whether it is still the latest. An answer
 * that arrives later checks it and is dropped when the pane has since been drawn again (for another run, pack or
 * item, or for the same one drawn anew), so it never paints, or binds a button, into the wrong page.
 */
export function stamp(owner) {
  const mine = (owner.__stamp = (owner.__stamp ?? 0) + 1);
  return () => owner.__stamp === mine;
}

/** The slot of pack `id`'s page in `host`, or null when the page now shows another pack (or none). */
export function slotFor(host, id) {
  const slot = host.querySelector("#index-slot");
  return slot && slot.dataset.pack === id ? slot : null;
}

/**
 * A list refresh that may be asked for again before it is answered (every keystroke of a search, a filter tab):
 * `const fresh = asked();` at the start, `if (!fresh()) return;` after each `await`. Only the latest ask draws, so
 * a slow answer to an older query never replaces the answer to the one in the box (#88 A07-F008).
 */
export function latestAsk() {
  let n = 0;
  return () => {
    const mine = ++n;
    return () => mine === n;
  };
}
