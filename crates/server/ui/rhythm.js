// The digest time and quiet hours, suggested from when you decide (#76): the words of what the Alerts page says
// about it (why nothing is suggested, how much evidence there is). Pure, so a self-test can run them.

/** The facets this is for. */
export const isRhythm = (x) => x.facet.startsWith("alerts.");

const plural = (n, one, many) => `${n} ${n === 1 ? one : many}`;
/** An applied row stops standing in for "this was looked at" after this long. */
export const APPLIED_DAYS = 30;
/** How often the check runs while Hangar does (the scheduler's stale check, 15 minutes). */
const AGAIN = "Hangar looks again when you open this page, and every 15 minutes while it runs.";

/** The family a facet belongs to for the page: `digest` or `quiet`. */
export const familyOf = (x) => (x.facet === "alerts.digest" ? "digest" : "quiet");

/** The families something is shown for: an offer waiting, or one applied less than [`APPLIED_DAYS`] ago. */
export function covered(rows, now = Date.now()) {
  const out = new Set();
  for (const x of rows) {
    if (x.status === "pending" || (x.status === "applied" && now - new Date(x.decided_at || x.created_at).getTime() < APPLIED_DAYS * 86400000)) out.add(familyOf(x));
  }
  return out;
}

/** What the page says beside the rows: a list of `[tone, title, text]`. One line for each facet that still lacks something,
 *  even while the other has an offer; the log off says only that. */
export function rhythmStatus(r, { covered: shown = new Set() } = {}) {
  if (!r.log_on) {
    return [["warn", "Suggestions from your own times are off.", "Hangar learns this from your own times in the friction log, and the friction log is off (friction_log: false in hangar.yaml). Nothing is suggested, and nothing already written changes."]];
  }
  if (r.skipped.length === 2) {
    return [["info", "You told Hangar not to suggest these.", "analyse: skip in hangar.yaml names the digest time and quiet hours, so nothing is suggested. Remove those words to have Hangar look again."]];
  }
  const h = r.have || { decision_days: 0, action_days: 0, actions: 0, days_seen: 0 };
  const out = [];
  if (!r.skipped.includes("alerts.digest") && !shown.has("digest")) {
    if (!r.digest_set) out.push(["info", "No digest time is set.", "Set one above, and Hangar then suggests a better one when your decisions show it."]);
    else if (h.decision_days < r.need_digest_days) {
      out.push(["info", "Not enough decisions yet for a digest time.", `The digest time needs ${plural(r.need_digest_days, "day", "days")} on which you decided a draft (you have ${h.decision_days}).`]);
    }
  }
  if (!r.skipped.includes("alerts.quiet") && !shown.has("quiet") && (h.days_seen < r.need_quiet_days || h.actions < r.need_quiet_actions)) {
    out.push(["info", "Not enough use yet for quiet hours.", `Quiet hours need ${plural(r.need_quiet_days, "day", "days")} of use and ${r.need_quiet_actions} things you did (you have ${plural(h.days_seen, "day", "days")} and ${h.actions}).`]);
  }
  if (!out.length && !shown.size) out.push(["ok", "Your times fit what is set.", `Nothing to suggest. ${AGAIN}`]);
  return out;
}

/** A target's quiet window in the Inbox's words. */
export const rhythmTitle = (x) => (x.rhythm?.kind === "quiet" ? `Quiet hours for ${x.rhythm.target_name}: ${x.to_words}` : `Move the digest to ${x.to}`);

/** The lines Change writes: the setting before and after. */
export const rhythmLines = (x) => {
  const key = x.rhythm?.kind === "quiet" ? `${x.rhythm.target}_quiet` : "digest_at";
  return [["-", `${key}: ${x.from_words}`], ["+", `${key}: ${x.to_words}`]];
};

/** What an applied row says it did: "Digest at 08:00" or "Quiet hours for Slack: 21:30 to 08:00 every night". */
export const rhythmDone = (x) => (x.rhythm?.kind === "quiet" ? rhythmTitle(x) : `Digest at ${x.to}`);

/** What Undo puts back, in words ("the digest to 09:00", "quiet hours back to off"). */
export const rhythmBack = (x) => (x.rhythm?.kind === "quiet" ? `quiet hours back to ${x.from_words}` : `the digest back to ${x.from}`);

/** Whether Undo is offered: only while the setting still holds what Hangar wrote (the server says so). */
export const canUndo = (x) => x.status === "applied" && x.rhythm?.holds !== false;

/** The line an applied row shows when there is nothing to undo any more. */
export const NOTHING_TO_UNDO = "changed since, so there is nothing to undo";

const KEY = "hangar.alerts.history-open";
/** Whether the owner wants the History fold on the Alerts page open: asked for by opening it, or by a decision (kept for the tab, so a reload or a visit from the Inbox keeps it). */
export function historyWanted() {
  try { return typeof sessionStorage !== "undefined" && sessionStorage.getItem(KEY) === "1"; } catch { return false; }
}
export function wantHistory(open) {
  try { if (typeof sessionStorage !== "undefined") sessionStorage.setItem(KEY, open ? "1" : "0"); } catch { /* a page without storage forgets, which is fine */ }
}
