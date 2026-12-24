// The weekly recap (#79): a card on Today with last week's figures and the week before beside them and the one change
// most likely to need the owner less, and the settings that pick its day and channel. It only draws what the engine
// decided (`GET /recap`): which figures, which suggestion, why the owner's time is missing, the exact message a
// channel gets. The one change is accepted through the suggestion's own flow (`changeSetting` in suggest.js), never a
// write of this file's. Imports only components.js, so the mockups use this very file. Text from runs, drafts and
// definitions reaches the page through `html`, which escapes it.

import { html, raw, card, tbl, btn, lnk } from "./components.js";

const usd = (n) => `$${n.toFixed(2)}`;
const plural = (n, one, many) => `${n} ${n === 1 ? one : many}`;
const cap = (s) => s.charAt(0).toUpperCase() + s.slice(1);

/** The weekdays as settings write them, Monday first. */
export const RECAP_DAYS = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];

/** The figures, one row each: last week's value and the week before's (or a dash in the first week). */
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
  let what;
  if (!r.channel) what = html`Not sent anywhere: this card only. ${lnk("Pick a channel", "#/alerts")}`;
  else if (!r.channel_ready) what = html`<span class="warn">${r.channel_name} is no longer set up, so nothing is sent.</span> ${lnk("Settings", "#/alerts")}`;
  else what = html`Sent to ${r.channel_name} on ${cap(r.day)}s at ${r.send_time} (${r.send_time_from}), as counts and a link, never a draft's text or your time${r.next_send ? html`. Next: ${r.next_send}` : ""}. ${lnk("Settings", "#/alerts")}`;
  return html`<div class="recap-foot">${what}</div>`;
}

/** The card on Today. Nothing when the recap is off: there is nothing to draw. */
export function recapCard(r) {
  if (!r?.on || !r.this_week) return "";
  const t = r.this_week;
  const first = r.first_week ? html`<div class="recap-note" data-recap="first">First week: Hangar has nothing from the week before to compare with yet.</div>` : "";
  const gap = r.owner_time_note ? html`<div class="recap-note" data-recap="time-gap">${r.owner_time_note}</div>` : "";
  return card({
    icon: "pulse", title: "Weekly recap", id: "recap",
    aside: `${t.from_when} to ${t.to_when}${r.last_week ? `, with ${r.last_week.from_when} to ${r.last_week.to_when} beside it` : ""}`,
    right: lnk("Settings", "#/alerts"),
    body: html`${tbl(["", ["Last week", "nw"], ["The week before", "nw"]], figureRows(r))}${first}${gap}${step(r)}${foot(r)}`,
    note: "Counts of Hangar's own records: nothing here is estimated. Runs are counted by when they started; spend is every AI-tool call, evals and trials too. Your time is the time the app was in use, from the friction log on this machine, and never leaves it.",
  });
}

const sel = (id, label, options, value, disabled = false) =>
  html`<span class="select"><select id="${id}" name="${id}" aria-label="${label}"${raw(disabled ? " disabled" : "")}>${options.map(([v, l, off]) =>
    html`<option value="${v}"${raw(String(v) === String(value) ? " selected" : "")}${raw(off ? " disabled" : "")}>${l}</option>`)}</select></span>`;
const fld = (id, label, control, help) =>
  html`<div class="field"><label for="${id}">${label}</label>${control}${help ? html`<div class="help">${help}</div>` : ""}</div>`;

/** The settings: the day (off until one is picked), where it is also sent, and the message that goes. `channels` are
 *  the targets that can be picked: `[value, label]`, this Mac first. A channel that is picked but no longer set up stays
 *  in the list, disabled, so changing the day never clears it without a word. */
export function recapSettings(r, channels) {
  const days = [["", "Off"], ...RECAP_DAYS.map((d) => [d, cap(d)])];
  const stale = r.channel && !channels.some((c) => c[0] === r.channel);
  const to = [["", "No one: the card on Today only"], ...channels, ...(stale ? [[r.channel, `${r.channel_name} (no longer set up)`, true]] : [])];
  const preview = r.channel && r.message
    ? html`<div><b>Example: what ${r.channel_name} gets</b> <span class="muted">with last week's counts; the same words, with the counts of the week when it is sent${r.channel === "macos" ? html`, under the title “${r.message_title}”` : ""}</span></div><div class="mono ev-diff" data-recap="message">${r.message}</div>` : "";
  const gone = stale ? html`<div class="warn" data-recap="gone">${r.channel_name} is no longer set up, so nothing is sent. Set it up again, or pick another place.</div>` : "";
  const when = !r.on ? "Off until you pick a day." : stale ? "" : r.channel ? `Picking a day never sends at once: the first message is ${r.next_send}.` : "It is on Today from now on.";
  return card({
    icon: "bell", title: "Weekly recap", id: "recap-settings",
    aside: r.on ? html`<span class="muted">${cap(r.day)}s${r.channel ? `, to ${r.channel_name}` : ""}</span>` : html`<span class="muted">off</span>`,
    body: html`<div class="pad stack">
      <div class="grid two">
        ${fld("recap-day", "Make it on", sel("recap-day", "Weekly recap: the day", days, r.day || ""), "It covers the seven days before that day, with the week before beside it, from your own records. Nothing is estimated.")}
        ${fld("recap-channel", "Also send it to", sel("recap-channel", "Weekly recap: where it is also sent", to, r.channel || "", !r.on), `Counts and a link, at ${r.send_time} (${r.send_time_from}), after quiet hours and away mode; a recap they held is sent when they end. Never a draft's text, a title or your own time.`)}
      </div>
      ${gone}${when ? html`<div class="quiet-line">${when}</div>` : ""}
      ${preview}</div>`,
  });
}

/** The settings when the recap could not be read: the day and the channel, so Off is still reachable. */
export function recapFallback(channels) {
  const days = [["", "Off"], ...RECAP_DAYS.map((d) => [d, cap(d)])];
  return card({
    icon: "bell", title: "Weekly recap", id: "recap-settings",
    aside: html`<span class="muted">could not be read</span>`,
    body: html`<div class="pad stack">
      <div class="warn" data-recap="unreadable">Could not read the recap, so what is picked is not shown. You can still pick a day, or Off.</div>
      <div class="grid two">
        ${fld("recap-day", "Make it on", sel("recap-day", "Weekly recap: the day", days, ""))}
        ${fld("recap-channel", "Also send it to", sel("recap-channel", "Weekly recap: where it is also sent", [["", "No one: the card on Today only"], ...channels], ""))}
      </div></div>`,
  });
}
