// What a page holds when the owner decides (#62): the `seen` of the item as the page drew it. The scripts
// that decide through the API (the scenarios, the UI walk) are not pages, so they read the item's current
// `seen` from the same view the page draws it from, right before the decision, and send it back as the
// `X-Hangar-Seen` header. The server then compares it with the item as it is at the decision, so a script
// is held to the same rule as a page. A decision on something that is not there gets a placeholder, so
// the server's own refusal (not found) shows.

/**
 * `get(path)` reads JSON from the API (path without `/api`). Resolves the `seen` to send for a POST to
 * `path`, or `undefined` when the route is not a decision on a drawn item.
 */
export async function drawnSeen(get, method, path, body) {
  if (method !== "POST") return undefined;
  const parts = path.replace(/^\//, "").split("/");
  const found = async (view, pred) => {
    const v = await get(view).catch(() => null);
    const row = Array.isArray(v) ? v.find(pred) : v;
    return row?.seen ?? "not-drawn";
  };
  const [kind, id, verb] = parts;
  if (kind === "drafts" && ["approve", "reject"].includes(verb)) return found("/drafts?limit=1000", (d) => d.id === id);
  if (kind === "proposals" && ["accept", "reject", "snooze", "revert"].includes(verb)) return found(`/proposals/${id}`);
  if (kind === "suggestions" && ["apply", "dismiss", "undo"].includes(verb) && !(body && body.dry_run)) return found(`/suggestions/${id}`);
  if (kind === "suggestions" && verb === "share" && parts[3] === "apply") return found(`/suggestions/${id}`);
  if (kind === "runs" && ["not-an-attack", "retry"].includes(verb)) return found(`/runs/${id}`);
  if (kind === "needs" && verb === "answer") return found("/needs", (n) => n.key === decodeURIComponent(id));
  return undefined;
}
