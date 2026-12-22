// An item changed under a pane the owner was editing (#62). The pane is drawn again from the item as it is
// now, and only what the owner actually typed is put back: a field they never touched takes the new value,
// so a change Hangar made to the subject while they edited the body is not overwritten by a stale copy.
// Pure (fields in, what to put back and what changed out), so a test runs it.

/**
 * `before`: the fields as the pane held them, `[{ name, drawn, value }]` (`drawn` is the value the field was
 * drawn with, `value` what it holds now). `fresh`: the redrawn pane's fields, `{ name: drawn value }`.
 * Returns `values` (the owner's own edits, to put back), and `changed`: every field whose drawn value is not
 * what the owner had been shown, which the notice names, including one they edited themselves (their text
 * wins, and they are told Hangar changed it).
 */
export function mergeEdits(before, fresh) {
  const values = {};
  const changed = [];
  for (const f of before) {
    if (f.value !== f.drawn) values[f.name] = f.value;
    if (f.name in fresh && fresh[f.name] !== f.drawn) changed.push(f.name);
  }
  return { values, changed };
}

/**
 * Put the owner's edits back with `set(name, value)`, which says whether the field was there. Returns what was
 * actually restored and what was not (the field is gone: the item is no longer waiting for a decision).
 */
export function putBack(values, set) {
  const restored = [];
  const lost = {};
  for (const [name, value] of Object.entries(values)) {
    if (set(name, value)) restored.push(name);
    else lost[name] = value;
  }
  return { restored, lost };
}

/** The caret to restore in a field that was drawn again: where it was, within the new length. */
export function caret(at, length) {
  if (!at) return null;
  const clamp = (n) => Math.max(0, Math.min(length, n ?? length));
  return [clamp(at.start), clamp(at.end)];
}

const WORDS = { body: "the text", subject: "the subject", target: "the target", rule: "the rule" };
const SHOWN = 280;

/**
 * The notice. Nothing was decided. What changed is named if it can be; the owner's edits are said to be kept only
 * when they were put back, and when they could not be (the item is no longer there to edit) their text is in the
 * notice, so it is not lost.
 */
export function changedNotice(changed, restored, lost = {}) {
  const what = changed.length ? `${changed.map((n) => WORDS[n] || n).join(" and ")} changed` : "it changed";
  const text = Object.values(lost).join("\n");
  if (text) {
    const cut = text.length > SHOWN ? `${text.slice(0, SHOWN)}…` : text;
    return `While you were looking, ${what}, and it is no longer waiting for a decision. Nothing was decided and your edit was not used. Your text: “${cut}”`;
  }
  return `While you were looking, ${what}. Nothing was decided${restored ? "; your edits are kept" : ""}: read it again, then decide.`;
}
