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

const WORDS = { body: "the text", subject: "the subject", target: "the target", rule: "the rule" };

/** The notice: nothing was decided, what changed if it can be said, and that the owner's edits are kept. */
export function changedNotice(changed, kept) {
  const what = changed.length ? `${changed.map((n) => WORDS[n] || n).join(" and ")} changed` : "it changed";
  return `While you were looking, ${what}. Nothing was decided${kept ? "; your edits are kept" : ""}: read it again, then decide.`;
}
