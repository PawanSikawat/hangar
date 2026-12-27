// Alerts (#26, Teams #27): every alert Hangar raised, in its own words, and the
// channels they go to. A channel's secret is entered here once and never
// shown again; what leaves the Mac names the automation, what happened and
// a link back to this app, never a run's text.

import { api, post, put, del } from "../api.js";
import { html, v, head, card, tbl, tabs, empty, skelDetail, lnk, btn, pill, alert, field, input, check, toggle, select, checkPill, diff } from "../components.js";
import { settingQuestion, bindSettings, undoSetting } from "../suggest.js";
import { rhythmStatus, rhythmTitle, rhythmLines, rhythmDone, covered, canUndo, NOTHING_TO_UNDO, historyWanted, wantHistory } from "../rhythm.js";
import { loadOffers, offersBlock, wireOffers } from "../skipoffer.js";
import { showHistory } from "../history.js";
import { layout, load, hashFor, ago, dialog, toast, heldWhileEditing } from "../page.js";
import { serialDraw } from "../redraw.js";
import { onChange } from "../live.js";
import { desktopWords, sentWord } from "../desktop.js";
import { DAYS, quietText, quietBody, heldText } from "../quiet.js";
import { secret as secretInput } from "../secret.js";
import { recapSettings, recapFallback } from "../recap.js";

// The desktop target is stored as `macos`; what it is called depends on the platform (#51), set on every draw from `os` in /meta.
let W = desktopWords("macos");

const NAMES = { slack: "Slack", teams: "Microsoft Teams", telegram: "Telegram", webhook: "Webhook" };
const BLURB = {
  slack: "An incoming webhook in your workspace.",
  teams: "A workflow in a channel, made from Teams' Workflows.",
  telegram: "A bot you made with BotFather, and the chat it writes to.",
  webhook: "Any https address that takes JSON (ntfy, Discord, your own).",
};
// Teams answers before it posts, so a 2xx is "accepted", not "seen".
const ACCEPTED = "Teams answers before it posts; if a test does not appear, check the workflow's run history.";
const reached = (ch) => ch === "teams" ? "Teams accepted the test; it should appear in the channel shortly" : `a test reached ${NAMES[ch]}`;

// #43: Telegram and Slack can also carry the decision on a waiting draft.
const CAN_DECIDE = ["telegram", "slack"];
const OWNER_HELP = {
  telegram: "The number from @userinfobot, not your @name. Only presses from this account count; anyone else is refused and recorded.",
  slack: "In Slack: your profile → ⋮ → Copy member ID. Only presses from this account count; anyone else is refused and recorded.",
};
const PREVIEW = ["Hangar: approval needed", "issue-triage proposes: Reply on the dev list", "Replies to: [DISCUSS] Deprecate the legacy plugin API from author@example.org", "To: dev@lists.example.org", "Subject: Re: [DISCUSS] Deprecate the legacy plugin API", "", "--- Draft text ---", "┃ Thanks for writing this up. I'm in favour of deprecating the legacy plugin compatibility layer in 3.3 …", "--- Draft text ends ---", "", "Why (the automation's own words): you asked to weigh in on deprecations in your areas.", "", "Reply: snooze 1h · why · reject: reason", "", "[ Approve ]  [ Reject ]  [ Open in Hangar ]"];

/** What replies in the chat do (#80), and, for Slack, how to get them heard: its app must send message events. */
function repliesLine(c, st) {
  if (c.channel === "slack" && !st.last_reply) {
    const ways = (c.interactive.replies_setup || []).map((o) => html`for ${o.what}: the bot event <span class="mono">${o.event}</span> and the scope <span class="mono">${o.scope}</span>`);
    return html`<div class="warn"><b>Replies: no message heard since Hangar started.</b> If a reply in an offer's thread gets no answer, Slack is not sending message events for this conversation: in the app's Event Subscriptions and scopes add, ${ways.map((w, i) => html`${i ? " or, " : ""}${w}`)}, then reinstall the app to the workspace. The buttons work either way.</div>`;
  }
  const heard = st.last_owner_reply ? ` Last reply ${ago(st.last_owner_reply, " ago")}, from you.` : "";
  return html`<div><b>Replies: on</b> <span class="muted">· snooze, why, reject: reply to a draft's message, from you only. Approve stays a button.${heard}</span></div>`;
}

function chatLine(c) {
  const i = c.interactive;
  const who = NAMES[c.channel];
  if (!i) return html`<div class="muted">Approve from ${who}: off. Decide a draft with a button in the chat; the Inbox stays the fallback.</div>`;
  const st = i.status || {};
  const paused = st.state === "paused";
  return html`<div><b>Approve from ${who}: ${paused ? html`<span class="warn">paused</span>` : "on"}</b> · <span class="mono">${i.masked}</span> · never for held, flagged, over-contract or Inbox-only drafts</div>
    ${paused ? html`<div class="warn">Buttons paused: ${st.error || "no connection"} since ${ago(st.since, "")}. The Inbox still works and nothing is decided on a timeout. Retrying${st.retry_secs ? `, next try in ${st.retry_secs} s` : ""}.</div>`
      : html`<div class="muted">${st.state === "listening" ? "Listening (outbound only)." : "Connecting…"} ${st.last_press ? `Last press ${ago(st.last_press, " ago")}, from you.` : ""}</div>`}
    ${st.state === "listening" ? repliesLine(c, st) : ""}`;
}

const FILTERS = [["Everything", ""], ["Runs", "run_failed"], ["Held", "held"], ["Budget", "budget"], ["Limits", "limits"], ["Learning", "learning"]];

function kindsList(kinds) {
  return kinds.length ? kinds.join(", ") : html`<span class="muted">no kinds</span>`;
}

// #31: each channel (and this Mac) takes alerts at once or in a daily summary.
const timingText = (when, waiting) => when && when.daily
  ? html`<b>Daily at ${when.daily}</b> · ${waiting} waiting for today's summary`
  : "At once";
const timingFields = (when) => html`<div class="grid two">${field("When", select([["now", "At once: each alert as it happens"], ["daily", "Daily: one summary"]], when && when.daily ? "daily" : "now", { name: "when" }))}${field("Summary at", input((when && when.daily) || "09:00", { name: "at", type: "time" }), { help: "Local time. Held, disk and system alerts always go at once." })}</div>`;
const whenOf = (values) => (values.when === "daily" ? { daily: values.at || "09:00" } : "now");

function channelCard(c) {
  const st = c.status || {};
  const failing = !!st.failing_since;
  const status = !c.configured ? pill("not set up") : failing ? checkPill("fail") : checkPill("pass");
  const signIn = c.channel === "teams" && [401, 403].includes(st.last_code)
    ? " This workflow asks for sign-in: in Teams, set who can trigger it to Anyone." : "";
  const last = failing
    ? html`<span class="bad">Sends fail since ${ago(st.failing_since, " ago")}: ${st.last_code ? `HTTP ${st.last_code}` : "no answer"}. You were told once on ${W.lower}.${signIn}</span>`
    : st.last_sent ? `Last sent ${ago(st.last_sent, " ago")}.` : c.configured ? "Nothing sent yet." : "";
  const note = c.configured && c.channel === "teams" && !failing ? html` <span class="muted">${ACCEPTED}</span>` : "";
  const actions = c.configured
    ? html`${btn("Test", { cls: "sm", data: { test: c.channel } })}${btn("Kinds and timing…", { cls: "sm", data: { kinds: c.channel } })}${CAN_DECIDE.includes(c.channel) ? html`${c.interactive ? btn("Send a test offer", { cls: "sm", data: { offer: c.channel } }) : ""}${btn("Approve from chat…", { cls: "sm", data: { chat: c.channel } })}` : ""}${btn("Remove", { cls: "sm", data: { remove: c.channel } })}`
    : btn("Set up…", { cls: "sm", kind: "primary", data: { setup: c.channel } });
  return card({ icon: "bell", title: NAMES[c.channel], aside: status, id: `channel-${c.channel}`,
    body: html`<div class="pad stack"><div>${c.configured ? html`${timingText(c.when, c.waiting)} · ${kindsList(c.kinds)} · <span class="mono">${c.masked}</span>` : html`<span class="muted">${BLURB[c.channel]}</span>`}</div>${last ? html`<div class="muted">${last}${note}</div>` : ""}${c.configured && CAN_DECIDE.includes(c.channel) ? chatLine(c) : ""}<div class="tune-btns">${actions}</div></div>` });
}

// #72: deciding a waiting draft from the desktop notification: the owner's switch (Linux, a server with buttons), and what
// this machine can do now. On macOS a notification from a script cannot carry buttons, so it opens the Inbox.
const NOTE_NEVER = "never for held, flagged, over-contract or Inbox-only drafts";
function decideLine(view) {
  const d = view.desktop_decide;
  if (!d) return "";
  // Notifications are off in hangar.yaml: said, not left out.
  if (d.state === "off") return html`<div class="muted"><b>Approve from notifications: not available.</b> There is nothing to put buttons on: ${d.detail}.</div>`;
  if (d.state === "macos") return html`<div class="muted"><b>Approve from notifications: not on this Mac.</b> A notification from a script cannot carry buttons, and the only way to add them is a signed helper app, which Hangar does not ship. A notification opens the Inbox, where the draft waits.</div>`;
  const verify = d.verify_first || [];
  const can = (d.state === "available" || d.state === "checking") && !verify.length;
  const sw = toggle("Approve from notifications", d.on, { a: { "data-decide": "1", ...(can || d.on ? {} : { disabled: true }) } });
  // #72: no button while an installed AI tool has not shown, by Verify safety's session bus line, that a run cannot reach the bus.
  if (verify.length && (d.state === "available" || d.state === "checking")) {
    const names = verify.join(" and ");
    return d.on
      ? html`<div>${sw} <span class="muted">· <b>on</b></span></div><div class="warn">Buttons are off now: ${names} has not passed Verify safety's session bus line on its current version. Notifications stay plain, and open ones were taken away. ${lnk(`Verify ${names}`, "#/agents")} to bring them back.</div><div>${answered(d)}</div>`
      : html`<div>${sw}</div><div class="warn">Buttons stay off until Verify safety has passed its session bus line for ${names}: a run that could reach the desktop session bus could press Approve. ${lnk(`Verify ${names}`, "#/agents")} first; Hangar then offers them by itself.</div>${answered(d)}`;
  }
  if (!can) return html`<div>${sw}</div><div class="warn">${d.on ? "Buttons are not available now: " : "Not available: "}${d.detail}. Notifications still open the Inbox. Hangar checks again each time.</div>`;
  const last = d.last_press ? html` Last press ${ago(d.last_press, " ago")}.` : "";
  return d.on
    ? html`<div>${sw} <span class="muted">· <b>on</b> · each button works once, for 24 hours, for exactly the text sent · ${NOTE_NEVER}</span></div>${d.held_back ? html`<div class="warn">No buttons will appear: ${d.held_back}.</div>` : ""}<div class="muted">${d.state === "checking" ? "Asking the notification service." : "Available: your notification server offers buttons."}${answered(d)} Only its own answer counts; Hangar ignores a press from anything else.${last}</div>`
    : html`<div>${sw} <span class="muted">· off. Decide a draft with buttons on the notification itself; the Inbox stays the fallback.</span></div><div class="muted">${d.state === "checking" ? "Asking the notification service." : "Available: your notification server offers buttons."}${answered(d)}</div>`;
}

// Which program answers as the notification service (any program of the owner's can claim the name when no daemon holds it).
const answered = (d) => d.answered_by
  ? html`<span class="muted"> Answered by <span class="mono">${d.answered_by}</span>.</span>`
  : html`<span class="muted"> Answered by: unknown (could not read the program).</span>`;

// What the notification shows (the chats' text, with its limit): Approve only when all of it fits.
const NOTE_HEAD = ["Hangar: approval needed", "issue-triage proposes: Reply on the dev list", "To: dev@lists.example.org", "Subject: Re: [DISCUSS] Deprecate the legacy plugin API", "", "--- Draft text ---"];
const NOTE_TEXT = ["┃ Thanks for writing this up. I'm in favour of the direction.", "┃ Could the deprecation warning name the replacement?", "--- Draft text ends ---"];
async function decidePreview() {
  const lines = [...NOTE_HEAD, ...NOTE_TEXT];
  await dialog("Approve from notifications", html`<div class="stack">
    <div><b>What you will see on ${W.lower}</b></div>
    <div class="mono ev-diff">${lines.map((l) => html`<div>${l || html`&nbsp;`}</div>`)}</div>
    <div class="tune-btns">${btn("Approve", { cls: "sm", kind: "primary" })}${btn("Reject", { cls: "sm" })}${btn("Open", { cls: "sm" })}</div>
    <div class="muted">Too long for a banner to show whole? A text over 400 characters or 8 lines, or a notification over 900 characters or 20 lines counting its header, "Replies to" line, recipients, subject and why (so a long why can cost Approve even with a short text), gets only Reject and Open; Open goes to the Inbox, which shows all of it.</div>
    <div class="muted">Each button works once, for 24 hours, for exactly the text sent. The text goes in full to the notification server; a server may still show less, and the Inbox shows all. Approve goes through the same gate as the Inbox: if the draft changed, was decided elsewhere or the button was used, Hangar refuses and says why in a notification. An approval waits out the same undo window; Undo is in the Inbox.</div>
    ${alert("The draft's text shows on your screen.", "It is on the notification, and in your notification centre until you clear it. Turn this on only where that is fine.", "info")}
    <div class="muted"><b>Never offered here:</b> drafts from a held automation or a case flagged for possible injection, drafts over their action's contract, actions marked <span class="mono">never_remote: true</span>, actions that use a connector's <span class="mono">destructive</span> tools, and anything during quiet hours or while snoozed. Only the notification server's own answer for a notification Hangar sent counts.</div></div>`,
  html`${btn("Close", { kind: "quiet", data: { act: "no" } })}`, { icon: "bell", wide: true });
}

function macCard(view) {
  const muted = view.macos_muted;
  const body = view.notifications
    ? html`${timingText(view.macos_when, view.macos_waiting)} · ${muted.length ? html`every kind but ${muted.join(", ")}` : "every kind"} <span class="muted">· on ${W.lower} only, with the full detail</span>`
    : html`<span class="muted">Off (<span class="mono">notifications: false</span> in hangar.yaml). Alerts are still kept here and sent to channels.</span>`;
  return card({ icon: "bell", title: W.card, aside: checkPill(view.notifications ? "pass" : "skip"), id: "channel-macos",
    body: html`<div class="pad stack"><div>${body}</div>${decideLine(view)}<div class="tune-btns">${btn("Kinds and timing…", { cls: "sm", data: { mutes: "1" } })}${view.desktop_decide?.on ? btn("What you will see…", { cls: "sm", data: { preview: "1" } }) : ""}</div></div>` });
}

// #50: urgency is Hangar's, one table for every channel; the owner chooses hours, and whether critical alerts break through them.
const URGENCY = [
  ["Critical", "bad", "sent at once, even in quiet hours", "Possible prompt injection (held) · Disk space · Hangar itself · a draft whose deadline passes within the hour"],
  ["Normal", "warn", "sent at once; held in quiet hours and delivered folded into one message when they end", "A draft waits · A run failed or was blocked · Budget · An event source fails · An approved action failed · Evals failed · a deadline nearing"],
  ["Low", "info", "only in the one digest, once you set its time", "A soft limit keeps being passed · Knowledge waits · Suggestions and proposals"],
];

function urgencyCard(view) {
  const waiting = view.channels.reduce((n, c) => n + (c.waiting || 0), 0) + (view.macos_waiting || 0);
  return card({ icon: "bell", title: "What interrupts you", aside: "decided by Hangar, the same for every channel", id: "urgency",
    body: html`<div class="pad stack">
      ${tbl(["Urgency", "What happens", "Which alerts"], URGENCY.map(([u, tone, what, which]) => [html`<span class="${tone}">${u}</span>`, what, html`<span class="muted">${which}</span>`]))}
      <div class="grid two">${field("One digest at", html`<input type="time" name="digest" value="${view.digest_at || ""}" aria-label="One digest at" data-digest>`, { help: `Local time, for every channel and ${W.lower}: counts and a link, never a draft's text. Low alerts wait for it; a channel on a daily summary uses it too. Empty: no digest.` })}<div class="quiet-line"><span><b>Digest</b> ${view.digest_at ? `at ${view.digest_at}` : "not set: low alerts go at once"}</span>${waiting ? html`<span>${waiting} waiting for a summary</span>` : ""}</div></div></div>` });
}

function quietCard(view) {
  const rows = [[W.name, "macos", view.macos_quiet, view.macos_quiet_waiting], ...view.channels.filter((c) => c.configured).map((c) => [NAMES[c.channel], c.channel, c.quiet, c.quiet_waiting])];
  return card({ icon: "bell", title: "Quiet hours", aside: "per channel and day, in your time zone", id: "quiet",
    body: html`<div class="pad stack">
      ${tbl(["Where", "Quiet", "Critical alerts", "Held now", ""], rows.map(([name, target, q, held]) => [
        name, q.days.length ? html`<span class="mono">${quietText(q)}</span>` : html`<span class="muted">off</span>`,
        q.days.length ? (q.critical_through ? "break through" : html`<span class="warn">held too (you turned this on)</span>`) : "",
        held ? html`<span class="info">${heldText(held)}</span>` : "—", btn("Edit…", { cls: "sm", data: { quiet: target } })]))}
      <div class="quiet-line">What is held is kept (it survives a restart) and goes out as one message when the hours end, with counts and a link. A draft that waits in a chat is offered there fresh, once, when they end.</div></div>` });
}

async function editQuiet(target, view, refresh) {
  const q = target === "macos" ? view.macos_quiet : view.channels.find((c) => c.channel === target).quiet;
  const on = q.days.length ? q.days : [0, 1, 2, 3, 4, 5, 6];
  const body = html`<div class="stack">
    <div class="quiet-times">${field("Quiet from", html`<input type="time" name="start" value="${q.start}" aria-label="Quiet from">`)}${field("Until", html`<input type="time" name="end" value="${q.end}" aria-label="Until">`, { help: "The next morning when it is earlier than the start." })}</div>
    ${field("On the nights that start on", html`<div class="quiet-days">${DAYS.map((d, i) => check(d, on.includes(i), { name: `day${i}` }))}</div>`, { help: "Untick every day to turn quiet hours off." })}
    <div class="quiet-opt">${check("Let critical alerts break through (recommended)", q.critical_through, { name: "critical_through" })}<div class="snz-note">A held automation, low disk and a draft whose deadline passes within the hour are sent at once, whatever the hour. Turn this off and they wait for the morning here; Hangar still shows them in the Inbox.</div></div>
    <div class="muted">Read on your clock like a schedule: across a daylight-saving change the window still ends at its wall-clock time.</div></div>`;
  const r = await dialog(`Quiet hours: ${target === "macos" ? W.lower : NAMES[target]}`, body, html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Save", { kind: "primary", icon: "check", data: { act: "yes" } })}`, { icon: "bell", wide: true });
  if (!r || r.act !== "yes") return;
  const req = quietBody(r.values);
  if (req.error) { toast(`Not saved: ${req.error}`, "bad"); return; }
  try {
    await put(`/alerts/quiet/${target}`, req);
    toast(req.days.length ? "Quiet hours saved" : "Quiet hours are off", "ok");
    refresh();
  } catch (e) { toast(`Not saved: ${e.message}`, "bad"); }
}

// The weekly recap (#79) is sent where its own setting says, never by a channel's kinds: only this computer's list has it.
function kindChecks(view, on, { recap = false } = {}) {
  return html`<div class="grid two">${view.kinds.filter(([k]) => recap || k !== "recap").map(([k, label]) => check(html`${label} <span class="muted mono">${k}</span>`, on.includes(k), { name: k }))}</div>`;
}

const chosen = (values, view) => view.kinds.map(([k]) => k).filter((k) => values[k] === true);

async function setUp(ch, view, refresh) {
  const fields = ch === "telegram"
    ? html`${field("Bot token", secretInput("", { name: "token", ph: "123456:ABC…", label: "Bot token" }), { help: "From @BotFather." })}${field("Chat id", input("", { name: "chat", ph: "-100123456 or @channel" }))}`
    : ch === "teams"
    ? field("Workflow URL", secretInput("", { name: "url", ph: "https://….logic.azure.com:443/workflows/…", label: "Workflow URL" }),
      { help: "In a Teams channel: Workflows → “Post to a channel when a webhook request is received”, then copy its URL." })
    : field(ch === "slack" ? "Incoming webhook URL" : "Address", secretInput("", { name: "url", ph: ch === "slack" ? "https://hooks.slack.com/services/…" : "https://ntfy.sh/your-topic", label: ch === "slack" ? "Incoming webhook URL" : "Address" }),
      { help: ch === "webhook" ? "The address can carry a secret (a topic name or a key), so it is shown masked. https on port 443, a host name (no IP address), no user or password in it." : "" });
  const warn = ch === "webhook"
    ? alert("A webhook is a third party.", "Whoever runs that address sees every alert you route to it.", "warn")
    : ch === "teams"
    ? html`${alert("What Teams will see.", "A card with Hangar's own words: what happened, the automation's id, and a link to this app. A held alert tells the channel that an automation was flagged.", "info")}<div class="muted">Teams answers before it posts. If the test does not appear in the channel, check the workflow's run history in Teams.</div>`
    : alert(`What ${NAMES[ch]} will see.`, "Only Hangar's own words: the automation's id, what happened, and a link to this app. A held alert tells the channel that an automation was flagged.", "info");
  const r = await dialog(`Send alerts to ${NAMES[ch]}`, html`<div class="stack">${fields}<div class="muted">Kept in Hangar's private state, never in a definition, and shown masked from now on.</div><div><b>Kinds to send</b></div>${kindChecks(view, view.kinds.map(([k]) => k).filter((k) => k !== "learning"))}${warn}</div>`,
    html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Save and send a test", { kind: "primary", icon: "check", data: { act: "yes" } })}`, { icon: "bell", wide: true });
  if (!r || r.act !== "yes") return;
  const secret = ch === "telegram" ? { type: "telegram", token: (r.values.token || "").trim(), chat: (r.values.chat || "").trim() } : { type: ch, url: (r.values.url || "").trim() };
  try {
    const saved = await put(`/alerts/channels/${ch}`, { secret, kinds: chosen(r.values, view) });
    if (saved.note) toast(saved.note, "bad");
  } catch (e) { toast(`Not saved: ${e.message}`, "bad"); return; }
  try {
    await post(`/alerts/channels/${ch}/test`);
    toast(`Saved · ${reached(ch)}`, "ok");
  } catch (e) { toast(`Saved, but the test failed: ${e.message}`, "bad"); }
  refresh();
}

/** The server refuses a Slack channel id that is not a direct message (an id starting with D): said inside the dialog. */
const notDirect = (e) => e.status === 422 && /direct message/.test(e.message);

async function approveFromChat(ch, view, refresh, again = null) {
  const c = view.channels.find((x) => x.channel === ch);
  const slack = ch === "slack";
  const on = !!c.interactive;
  const was = again?.values || {};
  const body = html`<div class="stack">
    ${field(slack ? "Your Slack member id" : "Your Telegram user id", input(was.owner || "", { name: "owner", ph: slack ? "U02ABCD8Q" : "5123456789" }), { help: OWNER_HELP[ch] })}
    ${slack ? html`${field("Bot token", secretInput(was.bot_token || "", { name: "bot_token", ph: "xoxb-…", label: "Bot token" }), { help: `Posts the message and updates it (chat:write). Kept in Hangar's private state, shown masked.${on ? " Leave empty to keep the stored one." : ""}` })}${field("App-level token", secretInput(was.app_token || "", { name: "app_token", ph: "xapp-…", label: "App-level token" }), { help: `Opens Socket Mode (connections:write), an outbound WebSocket. Kept in Hangar's private state, shown masked.${on ? " Leave empty to keep the stored one." : ""}` })}${field("Channel id", input(was.channel || "", { name: "channel", ph: "D02ABCD8Q" }), { help: "Where offers are posted. It must be a direct message with the Hangar app: an id starting with D." })}${again?.notDirect ? alert("That is not a direct message.", "Decisions from Slack work only in a direct message with the app (an id starting with D).", "bad") : ""}`
      : html`<div class="muted">Hangar asks Telegram for updates (long polling) with the bot you already set up: no public address, nothing listens on ${W.lower} but the app. Replies (snooze, why, reject) need no extra step; reply to Hangar's message. Use a chat with only you in it: the chat id above must be your own.</div>`}
    <div><b>What you will see in ${NAMES[ch]}</b></div><div class="mono ev-diff">${PREVIEW.map((l) => html`<div>${l || html`&nbsp;`}</div>`)}</div>
    <div class="muted">Each button works once, for 24 hours, for exactly the text shown. Approve goes through the same gate as the Inbox: if the draft changed, was decided elsewhere or the button was used, Hangar refuses and says so. An approval waits out the same undo window; Undo is in the Inbox. A draft too long to read in the chat can only be rejected there. Turning this on sends "A draft waits" to this channel as an offer instead of a plain alert.</div>
    <div class="muted"><b>Never offered in chat:</b> drafts from a held automation or a case flagged for possible injection, drafts over their action's contract, actions marked <span class="mono">never_remote: true</span> in <span class="mono">actions.yaml</span>, and actions that use a connector's <span class="mono">destructive</span> tools. They wait in the Inbox.</div></div>`;
  const r = await dialog(`Approve from ${NAMES[ch]}`, body,
    html`${on ? btn("Turn off", { kind: "quiet", data: { act: "off" } }) : ""}${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Save and send a test offer", { kind: "primary", icon: "check", data: { act: "yes" } })}`, { icon: "bell", wide: true });
  if (!r) return;
  if (r.act === "off") {
    try { await del(`/alerts/channels/${ch}/interactive`); toast(`Approving from ${NAMES[ch]} is off`, "ok"); refresh(); } catch (e) { toast(e.message, "bad"); }
    return;
  }
  if (r.act !== "yes") return;
  const v = r.values;
  const payload = { owner: (v.owner || "").trim() };
  if (slack) for (const k of ["bot_token", "app_token", "channel"]) if ((v[k] || "").trim()) payload[k] = v[k].trim();
  try {
    await put(`/alerts/channels/${ch}/interactive`, payload);
  } catch (e) {
    if (slack && notDirect(e)) return approveFromChat(ch, view, refresh, { values: v, notDirect: true });
    toast(`Not saved: ${e.message}`, "bad");
    return;
  }
  try {
    await post(`/alerts/channels/${ch}/interactive/test`);
    toast(`Saved · a test offer is in ${NAMES[ch]}: press Approve there; nothing is decided`, "ok");
  } catch (e) { toast(`Saved, but the test offer failed: ${e.message}`, "bad"); }
  refresh();
}

async function editKinds(ch, view, refresh) {
  const c = view.channels.find((x) => x.channel === ch);
  const r = await dialog(`Kinds and timing for ${NAMES[ch]}`, html`<div class="stack">${timingFields(c.when)}<div><b>Kinds to send</b></div>${kindChecks(view, c.kinds)}</div>`, html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Save", { kind: "primary", icon: "check", data: { act: "yes" } })}`, { icon: "bell", wide: true });
  if (!r || r.act !== "yes") return;
  try {
    await put(`/alerts/channels/${ch}`, { kinds: chosen(r.values, view), when: whenOf(r.values) });
    toast(`${NAMES[ch]} kinds saved`, "ok");
    refresh();
  } catch (e) { toast(`Not saved: ${e.message}`, "bad"); }
}

async function editMutes(view, refresh) {
  const on = view.kinds.map(([k]) => k).filter((k) => !view.macos_muted.includes(k));
  const r = await dialog(`Kinds and timing on ${W.lower}`, html`<div class="stack">${timingFields(view.macos_when)}<div><b>Kinds to show</b></div>${kindChecks(view, on, { recap: true })}</div>`, html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Save", { kind: "primary", icon: "check", data: { act: "yes" } })}`, { icon: "bell", wide: true });
  if (!r || r.act !== "yes") return;
  const keep = chosen(r.values, view);
  try {
    await put("/alerts/macos", { muted: view.kinds.map(([k]) => k).filter((k) => !keep.includes(k)), when: whenOf(r.values) });
    toast(`${W.name}'s kinds saved`, "ok");
    refresh();
  } catch (e) { toast(`Not saved: ${e.message}`, "bad"); }
}

/** #76: the digest time and quiet hours, suggested from when you decide; what is offered, applied, and why nothing is. */
const NOTE = html`Only your own times count, from the friction log on this machine: your draft decisions and what you click or type in the app, never anything a run, an event or an automation writes. A suggestion is written only when you click Change, after showing the exact line, and Undo puts back exactly what was there. <b>It never delays a critical alert:</b> a critical alert goes at once whatever the digest time, and a quiet window Hangar writes lets critical alerts through. Times are your local time, read like a schedule.`;
const nextDigest = (x) => {
  const [h, m] = x.to.split(":").map(Number);
  const now = new Date();
  return `${now.getHours() * 60 + now.getMinutes() < h * 60 + m ? "today" : "tomorrow"} at ${x.to}`;
};
function rhythmCard(r, mine, offers, problem) {
  const aside = html`<span class="muted">suggested, never applied without you</span>`;
  if (problem) return card({ icon: "sparkle", title: "From your own times", aside, id: "rhythm-card", body: html`<div class="pad">${alert("Could not read what Hangar suggests from your own times.", `${problem}. Nothing is suggested or changed; open this page again to retry.`, "bad")}</div>`, note: NOTE });
  const pending = mine.filter((x) => x.status === "pending");
  const applied = mine.filter((x) => x.status === "applied").slice(0, 3);
  const notes = rhythmStatus(r, { covered: covered(mine) });
  const rows = [
    ...pending.map((x) => [pill("suggested", "info"), html`${lnk(rhythmTitle(x), `#/inbox/${x.id}`)}<div class="sub2">${x.rhythm?.reason || ""} · ${ago(x.created_at, " ago")}</div>${diff(rhythmLines(x))}${x.rhythm?.kind === "quiet" ? html`<div class="sub2">${pill("note", "info")} Critical alerts still come through at once.</div>` : ""}${settingQuestion(x)}`, ""]),
    ...applied.map((x) => [pill("applied", "ok"), html`${rhythmDone(x)}<div class="sub2">was ${x.from_words} · applied ${ago(x.decided_at || x.created_at, " ago")}${x.rhythm?.kind === "digest" && canUndo(x) ? ` · next digest ${nextDigest(x)}` : ""}</div>`,
      canUndo(x) ? btn("Undo", { cls: "sm", icon: "refresh", data: { undo: x.id } }) : html`<span class="muted">${NOTHING_TO_UNDO}</span>`]),
  ];
  return card({ icon: "sparkle", title: "From your own times", aside, id: "rhythm-card",
    body: html`${offersBlock(offers)}${notes.map((n) => (n[0] === "ok" ? html`<div class="pad"><div class="empty-line">${n[1]} ${n[2]}</div></div>` : html`<div class="pad">${alert(n[1], n[2], n[0])}${r.log_on ? "" : html`<div class="sub2">${lnk("Turn the friction log on in Settings", "#/settings/friction")}</div>`}</div>`))}${rows.length ? tbl(["Status", "Setting", ""], rows) : ""}`, note: NOTE });
}


export async function renderAlerts(host, params) {
  const { detail } = layout(host, "canvas");
  const kind = params.query.get("kind") || "";
  // The skeleton is for the first draw only; later draws (live or the page's own) replace the page in place, one at a
  // time, and a live one waits while the owner is editing a setting.
  const draw = () => d.run();
  const d = serialDraw(async (first) => {
    const both = await load(detail, () => Promise.all([api("/alerts/settings"), api(`/alerts?${new URLSearchParams(kind ? { kind } : {})}`), api("/alerts/rhythm").then((ok) => ({ ok }), (e) => ({ error: e.message }))]), { skel: first ? skelDetail(3) : "", what: "alerts" });
    if (!both) return;
    const [view, rows, read] = both;
    const rhythm = read.ok;
    let problem = read.error || "";
    // Read after the status, which makes any offer the owner's times now show.
    let mine = [];
    if (rhythm) {
      try { mine = (await api("/suggestions?status=pending,applied")).filter((x) => x.automation_id === "home:alerts"); } catch (e) { problem = e.message; }
    }
    const offers = rhythm ? await loadOffers("home:alerts") : [];
    W = desktopWords((await api("/meta").catch(() => null))?.os);
    // The weekly recap (#79): its day and channel. A read that fails leaves the card out, never the page.
    const recap = await api("/recap").catch(() => null);
    const recapTargets = [["macos", W.name], ...view.channels.filter((c) => c.configured).map((c) => [c.channel, NAMES[c.channel]])];
    detail.innerHTML = v(html`
      ${head("Alerts", ["kept 90 days", "the text sent out is Hangar's own"], `Everything Hangar tells you, and where it goes. What leaves ${W.lower} names the automation, what happened and a link back here; never a run's title, text or errors.`)}
      ${view.problem ? alert("Alert settings cannot be read.", `${view.problem}. Channels get nothing until state/alerts.json is fixed or removed; Hangar does not write over it.`, "bad") : ""}
      ${urgencyCard(view)}
      ${recap ? recapSettings(recap, recapTargets) : recapFallback(recapTargets)}
      ${quietCard(view)}
      ${rhythmCard(rhythm, mine, offers, problem)}
      <div id="alerts-history"></div>
      <div class="grid two">${macCard(view)}${view.channels.map(channelCard)}</div>
      ${tabs(FILTERS.map(([l, k]) => [l, null, k]), kind, "", { hrefFor: (k) => hashFor("#/alerts", { kind: k }) })}
      ${rows.length ? card({ icon: "bell", title: "History", id: "alert-history", body: tbl([["When", "nw"], "Kind", "Automation", "Sent", "To"], rows.map((a) => [
        ago(a.at, " ago"), html`<span class="mono">${a.kind}</span>`, a.automation ? lnk(a.automation, `#/automations/${a.automation}`) : html`<span class="muted">—</span>`,
        a.link ? lnk(a.text, `#/${a.link}`) : a.text, a.sent_to.map((x) => sentWord(x, W)).join(", ") || html`<span class="muted">nowhere</span>`,
      ])), note: `The links in an alert open this app, so they work on ${W.lower} only.` }) : empty("No alerts yet.", "When Hangar has something to tell you, it is kept here, and sent to the channels you set up.", { icon: "bell" })}`);
    if (rhythm && !problem) {
      // A decision made here is what the History shows next, so it opens.
      const decided = () => { wantHistory(true); draw(); };
      bindSettings(detail, (id) => mine.find((x) => x.id === id), decided);
      wireOffers(detail, offers, draw);
      detail.querySelectorAll("[data-undo]").forEach((b) => (b.onclick = async () => {
        if (b.disabled) return;
        b.disabled = true;
        if (await undoSetting(mine.find((x) => x.id === b.dataset.undo))) decided(); else b.disabled = false;
      }));
    }
    detail.querySelectorAll("[data-setup]").forEach((b) => (b.onclick = () => setUp(b.dataset.setup, view, draw)));
    detail.querySelectorAll("[data-chat]").forEach((b) => (b.onclick = () => approveFromChat(b.dataset.chat, view, draw)));
    detail.querySelectorAll("[data-offer]").forEach((b) => (b.onclick = async () => {
      try { await post(`/alerts/channels/${b.dataset.offer}/interactive/test`); toast(`A test offer is in ${NAMES[b.dataset.offer]}: press Approve there; nothing is decided`, "ok"); } catch (e) { toast(`Test offer failed: ${e.message}`, "bad"); }
      draw();
    }));
    detail.querySelectorAll("[data-quiet]").forEach((b) => (b.onclick = () => editQuiet(b.dataset.quiet, view, draw)));
    detail.querySelector("[data-digest]")?.addEventListener("change", async (e) => {
      const at = e.target.value || null;
      try { await put("/alerts/digest", { at }); toast(at ? `One digest at ${at}` : "No digest: low alerts go at once", "ok"); } catch (err) { toast(`Not saved: ${err.message}`, "bad"); }
      draw();
    });
    // Picking the day or where it goes (#79): one write of both, from what the page shows.
    const saveRecap = async () => {
      const selects = detail.querySelectorAll('[name="recap-day"], [name="recap-channel"]');
      const day = detail.querySelector('[name="recap-day"]')?.value || null;
      const channel = day ? detail.querySelector('[name="recap-channel"]')?.value || null : null;
      // While the write is out, the choice cannot be changed again under it.
      selects.forEach((el) => { el.disabled = true; });
      try { await put("/alerts/recap", { day, channel }); toast(day ? `Weekly recap on ${day}s${channel ? `, also to ${recapTargets.find((t) => t[0] === channel)?.[1] ?? channel}` : ""}` : "Weekly recap is off", "ok"); } catch (err) { toast(`Not saved: ${err.message}`, "bad"); }
      draw();
    };
    detail.querySelectorAll('[name="recap-day"], [name="recap-channel"]').forEach((el) => el.addEventListener("change", saveRecap));
    detail.querySelectorAll("[data-kinds]").forEach((b) => (b.onclick = () => editKinds(b.dataset.kinds, view, draw)));
    detail.querySelector("[data-mutes]")?.addEventListener("click", () => editMutes(view, draw));
    detail.querySelector("[data-preview]")?.addEventListener("click", decidePreview);
    detail.querySelector("[data-decide]")?.addEventListener("change", async (e) => {
      const on = e.target.checked;
      try {
        await put("/alerts/macos/decide", { on });
        toast(on ? "Approve from notifications is on: the next draft that waits has buttons" : "Approve from notifications is off", "ok");
      } catch (err) { toast(`Not saved: ${err.message}`, "bad"); }
      draw();
    });
    detail.querySelectorAll("[data-test]").forEach((b) => (b.onclick = async () => {
      try { await post(`/alerts/channels/${b.dataset.test}/test`); toast(b.dataset.test === "teams" ? "Teams accepted the test" : `Test sent to ${NAMES[b.dataset.test]}`, "ok"); } catch (e) { toast(`Test failed: ${e.message}`, "bad"); }
      draw();
    }));
    detail.querySelectorAll("[data-remove]").forEach((b) => (b.onclick = async () => {
      try { await del(`/alerts/channels/${b.dataset.remove}`); toast(`${NAMES[b.dataset.remove]} removed`, "ok"); draw(); } catch (e) { toast(e.message, "bad"); }
    }));
    // Last, and not waited for: every button above works while the History is still being read.
    if (rhythm) {
      const slot = detail.querySelector("#alerts-history");
      showHistory(slot, "/alerts/history", { aside: "changes Hangar's suggestions made to the alert settings", open: historyWanted() }).then(() => {
        slot?.querySelector("details")?.addEventListener("toggle", (e) => wantHistory(e.target.open));
      });
    }
  }, heldWhileEditing(detail));
  await d.run();
  return onChange(["alert", "suggestion"], d.live, 1000);
}
