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
