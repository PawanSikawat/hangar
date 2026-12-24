// The digest time and quiet hours, suggested from when you decide (#76): the words of what the Alerts page says
// about it (why nothing is suggested, how much evidence there is). Pure, so a self-test can run them.

/** The facets this is for. */
export const isRhythm = (x) => x.facet.startsWith("alerts.");

const plural = (n, one, many) => `${n} ${n === 1 ? one : many}`;

/** What the page says when nothing is offered, as `[tone, title, text]`; `null` when something is offered or applied. */
export function rhythmStatus(r, { offered = 0 } = {}) {
  if (!r.log_on) {
    return ["warn", "Suggestions from your own times are off.", "Hangar learns this from your own times in the friction log, and the friction log is off (friction_log: false in hangar.yaml). Nothing is suggested, and nothing already written changes."];
  }
  if (offered) return null;
  if (r.skipped.length === 2) {
    return ["info", "You told Hangar not to suggest these.", "analyse: skip in hangar.yaml names the digest time and quiet hours, so nothing is suggested. Remove those words to have Hangar look again."];
  }
  const h = r.have || { decision_days: 0, action_days: 0, actions: 0, days_seen: 0 };
  const missing = [];
  if (!r.skipped.includes("alerts.digest")) {
    if (!r.digest_set) missing.push("A digest time: set one above, and Hangar then suggests a better one when your decisions show it.");
    else if (h.decision_days < r.need_digest_days) missing.push(`The digest time needs ${plural(r.need_digest_days, "day", "days")} on which you decided a draft (you have ${h.decision_days}).`);
  }
  if (!r.skipped.includes("alerts.quiet") && (h.days_seen < r.need_quiet_days || h.actions < r.need_quiet_actions)) {
    missing.push(`Quiet hours need ${plural(r.need_quiet_days, "day", "days")} of use and ${r.need_quiet_actions} things you did (you have ${plural(h.days_seen, "day", "days")} and ${h.actions}).`);
  }
  if (missing.length) return ["info", "Not enough of your own times yet.", `${missing.join(" ")} Nothing is suggested until then.`];
  return ["ok", "Your times fit what is set.", "Nothing to suggest. Hangar looks again every few minutes."];
}

/** A target's quiet window in the Inbox's words. */
export const rhythmTitle = (x) => (x.rhythm?.kind === "quiet" ? `Quiet hours for ${x.rhythm.target_name}: ${x.to_words}` : `Move the digest to ${x.to}`);

/** The lines Change writes: the setting before and after. */
export const rhythmLines = (x) => {
  const key = x.rhythm?.kind === "quiet" ? `${x.rhythm.target}_quiet` : "digest_at";
  return [["-", `${key}: ${x.from_words}`], ["+", `${key}: ${x.to_words}`]];
};
