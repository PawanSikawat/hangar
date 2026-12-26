// Finding what an Inbox link points at when it is not in the lists the page holds. Pure (the reads are arguments), so a test runs it.
//
// An id can name a draft, a proposal or a suggestion that no longer waits. Asking `GET /drafts/{id}` for a proposal's id is a 404
// the browser reports as an error, so the lists that cannot fail are read first and the by-id read of a draft (which reaches any
// age) comes last, when nothing else holds the id.

export const SUGGESTION_STATUSES = "pending,applying,applied,dismissed,stale,undone";

/**
 * `read.proposals()`, `read.suggestions()` (lists of every status) and `read.draft(id)` (undefined when there is none).
 * Returns `{ kind: "proposal" | "suggestion" | "draft", item }`, or null when nothing has that id.
 */
export async function findDecided(id, read) {
  const proposal = (await read.proposals()).find((x) => x.id === id);
  if (proposal) return { kind: "proposal", item: proposal };
  const suggestion = (await read.suggestions()).find((x) => x.id === id);
  if (suggestion) return { kind: "suggestion", item: suggestion };
  const draft = await read.draft(id);
  return draft ? { kind: "draft", item: draft } : null;
}
