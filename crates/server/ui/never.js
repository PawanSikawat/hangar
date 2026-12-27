// A waiting draft whose action was switched to Never after the draft was proposed (#88): an approval of any kind would be
// refused, so the Inbox says so before the click and offers no Approve; Reject stays. `d.never` is the server's own word
// for it (`never` in the draft's view, the same policy read the decision reads). Imports only components.js.
import { html, btn, alert, lnk } from "./components.js";

export const NEVER_TIP = "Not available: its action is set to Never";

/** A pending draft that cannot be approved because its action is Never now. */
export const isNever = (d) => d.status === "pending" && !!d.never;

/** The note over the draft: what changed, and the two ways out. */
export const neverNote = (d) => alert("Its action is now set to Never: approving it will be refused.", html`${d.action_name || d.action} was changed to Never after ${d.automation_id} proposed this draft. Change the policy in ${lnk("Actions", "#/actions")}, or discard it with Reject.`, "warn");

/** The buttons of such a draft: Reject as always, and what would approve it drawn unavailable, with the reason. */
export function neverActions(d) {
  const manual = d.action_kind === "manual";
  const agent = d.action_kind === "agent";
  const draftOnly = agent && !d.can_send;
  const create = `Create draft in ${d.via}`;
  const off = { disabled: true, title: NEVER_TIP };
  return html`${btn("Reject", { icon: "x", data: { reject: "1" }, kbd: "r" })}${agent && d.can_send && d.can_draft ? btn(create, { icon: "edit", ...off }) : ""}${btn(manual ? "Copy & approve" : draftOnly ? create : "Send", { kind: "primary", icon: manual ? "check" : draftOnly ? "edit" : "send", ...off })}`;
}

/** The row's own mark in the list, and the Decision card's policy cell. */
export const neverTag = (d) => (isNever(d) ? html`<span class="warn">action now never</span>` : "");
export const neverPolicy = () => html`never <span class="warn">· changed since this draft was proposed</span>`;
