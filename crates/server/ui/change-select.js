// Change… (#83): the small pure parts of the proposal dialog, with no imports so `node --test scripts/` can run
// them (scripts/change-select.test.mjs). The server decides what is written; this only mirrors its arithmetic so the
// summary line follows a tick at once. Apply sends the ticks back, and the server works them out again.

/** What the ticks leave in: a widening change only when ticked, and a change only when everything it needs is in. */
export function select(changes, ticked) {
  const left = new Map(changes.filter((c) => c.widening.length && !ticked.has(c.id)).map((c) => [c.id, { why: "not_ticked", needs: null }]));
  for (let again = true; again;) {
    again = false;
    for (const c of changes) {
      if (left.has(c.id)) continue;
      const d = c.depends_on.find((x) => left.has(x) || !changes.some((y) => y.id === x));
      if (d !== undefined) { left.set(c.id, { why: "needs", needs: d }); again = true; }
    }
  }
  const included = changes.filter((c) => !left.has(c.id)).map((c) => c.id);
  const widening = changes.filter((c) => c.widening.length);
  return {
    included,
    left_out: changes.filter((c) => left.has(c.id)).map((c) => ({ id: c.id, ...left.get(c.id) })),
    applying: included.length,
    of: changes.length,
    widening_offered: widening.length,
    widening_ticked: widening.filter((c) => included.includes(c.id)).length,
  };
}

/** "Applying 3 of 7 changes. Left out: 4, 5, 6 (not ticked) and 7 (needs 4)." */
export function summaryLine(sel) {
  const head = `Applying ${sel.applying} of ${sel.of} change${sel.of === 1 ? "" : "s"}.`;
  if (!sel.left_out.length) return head;
  const ids = (xs) => xs.map((x) => x.id).join(", ");
  const unticked = sel.left_out.filter((l) => l.why === "not_ticked");
  const needs = sel.left_out.filter((l) => l.why === "needs");
  const parts = [];
  if (unticked.length) parts.push(`${ids(unticked)} (not ticked)`);
  for (const n of needs) parts.push(`${n.id} (needs ${n.needs})`);
  return `${head} Left out: ${parts.join(" and ")}.`;
}

/** The footer's link: how many widening changes, how many ticked. */
export const wideningLink = (sel) => (sel.widening_offered ? `${sel.widening_offered} widening, ${sel.widening_ticked} ticked` : "");

/** The first widening change that is not ticked yet, for the link to jump to; null when there is none. */
export const firstUnticked = (changes, ticked) => changes.find((c) => c.widening.length && !ticked.has(c.id))?.id ?? null;

/** What the cost line says: a dollar cap on Claude Code, the timeout on the others. */
export const costLine = (v) => (v.max_usd != null ? `at most $${v.max_usd.toFixed(2)} on ${v.tool}` : `${v.tool} reports no cost; the call stops after 3 minutes`);

/** The button that asks again with ticked suggestions: it says what it costs. */
export const againLabel = (v, n) => (n ? `Propose again with ${n} suggestion${n === 1 ? "" : "s"} (${v.max_usd != null ? `up to $${v.max_usd.toFixed(2)}` : "another call"})` : "Propose again");

/** Whether the owner may be offered "Apply anyway": the server said so, and no widening change is in. */
export const anywayOffered = (t, sel) => !!t.anyway && !t.passed && sel.widening_ticked === 0;

/** What a refusal shows and offers, from the server's kind (never from its words). `stuck` is the one that left files
 *  changed: it never says the files are as before and never offers to propose again. */
export function refusalPlan(kind) {
  const plans = {
    stale: { tone: "warn", again: true, back: false, cards: false, asBefore: false, files: false },
    no_load: { tone: "bad", again: true, back: false, cards: true, asBefore: true, files: false },
    stuck: { tone: "bad", again: false, back: false, cards: false, asBefore: false, files: true },
  };
  return plans[kind] || { tone: "warn", again: false, back: true, cards: false, asBefore: false, files: false };
}
