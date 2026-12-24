// Suggested settings (#14 slice 5): Change (the exact line first, then the
// file's hash back), Keep as is and Undo, shared by the Inbox and the
// automation page's Learning card.

import { post } from "./api.js";
import { html, btn, diff } from "./components.js";
import { dialog, toast } from "./page.js";
import { questionOf } from "./question.js";
import { bindQuestion } from "./question-bind.js";
import { isRhythm, rhythmTitle, rhythmBack, wantHistory } from "./rhythm.js";
import { isShare, changeMerge } from "./share.js";

/** #14 slice 6: a later case reminder, rather than a slower schedule. */
export const isReminder = (x) => x.facet === "lifecycle.stale_after_days";
/** #14 slice 7: a cheaper model, from a check of the automation's evals. */
export const isModel = (x) => x.facet === "executor.model";
/** #14 slice 10: a tighter action contract, from the owner's own decisions. */
export const isContract = (x) => x.facet.startsWith("action.contract.");
/** #14 slice 11: a lower connector level, from what its runs used. */
export const isGrant = (x) => x.facet.startsWith("capabilities.connectors.");
/** #25: a soft limit for a run's cost or time, from runs that keep passing it. */
export const isLimit = (x) => x.facet.startsWith("limits.");
const limitWord = (x) => (x.facet === "limits.cost.soft" ? "cost" : "time");
/** #44: an earned autopilot, from the owner's own unchanged approvals. */
export const isAutopilot = (x) => x.facet.startsWith("autopilot.");
/** #75: send unless you stop it, from the owner's own unchanged approvals. */
export const isSendAfter = (x) => x.facet.startsWith("send_after.");
/** #77: a schedule for an automation you start by hand every day, from your own starts. */
export const isRoutine = (x) => x.facet === "trigger.routine";
export { isRhythm, isShare };
const entryLines = (text, sign) => text.split("\n").filter(Boolean).map((l) => [sign, l]);
/** The exact lines a routine's schedule replaces and writes (the file's own `trigger:` entry, or none). */
export const routineLines = (x) => [...entryLines(x.from, "-"), ...entryLines(x.to, "+")];
/** What the schedule would cost a month, from recent runs, in words ("" until the facts are there). */
export const routineCost = (x) => {
  const f = x.routine;
  if (!f) return "";
  const n = Math.round(f.per_month);
  return f.cost_usd != null ? `about ${n} runs a month, about $${f.cost_usd.toFixed(2)} a month` : `about ${n} runs a month; its runs report no cost`;
};
/** What one run cost on average, from the same facts. */
export const routinePerRun = (x) => (x.routine?.cost_usd != null && x.routine.per_month ? x.routine.cost_usd / x.routine.per_month : null);
/** Where the cap stands: a warning when the estimate passes the tightest monthly cap that applies, and the file it is in. */
export const routineCap = (x) => {
  const f = x.routine;
  return f && f.cost_usd != null && f.cap_usd != null && f.cost_usd > f.cap_usd
    ? `Its monthly budget is $${f.cap_usd.toFixed(2)} (budget.monthly_usd in ${f.cap_in}), so about $${(f.cost_usd - f.cap_usd).toFixed(2)} of that would stop at the cap and Hangar would tell you then. Raise it yourself if you want it.`
    : "";
};
/** The monthly budget in one sentence: none at all, or the cap and the file it is in. */
export const routineBudget = (x) => {
  const f = x.routine;
  if (!f) return "";
  if (f.cap_usd == null) return "No monthly budget applies.";
  return `Its monthly budget is $${f.cap_usd.toFixed(2)} (budget.monthly_usd in ${f.cap_in}).`;
};
/** The run it usually follows: information only, Hangar has no "after another automation" trigger. */
export const routineAfter = (x) => {
  const a = x.routine?.after;
  return a ? `You usually start it right after ${a.name} finishes (${a.starts} of ${a.of} times). Hangar only points this out: it has no “after another automation” trigger, so the schedule is on the clock.` : "";
};
/** When it next runs, as a short local time ("Fri 09:00"). */
export const routineNext = (x) => {
  const t = x.routine?.next_run;
  return t ? new Date(t).toLocaleString([], { weekday: "short", hour: "2-digit", minute: "2-digit", hour12: false }) : "";
};
/** The earliest and latest time of day of some starts, "09:00 and 09:40" (local time). */
export const timeSpan = (dates) => {
  const mins = dates.map((d) => new Date(d)).map((d) => d.getHours() * 60 + d.getMinutes());
  const f = (m) => `${String(Math.floor(m / 60)).padStart(2, "0")}:${String(m % 60).padStart(2, "0")}`;
  return mins.length ? `${f(Math.min(...mins))} and ${f(Math.max(...mins))}` : "";
};
/** An action's id, for a contract rule. */
export const actionOf = (x) => x.automation_id.replace(/^action:/, "");

const lines = (text) => text.split("\n").filter(Boolean).map((l) => [l[0] === "+" || l[0] === "-" ? l[0] : "", l.replace(/^[+-] ?/, "")]);

/** Show the one-line change, and write it only on Change. Resolves true when written. */
export async function changeSetting(x) {
  if (isShare(x)) return changeMerge(x);
  let dry;
  try {
    dry = await post(`/suggestions/${x.id}/apply`, { dry_run: true });
  } catch (e) { toast(`Not changed: ${e.message}`, "bad"); return false; }
  const perRun = routinePerRun(x);
  const critical = "A critical alert is sent at once, whatever this says.";
  const after = isRhythm(x)
    ? html`<div class="muted">${x.rhythm?.kind === "quiet" ? `Normal alerts for ${x.rhythm.target_name} are then held ${x.to_words} and sent as one message when the hours end. ${critical} ` : `Low alerts then wait for ${x.to} instead of ${x.from}. ${critical} `}The time is your local time, as for every schedule. Undo puts ${rhythmBack(x)}, exactly, from the Alerts page or from this suggestion in the Inbox.</div>`
    : isRoutine(x)
    ? html`<div class="muted"><b>This starts runs without you:</b> ${routineCost(x)}${perRun != null ? ` (from its recent runs, $${perRun.toFixed(2)} a run)` : ""}. The time is your local time, as for every schedule. It runs only while Hangar does; a run missed while it was off is skipped. Undo puts the old line back exactly, from the automation's Learning card.${routineCap(x) ? ` ${routineCap(x)}` : ""}</div>`
    : isSendAfter(x)
    ? html`<div class="muted">${x.send_after.action_name} drafts from ${x.name} then go ${x.send_after.delay} after a notification reached you, unless you press Stop; Approve sends at once and Undo still works after. The policy stays approve: a draft outside the contract, to somebody new or changed since, waits for you as today. The first Undo of a send it made switches it back to approval.</div>`
    : isAutopilot(x)
    ? html`<div class="muted">${x.autopilot.action_name} drafts from ${x.name} then go on their own, but only inside what the contract above allows, and only after ${x.autopilot.window} in which Undo works. The first draft you reject or undo switches it back to approval. Undo it from this suggestion's page in the Inbox (also linked from “auto since” on the action).</div>`
    : isLimit(x)
    ? html`<div class="muted">Its runs only warn past ${x.to_words} instead of ${x.from_words}: they still stop at the hard limit, which this does not change. Undo it from the automation's Limits card.</div>`
    : isGrant(x)
    ? html`<div class="muted">Its runs get the tools of ${x.to} only. A run that reaches for one of ${x.from}'s tools is refused, and you are told (an outward one also holds the automation). Its evals will read as changed. Undo it from the automation's Learning card.</div>`
    : isContract(x)
    ? html`<div class="muted">Every draft of ${actionOf(x)}, from any automation, must then pass “${x.to_words}”: a draft that breaks it is refused, whatever the policy. Undo it from Actions.</div>`
    : isReminder(x)
    ? html`<div class="muted">Cases of ${x.name} will be reminded ${x.to_words} instead of ${x.from_words}: a quieter safety net. Undo it from the automation's Learning card.</div>`
    : isModel(x)
      ? html`<div class="muted">Its runs will use ${x.to} instead of ${x.from}; effort and its cap stay. Its evals found no difference, but they only cover what they check. Undo it from the automation's Learning card.</div>`
      : html`<div class="muted">About ${x.per_day[1]} runs a day instead of ${x.per_day[0]}. Undo it from the automation's Learning card.</div>`;
  const title = isRhythm(x) ? `${rhythmTitle(x)}?` : isRoutine(x) ? `Run ${x.name} ${x.to_words}?` : isSendAfter(x) ? `Send ${x.send_after.action_name} drafts from ${x.name} after ${x.send_after.delay} unless you stop them?` : isAutopilot(x) ? `Let ${x.autopilot.action_name} drafts from ${x.name} send on their own?` : isLimit(x) ? `Raise ${x.name}'s soft ${limitWord(x)} limit to ${x.to_words}?` : isGrant(x) ? `Lower ${x.to_words.split(":")[0]} for ${x.name}?` : isContract(x) ? `Tighten ${x.name}?` : isReminder(x) ? `Remind about ${x.name} cases ${x.to_words}?` : isModel(x) ? `Use ${x.to} for ${x.name}?` : `Run ${x.name} ${x.to_words}?`;
  const d = await dialog(title, html`<div>${isRhythm(x) ? html`Hangar changes one setting in <span class="mono">${dry.file}</span>:` : isRoutine(x) ? html`Hangar changes the trigger in <span class="mono">${dry.file}</span>:` : isSendAfter(x) ? html`Hangar adds one part to <span class="mono">${dry.file}</span>; the policy stays approve:` : isAutopilot(x) ? html`Hangar changes two parts of <span class="mono">${dry.file}</span>: the policy and the autopilot entry. Nothing else in the file changes:` : html`Hangar changes one line in <span class="mono">${dry.file}</span>:`}</div>${diff(lines(dry.diff))}${after}`,
    html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Change", { kind: "primary", icon: "check", data: { act: "yes" } })}`, { icon: "clock", wide: true });
  if (d?.act !== "yes") return false;
  try {
    const done = await post(`/suggestions/${x.id}/apply`, { hash: dry.hash }, x.seen);
    if (isRhythm(x)) wantHistory(true);
    toast(isRhythm(x) ? `${x.rhythm?.kind === "quiet" ? `Quiet hours for ${x.rhythm.target_name}: ${x.to_words}` : `Digest moved to ${x.to}`} · saved to ${done.file}` : isRoutine(x) ? `Scheduled ${x.to_words} · saved to ${done.file}` : isSendAfter(x) ? `Send unless you stop it is on: ${x.send_after.action_name} drafts wait ${x.send_after.delay} after a notification reached you · saved to ${done.file}` : isAutopilot(x) ? `Autopilot on: ${x.autopilot.action_name} drafts go on their own after ${x.autopilot.window} · saved to ${done.file}` : isLimit(x) ? `Soft ${limitWord(x)} limit now ${x.to_words} · saved to ${done.file}` : isGrant(x) ? `Now ${x.to_words} · saved to ${done.file}` : isContract(x) ? `Contract tightened: ${x.to_words} · saved to ${done.file}` : isReminder(x) ? `Reminders now ${x.to_words} · saved to ${done.file}` : isModel(x) ? `Now on ${x.to} · saved to ${done.file}` : `Schedule changed to ${x.to_words} · saved to ${done.file}`, "ok");
    return true;
  } catch (e) { toast(`Not changed: ${e.message}`, "bad"); return false; }
}

/** Keep the setting: that value is never suggested again. */
export async function keepSetting(x) {
  try {
    await post(`/suggestions/${x.id}/dismiss`, undefined, x.seen);
    toast(isShare(x) ? "Kept as is. Hangar will not suggest sharing this rule again." : isRhythm(x) ? `Kept as is. Hangar will not suggest ${x.rhythm?.kind === "quiet" ? x.to_words : x.to} again.` : isSendAfter(x) ? `Kept as is. ${x.automation_id}'s ${x.send_after.action_name} drafts keep waiting for you.` : isAutopilot(x) ? `Kept as is. ${x.automation_id}'s ${x.autopilot.action_name} drafts keep waiting for you.` : `Kept as is. Hangar will not suggest ${x.to_words} for ${isContract(x) ? actionOf(x) : x.automation_id} again.`, "ok");
    return true;
  } catch (e) { toast(e.message, "bad"); return false; }
}

/** Put the old schedule back, if the file still holds the one Hangar wrote. */
export async function undoSetting(x) {
  try {
    await post(`/suggestions/${x.id}/undo`, undefined, x.seen);
    toast(isShare(x) ? "Undone: every file is as before, and the local copies are back." : isRhythm(x) ? (x.rhythm?.kind === "quiet" ? `Undone: ${x.rhythm.target_name} has quiet hours ${x.from_words} again` : `Undone: the digest is at ${x.from} again`) : isRoutine(x) ? `Undone: ${x.name} is started by hand again` : isSendAfter(x) ? `Undone: ${x.name}'s ${x.send_after.action_name} drafts wait for you again` : isAutopilot(x) ? `Undone: ${x.name}'s ${x.autopilot.action_name} drafts wait for you again` : isLimit(x) ? `Undone: ${x.name}'s soft ${limitWord(x)} limit is ${x.from_words} again` : isGrant(x) ? `Undone: ${x.name} has ${x.from_words} again` : isContract(x) ? `Undone: ${x.name}'s contract no longer says ${x.to_words}` : isReminder(x) ? `Undone: ${x.name} reminds ${x.from_words} again` : isModel(x) ? `Undone: ${x.name} uses ${x.from} again` : `Undone: ${x.name} runs ${x.from_words} again`, "ok");
    return true;
  } catch (e) { toast(`Not undone: ${e.message}`, "bad"); return false; }
}

/** A pending suggestion's question, as a row among several (an automation's or an action's Learning card). */
export const settingQuestion = (x) => html`<div data-sug="${x.id}">${questionOf(x.question, { change: null, keep: null }, { compact: true })}</div>`;

/** Wire every `settingQuestion` in `root`: Change… and Keep as is, the dialogs they always opened. The row's
 *  Enter is left alone (a card holds several), so only clicks and the question's own buttons answer. */
export function bindSettings(root, byId, redraw) {
  root.querySelectorAll("[data-sug]").forEach((w) => {
    const x = byId(w.dataset.sug);
    if (!x?.question) return;
    bindQuestion(w.querySelector(".q"), x.question, {
      change: async () => { if (await changeSetting(x)) { redraw(); return undefined; } return false; },
      keep: async () => { if (await keepSetting(x)) { redraw(); return undefined; } return false; },
    }, { id: x.id, primary: false });
  });
}
