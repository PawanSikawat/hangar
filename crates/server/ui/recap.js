// The weekly recap (#79): a card on Today with this week's and last week's figures and the one change most likely to
// need the owner less, and the settings that pick its day and channel. It only draws what the engine decided
// (`GET /recap`): which figures, which suggestion, why the owner's time is missing. The one change is accepted through
// the suggestion's own flow (`changeSetting` in suggest.js), never a write of this file's. Imports only components.js,
// so the mockups use this very file. Text from runs, drafts and definitions reaches the page through `html`, which
// escapes it.

import { html, card, tbl, btn, lnk, field, select } from "./components.js";

const usd = (n) => `$${n.toFixed(2)}`;
const plural = (n, one, many) => `${n} ${n === 1 ? one : many}`;
const cap = (s) => s.charAt(0).toUpperCase() + s.slice(1);

/** The weekdays as settings write them, Monday first. */
export const RECAP_DAYS = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];

/** The figures, one row each: this week's value and last week's (or a dash in the first week). */
export function figureRows(r) {
  const a = r.this_week.figures;
  const b = r.last_week?.figures;
  const num = (get) => [String(get(a)), b ? String(get(b)) : "—"];
  const left = html`<span class="muted">left out</span>`;
  const time = [r.this_week.owner_words ?? left, r.last_week ? r.last_week.owner_words ?? left : "—"];
  const spend = (f) => (f.spend_usd != null ? usd(f.spend_usd) : "none reported");
  return [
    ["Runs", ...num((f) => f.runs)],
    ["Drafts you sent", ...num((f) => f.sent_by_you)],
    ["Drafts sent on their own", ...num((f) => f.sent_on_own)],
    ["Cases closed", ...num((f) => f.closed)],
    ["Spend", spend(a), b ? spend(b) : "—"],
    ["Your time on Hangar", ...time],
  ];
}

/** The one next step, or why there is none. */
function step(r) {
  const n = r.next;
  const waits = r.others ? html` ${plural(r.others, "other suggestion waits", "other suggestions wait")} in the ${lnk("Inbox", "#/inbox")}, with no measured count to rank by.` : "";
  if (!n) {
    return html`<div class="recap-step none" data-recap="none"><div class="recap-step-head"><b>No change to suggest</b></div>
      <div class="muted">Hangar suggests one only when its own records show it would need you less.${waits}</div></div>`;
  }
  const id = n.suggestion.id;
  const unit = n.effect_unit === "decisions" ? "decision" : "run";
  return html`<div class="recap-step" data-recap="step">
    <div class="recap-step-head"><b>One change that could need you less</b><span class="muted">${plural(n.effect_n, unit, n.effect_unit)} · counted, not estimated</span></div>
    <div class="recap-step-title">${n.headline}</div>
    <div class="muted">${n.reason}</div>
    <div class="tune-btns">${btn("Accept…", { kind: "primary", icon: "check", data: { "recap-accept": id } })}${lnk("Open it in the Inbox", `#/inbox/${id}`)}</div>
    <div class="muted">Accept shows the exact change first, as in the Inbox, and writes nothing until you press Change there.${waits}</div>
  </div>`;
}

/** Where the recap also goes, in a line. */
function foot(r) {
  const what = r.channel
    ? html`Sent to ${r.channel_name} on ${cap(r.day)}s at ${r.send_time}, as counts and a link, never a draft's text or your time${r.next_send ? html`. Next: ${r.next_send}` : ""}. ${lnk("Settings", "#/alerts")}`
    : html`Not sent anywhere: this card only. ${lnk("Pick a channel", "#/alerts")}`;
  return html`<div class="recap-foot">${what}</div>`;
}

/** The card on Today. Nothing when the recap is off: there is nothing to draw. */
export function recapCard(r) {
  if (!r?.on || !r.this_week) return "";
  const t = r.this_week;
  const first = r.first_week ? html`<div class="recap-note" data-recap="first">First week: Hangar has nothing from the week before to compare with yet.</div>` : "";
  const gap = r.owner_time_note ? html`<div class="recap-note" data-recap="time-gap">${r.owner_time_note}</div>` : "";
  return card({
    icon: "pulse", title: "Last week", id: "recap",
    aside: `${t.from_when} to ${t.to_when}${r.last_week ? `, with ${r.last_week.from_when} to ${r.last_week.to_when} beside it` : ""}`,
    right: lnk("Settings", "#/alerts"),
    body: html`${tbl(["", ["This week", "nw"], ["Last week", "nw"]], figureRows(r))}${first}${gap}${step(r)}${foot(r)}`,
    note: "Counts of Hangar's own records: nothing here is estimated. Your time is the time the app was in use, from the friction log on this machine, and never leaves it.",
  });
}

/** What a channel gets: the same four counts, one fixed sentence and a link. */
export function recapMessage(c, changeWaits = false, base = "http://127.0.0.1:7878") {
  return `Hangar's weekly recap: ${plural(c.runs, "run", "runs")}, ${plural(c.sent_by_you, "draft", "drafts")} sent by you, ${plural(c.sent_on_own, "draft", "drafts")} sent on their own, ${plural(c.closed, "case", "cases")} closed.${changeWaits ? " A change that could need you less is suggested." : ""} Open: ${base}/#/today`;
}

/** The settings: the day (off until one is picked), where it is also sent, and the message that goes. `channels` are
 *  the targets that can be picked: `[value, label]`, this Mac first. */
export function recapSettings(r, channels) {
  const days = [["", "Off"], ...RECAP_DAYS.map((d) => [d, cap(d)])];
  const to = [["", "No one: the card on Today only"], ...channels];
  const c = r.this_week?.figures;
  const preview = r.channel && c ? html`<div><b>What ${r.channel_name} gets</b></div><div class="mono ev-diff" data-recap="message">${recapMessage(c, !!r.next)}</div>` : "";
  const when = !r.on ? "Off until you pick a day." : r.channel ? `Picking a day never sends at once: the first message is ${r.next_send}.` : "It is on Today from now on.";
  return card({
    icon: "bell", title: "Weekly recap", id: "recap-settings",
    aside: r.on ? html`<span class="muted">${cap(r.day)}s${r.channel ? `, to ${r.channel_name}` : ""}</span>` : html`<span class="muted">off</span>`,
    body: html`<div class="pad stack">
      <div class="grid two">
        ${field("Make it on", select(days, r.day || "", { name: "recap-day" }), { help: "It covers the seven days before that day, with the week before beside it, from your own records. Nothing is estimated." })}
        ${field("Also send it to", select(to, r.channel || "", { name: "recap-channel", a: r.on ? {} : { disabled: true } }), { help: `Counts and a link, at the digest time (${r.send_time}), after quiet hours and away mode. Never a draft's text, a title or your own time.` })}
      </div>
      <div class="quiet-line">${when}</div>
      ${preview}</div>`,
  });
}
