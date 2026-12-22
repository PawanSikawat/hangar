// Away mode (#71): "Away until <time>". The markup of the switch, the banner and the return note, and the pure
// parts of the form (presets, the request body). It imports only components.js, so the mockups use this very file;
// the page side (dialogs, requests) is away-actions.js. Text from drafts reaches the page through `html`, which
// escapes it.

import { html, btn, card, field, select, check, ic, lnk } from "./components.js";

export const PRESETS = [["tomorrow", "Tomorrow at 09:00"], ["monday", "Monday at 09:00"], ["week", "In a week"], ["pick", "At a time I pick…"]];

/** The moment a preset means, on the owner's local clock: 09:00 tomorrow, 09:00 next Monday, or a week from now. */
export function presetTime(preset, now = new Date()) {
  const at = new Date(now);
  at.setHours(9, 0, 0, 0);
  if (preset === "week") return new Date(now.getTime() + 7 * 24 * 3600 * 1000);
  if (preset === "monday") {
    at.setDate(at.getDate() + ((8 - at.getDay()) % 7 || 7));
    return at;
  }
  at.setDate(at.getDate() + 1);
  return at;
}

/** A moment as the owner reads it: Fri 18:00. */
export const whenText = (iso) => new Date(iso).toLocaleString([], { weekday: "short", hour: "2-digit", minute: "2-digit" });

/** The body of PUT /away from the form's values: a preset or a picked moment (local time, sent as UTC), and whether
 *  critical alerts break through (on unless the box is cleared). `error` when it cannot be sent. */
export function awayBody(values, now = new Date()) {
  const critical_through = values.critical_through !== false;
  if (values.until === "pick") {
    const at = new Date(values.at || "");
    if (Number.isNaN(at.getTime())) return { error: "Pick a day and time, like 2026-12-23 14:00." };
    if (at <= now) return { error: "Pick a time in the future." };
    return { until: at.toISOString(), critical_through };
  }
  return { until: presetTime(values.until || "tomorrow", now).toISOString(), critical_through };
}

/** The waiting drafts whose deadline falls before `until` (ISO). */
export const insideAway = (deadlines, until) => deadlines.filter((d) => new Date(d.at) < new Date(until));

/** What the switch says, in the words it is worth reading once. */
const GOES_ON = "Schedules, events and the drafts you let Hangar send on its own go on as usual.";
const HELD = "Normal and low alerts are held, on every channel and this Mac, and arrive as one message when you are back.";
const DECIDES = "Nothing is decided for you: a draft, a hold or a suggestion waits exactly as it is. Reminders about stale cases wait too, and come back with you.";

/** Waiting drafts with a deadline, each marked when it falls inside the period (`inside`) and what happens then. */
export function deadlineList(deadlines, critical) {
  if (!deadlines.length) return "";
  const inside = deadlines.filter((d) => d.inside);
  const head = inside.length
    ? html`<b>${inside.length === 1 ? "1 waiting draft has a deadline" : `${inside.length} waiting drafts have a deadline`} before you are back.</b> ${critical ? "Its reminder waits with the rest until its last hour, then breaks through as a critical alert." : "Critical alerts are off for this period, so its reminder waits too."} It is not decided either: the draft stays waiting.`
    : html`<b>No waiting draft has a deadline before you are back.</b>`;
  return html`<div class="away-deadlines">${head}<ul>${deadlines.map((d) => html`<li class="${d.inside ? "inside" : ""}"><span class="when">${d.when}</span> ${d.subject}${d.automation ? html` <span class="muted">· ${d.automation}</span>` : ""}${d.inside ? html` <span class="away-flag">while you are away</span>` : ""}</li>`)}</ul></div>`;
}

/** The form: when you are back, whether critical alerts break through, and the deadlines it names. */
export function awayForm({ preset = "tomorrow", at = "", critical = true, deadlines = [], error = "" } = {}) {
  return html`<div class="away-form">
    <p class="away-lede">${GOES_ON} ${HELD}</p>
    ${field("Back on", select(PRESETS, preset, { name: "until" }), { help: "Your local time. It ends by itself at that moment, even if Hangar was stopped meanwhile, and one click ends it sooner.", err: error })}
    ${field("At", html`<input type="datetime-local" name="at" value="${at}" aria-label="Pick a time">`, { help: "Only for “At a time I pick”." })}
    <div class="away-opt">${check("Critical alerts still break through", critical, { name: "critical_through" })}<div class="snz-note">On unless you clear it. A critical alert is a held automation, a full disk or a deadline that is near. Clear it and they wait with the rest, for this period only.</div></div>
    ${deadlineList(deadlines, critical)}
    <div class="snz-note">${DECIDES}</div>
  </div>`;
}

/** The banner under the top bar, on every page, while away. */
export const awayBanner = ({ until_when, critical_through }) => html`<div class="alert info away-banner">${ic("clock")}<div><b>Away until ${until_when}.</b> Hangar keeps working and holds what would interrupt you; ${critical_through ? "critical alerts still break through" : "critical alerts wait too"}.</div><span class="away-btns">${btn("Change…", { cls: "sm", data: { away: "change" } })}${btn("Back now", { cls: "sm", kind: "primary", data: { away: "end" } })}</span></div>`;

/** What each place says when you are back: Hangar's own words, counts and a link, never a draft's text. */
export function backMessages({ held = "A run failed: 3 (pr-review 3); A draft waits: 2 (pr-review 2)", waits = "5 things wait for you" } = {}) {
  const text = `Hangar, welcome back: held while you were away, ${held}. ${waits}. Open: http://127.0.0.1:7878/#/today`;
  return html`<div class="away-msgs">
    <div class="away-msg"><span class="away-to">Slack · Telegram · Teams · webhook</span><span class="mono">${text}</span></div>
    <div class="away-msg"><span class="away-to">This Mac</span><span class="mono"><b>Hangar: welcome back</b> · ${text}</span></div>
  </div>`;
}

/** The Settings card: the switch, whichever way it stands. */
export function awayCard(m) {
  const body = m.on
    ? html`<div class="pad stack">
        <div class="away-on"><b>Away until ${m.until_when}</b> <span class="muted">· since ${m.started_when} · critical alerts ${m.critical_through ? "break through" : "wait too"}</span></div>
        <div class="muted">${m.held ? `${m.held} held for the message you get when you are back.` : "Nothing is held yet."}</div>
        <div class="tune-btns">${btn("Change…", { cls: "sm", data: { away: "change" } })}${btn("Back now", { cls: "sm", kind: "primary", data: { away: "end" } })}</div>
      </div>`
    : html`${m.error ? html`<div class="pad"><div class="alert bad" role="alert">${ic("alert")}<div><b>Away cannot be read.</b> ${m.error} Nothing is held for being away until it is fixed or removed.</div></div></div>` : ""}<div class="pad stack">${awayForm(m)}<div class="tune-btns">${btn("Away until…", { kind: "primary", icon: "clock", data: { away: "start" } })}</div></div>`;
  return card({
    icon: "clock", title: "Away", id: "away-card", aside: "keep working, stop asking, one list on return",
    body: html`${body}<div class="pad away-return"><b>What you get when you are back</b><div class="muted">One list on Today, “While you were away”: what went out on its own and what ended, then what waits, soonest deadline first. And one message per place:</div>${backMessages(m.messages)}</div>`,
    note: html`Held alerts use the same rule as quiet hours, so one is never held or released twice. Being away never approves, rejects or releases anything. ${lnk("Quiet hours", "#/alerts")} still apply on their own.`,
  });
}

/** Today, once you are back: what the list below is. */
export const backNote = (away, waiting) => html`<div class="alert info away-back">${ic("clock")}<div><b>Welcome back.</b> You were away from ${away.started_when} to ${away.over_when}${away.ended_early ? " (you ended it)" : ""}. ${waiting ? `${waiting} ${waiting === 1 ? "thing waits" : "things wait"} for you, soonest deadline first.` : "Nothing waits for you."} Above them, what went out on its own and what ended meanwhile.</div></div>`;
