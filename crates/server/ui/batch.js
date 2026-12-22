// The pure parts of a batch of similar drafts (#45), kept apart from the page so a test can run them.
//
// What is decided is what was shown. When the batch view opens, the drafts on screen are frozen into a
// snapshot (each with the hash of exactly the text drawn). The request is built from that snapshot minus
// what the owner took out, never from the live list: a refresh can only mark the snapshot stale.

/** Freeze a group as the page draws it: its drafts, each with the hash of its text. */
export function freeze(group) {
  return {
    key: group.key,
    automation_id: group.automation_id,
    action: group.action,
    action_name: group.action_name,
    drafts: group.drafts.map((d) => ({ ...d })),
  };
}

/** How the live group differs from the snapshot: new drafts, drafts whose text changed, drafts that left. */
export function staleness(snapshot, live) {
  const now = new Map((live?.drafts || []).map((d) => [d.id, d]));
  const had = new Set(snapshot.drafts.map((d) => d.id));
  return {
    added: [...now.keys()].filter((id) => !had.has(id)),
    changed: snapshot.drafts.filter((d) => now.has(d.id) && now.get(d.id).text_hash !== d.text_hash).map((d) => d.id),
    gone: snapshot.drafts.filter((d) => !now.has(d.id)).map((d) => d.id),
  };
}

/** True when anything about the live group differs from what is on screen. */
export const isStale = (s) => s.added.length + s.changed.length + s.gone.length > 0;

/** The drafts a decision acts on: the snapshot's, minus those taken out, changed or gone (they are skipped, not sent). */
export function members(snapshot, out, stale) {
  const skip = new Set([...out, ...stale.changed, ...stale.gone]);
  return snapshot.drafts.filter((d) => !skip.has(d.id));
}

/** The request body for a decision: each draft's id and the hash of the text that was drawn. */
export function request(snapshot, out, stale, verb, reason) {
  return { verb, reason: reason || null, drafts: members(snapshot, out, stale).map((d) => ({ id: d.id, text_hash: d.text_hash })) };
}

/**
 * Reload: take the live group as the new snapshot and carry the owner's take-outs over. A draft taken out stays
 * out while it is still in the live group (changed or not: the owner meant to leave it, and reads it again to
 * change their mind). A draft new to the group appears taken out too: nothing the owner has not yet seen
 * is ever included by a reload; "Put back" adds it. Take-outs for drafts that left are dropped.
 * Returns null when the group is gone: there is nothing to reload.
 */
export function reload(snapshot, out, live) {
  if (!live) return null;
  const next = freeze(live);
  const had = new Set(snapshot.drafts.map((d) => d.id));
  const ids = new Set(next.drafts.map((d) => d.id));
  const kept = new Set([...out].filter((id) => ids.has(id)));
  for (const id of ids) if (!had.has(id)) kept.add(id);
  return { snapshot: next, out: kept };
}

/** One decision at a time: `begin()` is false while one is in flight; `end()` frees it. */
export function inFlight() {
  let busy = false;
  return {
    begin() {
      if (busy) return false;
      busy = true;
      return true;
    },
    end() {
      busy = false;
    },
    get busy() {
      return busy;
    },
  };
}

/** A later response never replaces an earlier result for the same batch (a repeat that skipped everything). */
export const keepResult = (existing, incoming, key) => (existing && existing.key === key ? existing : incoming);
