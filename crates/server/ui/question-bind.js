// Answering a question (#46): the page's own handlers, the ones its buttons had before, wired to the
// block `question.js` draws. Enter, a digit and a click all press the same button (`press`), so there
// is no second path to answer by. Which key does what, and the timing, are in `question-keys.js`.

import { record } from "./friction.js";
import { keyGuard } from "./key-guard.js";
import { guarded, keyAction, press, session } from "./question-keys.js";

const clock = () => performance.now();

// ---- what is on screen -------------------------------------------------------------

/** The block Enter and the digits act on: the first bound with `primary`. */
let primary = null;
const sessions = new Map();
/** The address each open question was drawn at. */
const openedAt = new Map();

function sessionFor(key) {
  if (!sessions.has(key)) sessions.set(key, session(record, clock));
  return sessions.get(key);
}

/**
 * Wire the block inside `root` to the page's `handlers` (`{ choiceId: async () => … }`, resolving
 * `false` when nothing was decided, e.g. a dialog cancelled). `id` names the question (an Inbox row
 * key, a run and cause): a redraw of the same one is not a new question. `primary` (default) makes
 * Enter and the digits act on it, and focuses the recommended button when the question is new.
 */
export function bindQuestion(root, q, handlers, { id, primary: isPrimary = true } = {}) {
  const block = root?.matches?.(".q") ? root : root?.querySelector?.(".q");
  if (!block || !q) return;
  const ids = q.choices.map((c) => c.id).filter((c) => handlers[c]);
  const sess = sessionFor(id || q.kind);
  const fresh = sess.open(id || q.kind, q.kind, !!q.recommended && ids.includes(q.recommended));
  openedAt.set(id || q.kind, location.hash);
  const key = id || q.kind;
  block.querySelectorAll("[data-q]").forEach((b) => {
    const choice = b.dataset.q;
    b.onclick = async () => {
      // One answer at a time per question, across redraws (`guarded`): a second press while the first is being
      // carried out does nothing.
      if (!handlers[choice]) return;
      const r = await guarded(key, () => handlers[choice]());
      if (r.ran && r.value !== false) sess.resolve(choice, q.recommended);
    };
  });
  if (!isPrimary) return;
  primary = { block, recommended: ids.includes(q.recommended) ? q.recommended : null, ids };
  if (fresh && primary.recommended) block.querySelector(`[data-q="${primary.recommended}"]`)?.focus({ preventScroll: true });
}

const typing = (el) => !!el && (el.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName));
const interactive = (el) => !!el && el !== document.body && (/^(A|BUTTON|SUMMARY|INPUT|TEXTAREA|SELECT)$/.test(el.tagName) || el.isContentEditable || el.tabIndex >= 0);

function onKey(e) {
  if (!primary || !primary.block.isConnected) return;
  // Just after an item was drawn again for a change, no key decides (key-guard.js, #62).
  if (keyGuard.quiet()) return;
  const a = document.activeElement;
  const mine = a && primary.block.contains(a) && a.dataset?.q;
  const target = !interactive(a) ? "none" : mine ? (a.dataset.q === primary.recommended ? "recommended" : "choice") : "other";
  // A highlighted row other than the open one: its Enter opens that row first, never acting unseen (ui.md).
  const row = document.querySelector("#view .list .row.kb");
  const act = keyAction(e, {
    recommended: primary.recommended, ids: primary.ids, target,
    typing: typing(a), dialog: !!document.querySelector(".scrim"),
    rowHighlighted: !!row && !row.classList.contains("on"),
  });
  if (!act) return;
  e.preventDefault();
  e.stopPropagation();
  if (act.choice) press(primary.block, act.choice);
}

/** The owner moved on: a question opened at another address and not answered is recorded as left.
 *  One drawn again at the new address (the router may redraw before this runs) is a new question, not this one. */
function leaveAll() {
  for (const [key, s] of sessions) {
    if (openedAt.get(key) === location.hash) continue;
    s.leave();
    sessions.delete(key);
    openedAt.delete(key);
  }
}

document.addEventListener("keydown", onKey, true);
window.addEventListener("hashchange", leaveAll);
