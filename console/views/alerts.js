// #26: Alerts. Every notification is one typed alert, kept here; channels
// (macOS, Slack, Microsoft Teams, Telegram, a webhook) get the kinds the owner routes to them.
// What leaves the Mac is only Hangar's own words: the automation's id, the
// kind, numbers and a link back to this app.
import { desktopWords, sentWord } from "../desktop.js";
import { view, layout, top, html, head, card, tbl, tabs, empty, lnk, btn, pill, alert, field, input, check, toggle, select, dialog, dialogActions, toasts, skelDetail, checkPill, diff } from "../mock.js";
import { questionBlock } from "../question.js";
import { recapSettings, recapFallback } from "../recap.js";

// #51: the desktop target is named by the platform the server runs on (`os` in GET /api/meta).
let W = desktopWords("macos");

const KINDS = [
  ["approval", "A draft waits"], ["run_failed", "A run failed"], ["run_blocked", "A run was blocked"], ["held", "Possible prompt injection"],
  ["budget", "Budget"], ["disk", "Disk space"], ["source", "An event source fails"], ["delivery", "An approved action failed"],
  ["deadline", "A deadline nears"], ["limits", "A soft limit keeps being passed"], ["evals", "Evals failed"], ["knowledge", "Knowledge waits"],
  ["learning", "Suggestions and proposals"], ["system", "Hangar itself"],
];
const ROWS = [
  ["4m", "held", "issue-triage", "issue-triage: a run showed signs of prompt injection; the automation is held.", ["macOS", "Slack"]],
  ["40m", "run_failed", "issue-triage", "issue-triage: a run failed.", ["macOS", "Slack", "Telegram (summary)"]],
  ["2h", "approval", "pr-review", "pr-review: a draft waits for your approval.", ["macOS"]],
  ["3h", "limits", "pr-review", "pr-review: its soft cost limit was passed in 4 of its last 10 measured runs.", ["macOS", "Slack"]],
  ["1d", "budget", "", "This month's spend reached 80% of $150.00.", ["macOS", "Slack", "Telegram"]],
  ["2d", "learning", "ci-watch", "ci-watch: Hangar suggests a slower schedule.", ["macOS"]],
];

// #43: Telegram and Slack can also carry the decision. `chat`: "" or "off" (not on), "on", "paused" (the connection is down).
const chatLine = (chat, who, owner) => chat === "on" || chat === "paused"
  ? html`<div><b>Approve from ${who}: ${chat === "paused" ? html`<span class="warn">paused</span>` : "on"}</b> · owner <span class="mono">${owner}</span> · never for held, flagged, over-contract or Inbox-only drafts</div>${chat === "paused" ? html`<div class="warn">Buttons paused: no connection to ${who} since 10:42. The Inbox still works and nothing is decided on a timeout. Retrying, next try in 2 min.</div>` : html`<div class="muted">Listening (outbound only). Last press 12m ago, from you.</div>`}`
  : html`<div class="muted">Approve from ${who}: off. Decide a draft with a button in the chat; the Inbox stays the fallback.</div>`;
const chatBtn = (chat) => chat === "on" || chat === "paused" ? html`${btn("Send a test offer", { cls: "sm" })}${btn("Approve from chat…", { cls: "sm" })}` : btn("Approve from chat…", { cls: "sm" });

// #72: a draft decided from the desktop notification. `desktop`: "" (not drawn), "off", "on", "no-actions", "no-bus", "macos".
// Linux only; the switch is the owner's opt-in, the status says whether this machine can carry the buttons right now.
const NOTE_NEVER = "never for held, flagged, over-contract or Inbox-only drafts";
const ANSWER = html`Answered by <span class="mono">/usr/bin/mako</span>.`;
const ANSWER_UNKNOWN = html`Answered by: unknown (could not read the program).`;
function desktopLine(d) {
  if (d === "macos") return html`<div class="muted"><b>Approve from notifications: not on this Mac.</b> A notification from a script cannot carry buttons, and the only way to add them is a signed helper app, which Hangar does not ship. A notification opens the Inbox, where the draft waits.</div>`;
  if (d === "no-actions") return html`<div>${toggle("Approve from notifications", false, { a: { disabled: true } })}</div><div class="warn">Not available: your notification server (mako 1.9) has no buttons (it does not list <span class="mono">actions</span>). Notifications still open the Inbox. Hangar checks again each time.</div>`;
  if (d === "no-bus") return html`<div>${toggle("Approve from notifications", false, { a: { disabled: true } })}</div><div class="warn">Not available: no session bus (Hangar is not running inside a desktop session). Alerts reach your chats only; the Inbox decides drafts.</div>`;
  // #72 review: no button while an installed AI tool has not shown, by Verify safety's session bus line, that a run cannot reach the bus.
  if (d === "verify") return html`<div>${toggle("Approve from notifications", false, { a: { disabled: true } })}</div><div class="warn">Buttons stay off until Verify safety has passed its session bus line for Claude Code: a run that could reach the desktop session bus could press Approve. ${lnk("Verify Claude Code", "#")} first; Hangar then offers them by itself.</div><div class="muted">Available: your notification server offers buttons. Answered by <span class="mono">/usr/bin/mako</span>.</div>`;
  if (d === "on-unverified") return html`<div>${toggle("Approve from notifications", true)} <span class="muted">· <b>on</b></span></div><div class="warn">Buttons are off now: Claude Code 2.1.340 has not passed Verify safety's session bus line yet (a new version). Notifications stay plain, open ones were taken away. ${lnk("Verify Claude Code", "#")} to bring them back.</div><div class="muted">${ANSWER_UNKNOWN}</div>`;
  // #72 review: on, but nothing is offered here for a reason the owner set: said, not silent.
  if (d === "held-muted") return html`<div>${toggle("Approve from notifications", true)} <span class="muted">· <b>on</b></span></div><div class="warn">No buttons will appear: "A draft waits" is muted on this computer (Kinds…), so no notification is shown for a waiting draft.</div><div class="muted">Available: your notification server offers buttons. ${ANSWER}</div>`;
  if (d === "held-daily") return html`<div>${toggle("Approve from notifications", true)} <span class="muted">· <b>on</b></span></div><div class="warn">No buttons will appear: this computer shows alerts in a daily summary at 18:30 (Kinds…), and a summary has no buttons. Switch it to "At once" to have them.</div><div class="muted">Available: your notification server offers buttons. ${ANSWER}</div>`;
  if (d === "on-unknown") return html`<div>${toggle("Approve from notifications", true)} <span class="muted">· <b>on</b> · each button works once, for 24 hours, for exactly the text sent · ${NOTE_NEVER}</span></div><div class="muted">Available: your notification server offers buttons. ${ANSWER_UNKNOWN} Only its own answer counts; Hangar ignores a press from anything else.</div>`;
  // #72 review: notifications are off in hangar.yaml: said as a muted line, not left out.
  if (d === "config-off") return html`<div class="muted"><b>Approve from notifications: not available.</b> Desktop notifications are off (<span class="mono">notifications: false</span> in hangar.yaml), so there is nothing to put buttons on.</div>`;
  if (d === "on") return html`<div>${toggle("Approve from notifications", true)} <span class="muted">· <b>on</b> · each button works once, for 24 hours, for exactly the text sent · ${NOTE_NEVER}</span></div><div class="muted">Available: your notification server offers buttons. ${ANSWER} Only its own answer counts; Hangar ignores a press from anything else. Last press 3m ago.</div>`;
  if (d === "off") return html`<div>${toggle("Approve from notifications", false)} <span class="muted">· off. Decide a draft with buttons on the notification itself; the Inbox stays the fallback.</span></div><div class="muted">Available: your notification server offers buttons. Answered by <span class="mono">/usr/bin/mako</span>.</div>`;
  return "";
}

function channels({ failing = false, slack = true, teams = false, daily = false, chat = "", slackChat = "", desktop = "" } = {}) {
  const row = (name, status, kinds, last, actions) => card({ icon: "bell", title: name, aside: status, body: html`<div class="pad stack"><div>${kinds}</div><div class="muted">${last}</div><div class="tune-btns">${actions}</div></div>` });
  return html`<div class="grid two">
    ${row(W.card, checkPill("pass"), html`Every kind but <span class="mono">learning</span> · muted: learning`, html`On ${W.lower} only, with the full detail.${desktopLine(desktop)}`, html`${btn("Kinds…", { cls: "sm" })}${desktop === "on" ? btn("What you will see…", { cls: "sm" }) : ""}`)}
    ${slack ? row("Slack", failing ? checkPill("fail") : checkPill("pass"), html`held, run_failed, budget, disk, source, delivery, limits · <span class="mono">hooks.slack.com/…/•••••</span>`, failing ? html`<span class="bad">Last 3 sends failed: HTTP 404. Alerts wait; you were told once on ${W.lower}.</span>` : html`Last sent 4m ago.${chatLine(slackChat, "Slack", "U02…8Q")}`, html`${btn("Test", { cls: "sm" })}${btn("Kinds…", { cls: "sm" })}${chatBtn(slackChat)}${btn("Remove", { cls: "sm" })}`)
      : row("Slack", pill("not set up"), html`<span class="muted">An incoming webhook in your workspace.</span>`, "", btn("Set up…", { cls: "sm", kind: "primary" }))}
    ${teams ? row("Microsoft Teams", checkPill("pass"), html`held, run_failed, budget, disk, source, delivery, limits · <span class="mono">logic.azure.com/…/•••••</span>`, html`Last sent 1m ago. <span class="muted">Teams answers before it posts; if a test does not appear, check the workflow's run history.</span>`, html`${btn("Test", { cls: "sm" })}${btn("Kinds…", { cls: "sm" })}${btn("Remove", { cls: "sm" })}`)
      : row("Microsoft Teams", pill("not set up"), html`<span class="muted">A workflow in a channel, made from Teams' Workflows.</span>`, "", btn("Set up…", { cls: "sm", kind: "primary" }))}
    ${daily ? row("Telegram", checkPill("pass"), html`<b>Daily at 09:00</b> · budget, run_failed, limits · bot <span class="mono">•••••:AAE…</span>, chat <span class="mono">5123…</span>`, html`4 waiting for today's summary. Last summary 1d ago. <span class="muted">Held, disk and system alerts still go at once.</span>`, html`${btn("Test", { cls: "sm" })}${btn("Kinds and timing…", { cls: "sm" })}${btn("Remove", { cls: "sm" })}`)
      : row("Telegram", checkPill("pass"), html`budget, disk, held · bot <span class="mono">•••••:AAE…</span>, chat <span class="mono">5123…</span>`, html`Last sent 1d ago.${chatLine(chat, "Telegram", "5123…")}`, html`${btn("Test", { cls: "sm" })}${btn("Kinds…", { cls: "sm" })}${chatBtn(chat)}${btn("Remove", { cls: "sm" })}`)}
    ${row("Webhook", pill("not set up"), html`<span class="muted">Any https address that takes JSON (ntfy, Discord, your own).</span>`, "", btn("Set up…", { cls: "sm", kind: "primary" }))}
  </div>`;
}

function page({ os = "macos", kind = "", none = false, loading = false, failing = false, slack = true, teams = false, daily = false, chat = "", slackChat = "", desktop = "" } = {}) {
  W = desktopWords(os);
  top(["Govern", "Alerts"]);
  const { detail } = layout("canvas");
  if (loading) { detail(skelDetail(3)); return; }
  const rows = none ? [] : ROWS.filter((r) => !kind || r[1] === kind);
  detail(html`
    ${head("Alerts", ["kept 90 days", "the text sent out is Hangar's own"], `Everything Hangar tells you, and where it goes. What leaves ${W.lower} names the automation, what happened and a link back here; never a run's title, text or errors.`)}
    ${channels({ failing, slack, teams, daily, chat, slackChat, desktop })}
    ${tabs([["Everything", null, ""], ["Runs", null, "run_failed"], ["Held", null, "held"], ["Budget", null, "budget"], ["Limits", null, "limits"], ["Learning", null, "learning"]], kind, "", { hrefFor: () => "#" })}
    ${rows.length ? card({ icon: "bell", title: "History", body: tbl([["When", "nw"], "Kind", "Automation", "Sent", "To"], rows.map(([when, k, auto, text, to]) => [
      `${when} ago`, html`<span class="mono">${k}</span>`, auto ? lnk(auto, "#") : html`<span class="muted">—</span>`, text, to.map((x) => sentWord(x === "macOS" ? "macos" : x, W)).join(", "),
    ])), note: `The links in an alert open this app, so they work on ${W.lower} only.` }) : empty("No alerts yet.", "When Hangar has something to tell you, it is kept here, and sent to the channels you set up.", { icon: "bell" })}`);
}

// #31: each channel (and this Mac) takes alerts at once or in one daily summary.
function timing() {
  const body = html`<div class="stack">
    <div class="grid two">${field("When", select([["now", "At once: each alert as it happens"], ["daily", "Daily: one summary"]], "daily", { name: "when" }))}${field("Summary at", input("09:00", { name: "at", type: "time" }), { help: "Local time." })}</div>
    <div class="muted">Held, disk and system alerts always go at once. The summary counts alerts by kind and automation, in Hangar's own words, with a link here; a day with nothing sends nothing.</div>
    <div><b>Kinds to send</b></div><div class="grid two">${KINDS.map(([k, l]) => check(html`${l} <span class="muted mono">${k}</span>`, ["budget", "run_failed", "limits", "held", "disk", "system"].includes(k)))}</div></div>`;
  dialog("Kinds and timing for Telegram", body, dialogActions("Save", { icon: "check" }), { icon: "bell", wide: true });
}

// #50: urgency, quiet hours per channel and day, one digest. The class of each kind is fixed by Hangar
// (one function); the owner chooses hours, and whether critical alerts break through them.
const URGENCY = [
  ["Critical", "bad", "sent at once, even in quiet hours", "Possible prompt injection (held) · Disk space · Hangar itself · a draft whose deadline passes within the hour"],
  ["Normal", "warn", "sent at once; held in quiet hours and delivered folded into one message when they end", "A draft waits · A run failed or was blocked · Budget · An event source fails · An approved action failed · Evals failed · a deadline nearing"],
  ["Low", "info", "only in the one digest", "A soft limit keeps being passed · Knowledge waits · Suggestions and proposals"],
];
const DAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
function urgencyCard({ digest = "09:00", held = 0 } = {}) {
  return card({ icon: "bell", title: "What interrupts you", aside: html`<span class="muted">decided by Hangar, the same for every channel</span>`, body: html`<div class="pad stack">
    ${tbl(["Urgency", "What happens", "Which alerts"], URGENCY.map(([u, tone, what, which]) => [html`<span class="${tone}">${u}</span>`, what, html`<span class="muted">${which}</span>`]))}
    <div class="grid two">${field("One digest at", input(digest, { name: "digest", type: "time" }), { help: `Local time, for every channel and ${W.lower}: counts and a link, never a draft's text. Low alerts wait for it; a channel on a daily summary uses it too.` })}<div class="quiet-line"><span><b>Next digest</b> tomorrow at ${digest}</span>${held ? html`<span>${held} alerts waiting for it</span>` : ""}</div></div></div>` });
}
function quietCard({ held = 3, now = true } = {}) {
  return card({ icon: "bell", title: "Quiet hours", aside: html`<span class="muted">per channel and day, in your time zone</span>`, body: html`<div class="pad stack">
    ${tbl(["Where", "Quiet", "Critical alerts", "Held now"], [
      [W.name, html`<span class="mono">22:00 to 07:00</span>, every day`, "break through", now ? html`<span class="info">${held} held, until 07:00</span>` : "—"],
      ["Slack", html`<span class="mono">12:00 to 13:00</span>, Mon to Fri`, "break through", "—"],
      ["Telegram", html`<span class="mono">20:00 to 08:00</span>, every day`, html`<span class="warn">held too (you turned this on)</span>`, now ? html`<span class="info">2 held, until 08:00</span>` : "—"],
    ])}
    <div class="tune-btns">${btn("Edit quiet hours…", { cls: "sm" })}</div>
    <div class="quiet-line">What is held is kept (it survives a restart) and goes out as one message when the hours end, with counts and a link. A draft that waits in a chat is offered there fresh, once, when they end.</div></div>` });
}
function quietDialog({ bad = false, optout = false } = {}) {
  const body = html`<div class="stack">
    ${field("Where", select([["macos", W.name], ["slack", "Slack"], ["telegram", "Telegram"]], "telegram", { name: "target" }))}
    <div class="quiet-times">${field("Quiet from", input(bad ? "25:00" : "20:00", { name: "start", type: "time" }), { err: bad ? "A time looks like 20:00." : "" })}${field("Until", input("08:00", { name: "end", type: "time" }), { help: "The next morning when it is earlier than the start." })}</div>
    ${field("On the nights that start on", html`<div class="quiet-days">${DAYS.map((d, i) => check(d, i < 7))}</div>`)}
    <div class="quiet-opt">${check("Let critical alerts break through (recommended)", !optout, { name: "critical_through" })}${optout ? html`<div class="snz-note"><b>Off:</b> a held automation, low disk or a draft about to miss its deadline will wait for the morning here. Hangar still shows them on ${W.lower} and in the Inbox.</div>` : html`<div class="snz-note">A held automation, low disk and a draft whose deadline passes within the hour are sent at once, whatever the hour.</div>`}</div>
    <div class="muted">Read on your clock like a schedule: across a daylight-saving change the window still ends at its wall-clock time.</div></div>`;
  dialog("Quiet hours", body, dialogActions("Save", { icon: "check" }), { icon: "bell", wide: true });
}
function quietPage({ held = 3 } = {}) {
  top(["Govern", "Alerts"]);
  const { detail } = layout("canvas");
  detail(html`
    ${head("Alerts", ["kept 90 days", "the text sent out is Hangar's own"], `Everything Hangar tells you, and where it goes. What leaves ${W.lower} names the automation, what happened and a link back here; never a run's title, text or errors.`)}
    ${urgencyCard({ held: 4 })}
    ${quietCard({ held })}
    ${channels({ daily: true })}`);
}

// #76: the digest time and quiet hours, suggested from when you actually decide. `mode`: "pending" (two offers),
// "applied" (one written, with Undo), "little" (too little data), "off" (the friction log is off), "stop" (turned down
// three times: Stop suggesting), "none" (your times fit what is set).
const RQ = (kind) => ({ kind: "suggestion", recommended: "change", reason: kind === "digest" ? "on 14 of 18 days you first decided something within two hours of 08:00" : "you did nothing in Hangar then on 21 nights, and 12 notifications arrived in it",
  choices: [{ id: "change", label: "Change…", effect: kind === "digest" ? "Digest time: moves the digest from 09:00 to 08:00. A critical alert is never held for it. Undo puts 09:00 back." : "Quiet hours for Slack: 21:30 to 08:00 every night. A critical alert still comes through at once. Undo puts quiet hours back to off.", widens: false },
    { id: "keep", label: "Keep as is", effect: "Changes nothing and is not suggested again.", widens: false }] });
const REASON_NOTE = html`Only your own times count, from the friction log on this computer: your draft decisions and what you click or type in the app, never anything a run, an event or an automation writes. A suggestion is written only when you click Change, after showing the exact line, and Undo puts back exactly what was there. <b>It never delays a critical alert:</b> a critical alert goes at once whatever the digest time, and a quiet window Hangar writes lets critical alerts through. Times are your local time, read like a schedule.`;
function rhythmCard(mode = "pending") {
  const digest = [pill("suggested", "info"), html`${lnk("Move the digest to 08:00", "#")}<div class="sub2">on 14 of 18 days you first decided something between 08:00 and 10:00 · it is at 09:00 now · 2h ago</div>${diff([["-", "digest_at: 09:00"], ["+", "digest_at: 08:00"]])}${questionBlock(RQ("digest"), null, { compact: true })}`, ""];
  const quiet = [pill("suggested", "info"), html`${lnk("Quiet hours for Slack: 21:30 to 08:00 every night", "#")}<div class="sub2">you did nothing in Hangar between 21:30 and 08:00 on any of the 21 nights it was looked at, and 12 notifications to Slack arrived then · 2h ago</div>${diff([["-", "slack_quiet: off"], ["+", "slack_quiet: 21:30 to 08:00 every night"]])}<div class="sub2">${pill("note", "info")} Critical alerts still come through at once.</div>${questionBlock(RQ("quiet"), null, { compact: true })}`, ""];
  const applied = [pill("applied", "ok"), html`Digest at 08:00<div class="sub2">was 09:00 · applied 2h ago · next digest tomorrow at 08:00</div>`, btn("Undo", { cls: "sm", icon: "refresh" })];
  let body;
  if (mode === "off") body = html`<div class="pad">${alert("Suggestions from your own times are off.", html`Hangar learns this from your own times in the friction log, and the friction log is off (<span class="mono">friction_log: false</span> in hangar.yaml). Nothing is suggested, and nothing already written changes. ${lnk("Turn the friction log on in Settings", "#")}.`, "warn")}</div>`;
  else if (mode === "little") body = html`<div class="pad">${alert("Not enough decisions yet for a digest time.", "The digest time needs 8 days on which you decided a draft (you have 5).", "info")}</div><div class="pad">${alert("Not enough use yet for quiet hours.", "Quiet hours need 14 days of use and 30 things you did (you have 9 days and 21).", "info")}</div>`;
  else if (mode === "none") body = html`<div class="pad"><div class="empty-line">Your times fit what is set. Nothing to suggest. Hangar looks again when you open this page, and every 15 minutes while it runs.</div></div>`;
  else if (mode === "stop") body = html`<div class="pad">${alert("You turned down the last three digest times.", "Hangar can stop suggesting a digest time; the quiet hours suggestions stay.", "info", html`${btn("Keep suggesting", { cls: "sm" })}${btn("Stop suggesting digest times…", { cls: "sm", kind: "primary", icon: "x" })}`)}</div>`;
  else body = tbl(["Status", "Setting", ""], mode === "applied" ? [applied] : [digest, quiet]);
  return card({ icon: "sparkle", title: "From your own times", aside: html`<span class="muted">suggested, never applied without you</span>`, id: "rhythm-card", body, note: REASON_NOTE });
}
function rhythmPage(mode = "pending", { history = false } = {}) {
  top(["Govern", "Alerts"]);
  const { detail } = layout("canvas");
  detail(html`
    ${head("Alerts", ["kept 90 days", "the text sent out is Hangar's own"], `Everything Hangar tells you, and where it goes. What leaves ${W.lower} names the automation, what happened and a link back here; never a run's title, text or errors.`)}
    ${urgencyCard({ digest: mode === "applied" ? "08:00" : "09:00", held: 0 })}
    ${rhythmCard(mode)}
    ${history ? card({ icon: "clock", title: "History", aside: html`<span class="muted">changes made through Hangar to the alert settings</span>`, body: tbl(["By", "Change", "Since"], [[pill("you"), html`Digest time: 09:00 → 08:00<div class="sub2">2h ago · from ${lnk("a suggestion", "#")} · <span class="mono">state/alerts.json</span></div>`, html`<span class="muted">not measured</span>`]]) }) : ""}
    ${quietCard({ held: 0, now: false })}`);
}

// T03-F006: a secret is typed into a masked field (password-style, autocomplete off) with its own Show / Hide toggle.
// `shown` draws the field revealed, as it looks after Show is pressed. An id (owner, channel) stays a plain input.
function secret(value, { name = "", ph = "", shown = false } = {}) {
  return html`<div class="input mono secret"><input type="${shown ? "text" : "password"}" name="${name}" placeholder="${ph}" value="${value}" autocomplete="off" spellcheck="false" aria-label="${name}"><button type="button" class="secret-toggle" aria-pressed="${shown ? "true" : "false"}">${shown ? "Hide" : "Show"}</button></div>`;
}

function setup(kind = "slack", { shown = false } = {}) {
  if (kind === "telegram") {
    const body = html`<div class="stack">${field("Bot token", secret("7301234567:AAExampleExampleExampleExample0123", { name: "token", ph: "123456:ABC…", shown }), { help: "From @BotFather. Kept in Hangar's private state and shown masked from now on." })}${field("Chat id", input("5123456789", { name: "chat", ph: "-100123456 or @channel" }))}
      <div><b>Kinds to send</b></div><div class="grid two">${KINDS.map(([k, l]) => check(html`${l} <span class="muted mono">${k}</span>`, k !== "learning"))}</div>
      ${alert("What Telegram will see.", "Only Hangar's own words: the automation's id, what happened, and a link to this app. A held alert tells the chat that an automation was flagged.", "info")}</div>`;
    dialog("Send alerts to Telegram", body, dialogActions("Save and send a test", { icon: "check" }), { icon: "bell", wide: true });
    return;
  }
  if (kind === "teams") {
    const body = html`<div class="stack">${field("Workflow URL", secret("https://example.logic.azure.com:443/workflows/0a1b2c3d4e5f/triggers/manual/paths/invoke?sig=Zx81", { name: "url", ph: "https://….logic.azure.com:443/workflows/…", shown }), { help: "In a Teams channel: Workflows → “Post to a channel when a webhook request is received”, then copy its URL. Kept in Hangar's private state and shown masked from now on." })}
      <div><b>Kinds to send</b></div><div class="grid two">${KINDS.map(([k, l]) => check(html`${l} <span class="muted mono">${k}</span>`, k !== "learning"))}</div>
      ${alert("What Teams will see.", "A card with Hangar's own words: what happened, the automation's id, and a link to this app. A held alert tells the channel that an automation was flagged.", "info")}
      <div class="muted">Teams answers before it posts. If the test does not appear in the channel, check the workflow's run history in Teams.</div></div>`;
    dialog("Send alerts to Microsoft Teams", body, dialogActions("Save and send a test", { icon: "check" }), { icon: "bell", wide: true });
    return;
  }
  const body = kind === "slack"
    ? html`<div class="stack">${field("Incoming webhook URL", secret("https://hooks.slack.com/services/T0EXAMPLE/B0EXAMPLE/abcdEXAMPLEtoken", { name: "url", ph: "https://hooks.slack.com/services/…", shown }), { help: "Kept in Hangar's private state, never in a definition, and shown masked from now on." })}
      <div><b>Kinds to send</b></div><div class="grid two">${KINDS.map(([k, l]) => check(html`${l} <span class="muted mono">${k}</span>`, ["held", "run_failed", "budget", "disk", "source", "delivery", "limits"].includes(k)))}</div>
      ${alert("What Slack will see.", "Only Hangar's own words: the automation's id, what happened, and a link to this app. A held alert tells the channel that an automation was flagged.", "info")}</div>`
    : html`<div class="stack">${field("Address", secret("https://ntfy.example.org/alerts-4f9c2a", { name: "url", ph: "https://ntfy.sh/your-topic", shown }), { help: "The address can carry a secret (a topic name or a key), so it is shown masked." })}<div class="muted">https on port 443, a host name (no IP address), no user or password in it. Hangar posts JSON: kind, severity, automation, text, link, time.</div>
      ${alert("A webhook is a third party.", "Whoever runs that address sees every alert you route to it.", "warn")}</div>`;
  dialog(kind === "slack" ? "Send alerts to Slack" : "Send alerts to a webhook", body, dialogActions("Save and send a test", { icon: "check" }), { icon: "bell", wide: true });
}

// #43: what the chat shows, so the owner knows exactly what a press decides.
const PREVIEW = html`<div class="mono ev-diff"><div>Hangar: approval needed</div><div>issue-triage proposes: Reply on the dev list</div><div>Replies to: [DISCUSS] Deprecate the legacy plugin API from author@example.org</div><div>To: dev@lists.example.org</div><div>Subject: Re: [DISCUSS] Deprecate the legacy plugin API</div><div>&nbsp;</div><div>--- Draft text ---</div><div>┃ Thanks for writing this up. I'm in favour of deprecating the legacy plugin compatibility layer in 3.3 …</div><div>--- Draft text ends ---</div><div>&nbsp;</div><div>Why (the automation's own words): you asked to weigh in on deprecations in your areas.</div><div>&nbsp;</div><div>[ Approve ]  [ Reject ]  [ Open in Hangar ]</div></div>`;
const NEVER = html`<div class="muted"><b>Never offered in chat:</b> drafts from a held automation or a case flagged for possible injection, drafts over their action's contract, actions marked <span class="mono">never_remote: true</span> in <span class="mono">actions.yaml</span>, and actions that use a connector's <span class="mono">destructive</span> tools. They wait in the Inbox. A draft that changes after it was shown is refused when you press.</div>`;

function interactive(kind = "telegram", { bad = false, testing = false, badChannel = false, shown = "" } = {}) {
  const tg = kind === "telegram";
  const body = html`<div class="stack">
    ${field(tg ? "Your Telegram user id" : "Your Slack member id", input(bad ? "@pawan" : tg ? "5123456789" : "U02ABCD8Q", { name: "owner" }), { help: tg ? "The number from @userinfobot, not your @name. Only presses from this account count; anyone else is refused and recorded." : "In Slack: your profile → ⋮ → Copy member ID. Only presses from this account count; anyone else is refused and recorded." })}
    ${bad ? alert("That is not a Telegram user id.", "It is a number, like 5123456789. A @name can be taken over by someone else, so Hangar does not accept one.", "bad") : ""}
    ${tg ? html`<div class="muted">Hangar asks Telegram for updates (long polling) with the bot you already set up: no public address, nothing listens on ${W.lower} but the app. Use a chat with only you in it.</div>` : html`${field("Bot token", secret("xoxb-example-not-a-real-token", { name: "bot_token", ph: "xoxb-…", shown: shown === "bot" }), { help: "Posts the message and updates it (chat:write). Kept in Hangar's private state, shown masked." })}${field("App-level token", secret("xapp-example-not-a-real-token", { name: "app_token", ph: "xapp-…", shown: shown === "app" }), { help: "Opens Socket Mode (connections:write), an outbound WebSocket. Kept in Hangar's private state, shown masked." })}${field("Channel id", input(badChannel ? "C02ABCD8Q" : "D02ABCD8Q", { name: "channel" }), { help: "Where offers are posted. It must be a direct message with the Hangar app: an id starting with D." })}`}
    ${badChannel ? alert("That is not a direct message.", "Decisions from Slack work only in a direct message with the app (an id starting with D).", "bad") : ""}
    <div><b>What you will see in ${tg ? "Telegram" : "Slack"}</b></div>${PREVIEW}
    <div class="muted">Each button works once, for 24 hours, for exactly the text shown. Approve goes through the same gate as the Inbox: if the draft changed, was decided elsewhere or the button was used, Hangar refuses and says so. An approval waits out the same undo window; Undo is in the Inbox.</div>
    ${NEVER}
    ${testing ? alert("A test offer was sent.", `Press Approve in ${tg ? "Telegram" : "Slack"}: nothing is decided. Hangar checks the press reaches it from your account and edits the message to say so.`, "ok") : ""}</div>`;
  dialog(`Approve from ${tg ? "Telegram" : "Slack"}`, body, dialogActions("Save and send a test offer", { icon: "check" }), { icon: "bell", wide: true });
}

// #72: what the notification shows, so the owner knows exactly what a button decides. It carries the whole draft text
// (the chat message's text, with its limit): only when all of it fits is Approve there; otherwise Reject and Open only.
// #72 review: Approve only for a body a banner can show whole (at most 400 characters and 8 lines); the text is sent in full,
// but a server may still show less, and the Inbox shows all.
const NOTE_HEAD = html`<div>Hangar: approval needed</div><div>issue-triage proposes: Reply on the dev list</div><div>To: dev@lists.example.org</div><div>Subject: Re: [DISCUSS] Deprecate the legacy plugin API</div><div>&nbsp;</div><div>--- Draft text ---</div>`;
function desktopPreview({ long = false } = {}) {
  const text = long
    ? html`<div>┃ Thanks for writing this up. I'm in favour of the direction, but I have three concerns about the migration path…</div><div>&nbsp;</div><div>Too long to approve here: open it in Hangar.</div>`
    : html`<div>┃ Thanks for writing this up. I'm in favour of the direction.</div><div>┃ Could the deprecation warning name the replacement?</div><div>--- Draft text ends ---</div>`;
  const buttons = long ? html`${btn("Reject", { cls: "sm" })}${btn("Open", { cls: "sm" })}` : html`${btn("Approve", { cls: "sm", kind: "primary" })}${btn("Reject", { cls: "sm" })}${btn("Open", { cls: "sm" })}`;
  const body = html`<div class="stack">
    <div><b>What you will see on ${W.lower}</b></div>
    <div class="mono ev-diff">${NOTE_HEAD}${text}</div>
    <div class="tune-btns">${buttons}</div>
    ${long ? alert("This draft is too long to read in a notification.", "Approve is only offered where a banner can show it whole: a text of at most 400 characters and 8 lines, and a notification (its header, Replies-to line, recipients, subject and why included, so a reply with a long why can lose Approve with a short text) of at most 900 characters and 20 lines. Reject and Open are. Open goes to the Inbox, which shows all of it.", "warn") : ""}
    <div class="muted">Each button works once, for 24 hours, for exactly the text sent. The text goes in full to the notification server; a server may still show less, and the Inbox shows all. Approve goes through the same gate as the Inbox: if the draft changed, was decided elsewhere or the button was used, Hangar refuses and says why in a notification. An approval waits out the same undo window; Undo is in the Inbox.</div>
    ${alert("The draft's text shows on your screen.", "It is on the notification, and in your notification centre until you clear it. Turn this on only where that is fine.", "info")}
    <div class="muted"><b>Never offered here:</b> drafts from a held automation or a case flagged for possible injection, drafts over their action's contract, actions marked <span class="mono">never_remote: true</span>, actions that use a connector's <span class="mono">destructive</span> tools, and anything during quiet hours or while snoozed. Only the notification server's own answer for a notification Hangar sent counts.</div></div>`;
  dialog("Approve from notifications", body, html`${btn("Close", { kind: "quiet" })}`, { icon: "bell", wide: true });
}

// #79: the weekly recap's day and channel, and the message a channel gets. `r` is what GET /recap says.
const RECAP_THIS = { from_when: "Mon 14 Dec", to_when: "Sun 20 Dec", figures: { runs: 143, sent_by_you: 21, sent_on_own: 31, closed: 6, spend_usd: 18.4, owner_secs: 5160 }, owner_words: "1 hour 26 minutes" };
const RECAP_MSG = "Hangar's weekly recap: 143 runs, 21 drafts sent by you, 31 drafts sent on their own, 6 cases closed. A change that could need you less is suggested. Open: http://127.0.0.1:7878/#/today";
const RECAP_SET = (o = {}) => ({ on: true, day: "monday", channel: "slack", channel_name: "Slack", channel_ready: true, send_time: "09:00", send_time_from: "the digest time", next_send: "Mon 28 Dec 09:00", message: RECAP_MSG, message_title: "Hangar: your weekly recap", this_week: RECAP_THIS, last_week: null, first_week: false, owner_time_note: null, next: { suggestion: { id: "s-0194" } }, others: 0, ...o });
const RECAP_TARGETS = [["macos", "This Mac"], ["slack", "Slack"], ["telegram", "Telegram"]];
/** The page as the real one orders it: what interrupts you, the recap, quiet hours, then the channels. */
function recapPage(r, { fallback = false } = {}) {
  top(["Govern", "Alerts"]);
  const { detail } = layout("canvas");
  detail(html`
    ${head("Alerts", ["kept 90 days", "the text sent out is Hangar's own"], `Everything Hangar tells you, and where it goes. What leaves ${W.lower} names the automation, what happened and a link back here; never a run's title, text or errors.`)}
    ${urgencyCard({ held: 4 })}
    ${fallback ? recapFallback(RECAP_TARGETS) : recapSettings(r, RECAP_TARGETS)}
    ${quietCard({ held: 3 })}
    ${channels({ daily: true })}`);
}

view("alerts", {
  label: "Alerts", icon: "bell", summary: "Every alert Hangar raised, and the channels it goes to.", shape: "canvas",
  states: {
    urgency: { label: "What interrupts you: critical, normal, low; one digest (#50)", covers: ["PUT /alerts/digest", "one urgency function", "digest at, counts and links only"], render: () => { top(["Govern", "Alerts"]); const { detail } = layout("canvas"); detail(html`${head("Alerts", ["kept 90 days"], "Everything Hangar tells you, and where it goes.")}${urgencyCard()}${channels()}`); } },
    quiet: { label: "Quiet hours per channel and day, with what is held now (#50)", covers: ["GET /alerts/settings quiet", "quiet_waiting", "held survives a restart"], render: () => quietPage() },
    "quiet-edit": { label: "Edit quiet hours: window, days, critical break-through (#50)", covers: ["PUT /alerts/quiet/:target", "wall clock, DST as schedules"], render: () => { quietPage(); quietDialog(); } },
    "quiet-optout": { label: "Critical alerts held too: an explicit opt-out per channel (#50)", covers: ["critical_through: false", "says what waits"], render: () => { quietPage(); quietDialog({ optout: true }); } },
    "quiet-invalid": { label: "Quiet hours refused: not a time (#50)", covers: ["422 from PUT /alerts/quiet/:target"], render: () => { quietPage(); quietDialog({ bad: true }); toasts([["Not saved: quiet hours look like 22:00 to 07:00 (24-hour, local), and start and end differ", "bad"]]); } },
    "quiet-empty": { label: "Quiet hours with nothing held (#50)", covers: ["held now: none"], render: () => quietPage({ held: 0 }) },
    rhythm: { label: "The digest time and quiet hours, suggested from when you decide: the lines, the reasons (#76)", covers: ["GET /suggestions", "alerts.digest and alerts.quiet.<target>", "evidence from your own times only", "critical alerts never held"], render: () => rhythmPage("pending") },
    "rhythm-applied": { label: "A digest time written, with Undo and its History row (#76)", covers: ["definition.tuned", "exact Undo", "GET /alerts/history"], render: () => { rhythmPage("applied", { history: true }); toasts([["Digest moved to 08:00 · saved to state/alerts.json", "ok"]]); } },
    "rhythm-little": { label: "Too little of your own times: nothing is suggested, and the page says how much is missing (#76)", covers: ["GET /alerts/rhythm", "have vs need"], render: () => rhythmPage("little") },
    "rhythm-off": { label: "The friction log is off: nothing is suggested, and the page says why (#76)", covers: ["log_on: false", "no evidence, no suggestion"], render: () => rhythmPage("off") },
    "rhythm-stop": { label: "Three digest times turned down: Stop suggesting (#76)", covers: ["alerts.digest in the Stop streak", "analyse: skip in hangar.yaml"], render: () => rhythmPage("stop") },
    "rhythm-none": { label: "Your times fit what is set: nothing to suggest (#76)", covers: ["status: nothing to offer"], render: () => rhythmPage("none") },
    "recap-off": { label: "The weekly recap is off until you pick a day (#79)", covers: ["PUT /alerts/recap", "off by default", "channel is disabled until a day is picked"], render: () => recapPage(RECAP_SET({ on: false, day: null, channel: null, channel_name: null, next_send: null, message: null, this_week: null, next: null })) },
    "recap-settings": { label: "A day and a channel picked: the example message, counts and a link only (#79)", covers: ["PUT /alerts/recap", "never a title, a name or a draft's text", "after quiet hours and away mode", "the first message is next Monday, never at once", "which time it goes at, and whose it is"], render: () => recapPage(RECAP_SET()) },
    "recap-settings-mac": { label: "To this Mac: the same words in a notification, with its title (#79)", covers: ["target macos", "this Mac's own quiet hours and its mute"], render: () => recapPage(RECAP_SET({ channel: "macos", channel_name: "This Mac" })) },
    "recap-settings-gone": { label: "The picked channel is no longer set up: kept as a disabled choice, with a warning (#79)", covers: ["channel_ready: false", "changing the day never clears it silently"], render: () => recapPage(RECAP_SET({ channel: "teams", channel_name: "Teams", channel_ready: false, next_send: null })) },
    "recap-settings-own-time": { label: "No digest set: it goes at the channel's own daily time, and says whose time that is (#79)", covers: ["send_time_from: the target's daily summary time"], render: () => recapPage(RECAP_SET({ send_time: "07:30", send_time_from: "Slack's daily summary time", next_send: "Mon 28 Dec 07:30" })) },
    "recap-unreadable": { label: "The recap could not be read: a day and channel to pick, and Off is still there (#79)", covers: ["GET /recap failed", "the page is not lost"], render: () => recapPage(null, { fallback: true }) },
    default: { label: "History and channels", covers: ["GET /alerts", "typed alerts", "per-channel status"], render: () => page() },
    "filter-held": { label: "Filtered by kind", covers: ["?kind=held"], render: () => page({ kind: "held" }) },
    "setup-slack": { label: "Set up Slack: the webhook, its kinds, what it will see", covers: ["POST /alerts/channels/slack", "secret masked", "learning off by default"], render: () => { page({ slack: false }); setup("slack"); } },
    "setup-slack-reveal": { label: "Set up Slack: the webhook URL revealed with Show; the other fields unchanged", covers: ["Show / Hide per field", "type password by default", "autocomplete off"], render: () => { page({ slack: false }); setup("slack", { shown: true }); } },
    "setup-telegram": { label: "Set up Telegram: the bot token pasted, masked, with a Show toggle", covers: ["POST /alerts/channels/telegram", "bot token masked", "chat id stays plain"], render: () => { page(); setup("telegram"); } },
    "setup-telegram-reveal": { label: "Set up Telegram: the bot token revealed", covers: ["Show / Hide per field"], render: () => { page(); setup("telegram", { shown: true }); } },
    "setup-webhook": { label: "Set up a webhook: a third party", covers: ["public_url rules"], render: () => { page(); setup("webhook"); } },
    "setup-teams": { label: "Set up Teams: a workflow URL (#27)", covers: ["PUT /alerts/channels/teams", "workflow hosts only", "202 is not proof it posted"], render: () => { page(); setup("teams"); } },
    "teams-set-up": { label: "Teams set up and tested (#27)", covers: ["masked workflow URL", "the 202 note"], render: () => { page({ teams: true }); toasts([["Saved · Teams accepted the test; it should appear in the channel shortly", "ok"]]); } },
    failing: { label: "A channel failing: told once, alerts wait", covers: ["status code only", "retries"], render: () => page({ failing: true }) },
    daily: { label: "A channel on a daily summary (#31)", covers: ["when: daily 09:00", "N waiting", "critical kinds at once"], render: () => page({ daily: true }) },
    "kinds-timing": { label: "Kinds and timing: at once or a daily summary (#31)", covers: ["PUT /alerts/channels/:ch {when}", "local time"], render: () => { page({ daily: true }); timing(); } },
    "chat-off": { label: "Telegram set up; approving from chat is off (#43)", covers: ["interactive: off by default", "Approve from chat…"], render: () => page({ chat: "off" }) },
    "chat-on": { label: "Approving from Telegram is on (#43)", covers: ["owner id", "listening, outbound only", "last press", "Send a test offer"], render: () => page({ chat: "on" }) },
    "chat-on-slack": { label: "Approving from Slack is on, Telegram off (#43)", covers: ["Socket Mode", "owner member id"], render: () => page({ slackChat: "on" }) },
    "chat-setup-telegram": { label: "Approve from Telegram: the owner id, what you will see, what is never offered (#43)", covers: ["PUT /alerts/channels/telegram/interactive", "owner id", "preview", "never_remote and destructive"], render: () => { page({ chat: "off" }); interactive("telegram"); } },
    "slack-dm-only": { label: "Slack channel id: a direct message with the app only (an id starting with D); a C id is refused", covers: ["PUT /alerts/channels/slack/interactive 422", "D ids only", "help text says must, not best"], render: () => { page({ slackChat: "off" }); interactive("slack", { badChannel: true }); } },
    "chat-setup-slack-reveal": { label: "Approve from Slack: the bot token revealed, the app-level token still masked", covers: ["Show / Hide per field, each on its own", "owner and channel id stay plain"], render: () => { page({ slackChat: "off" }); interactive("slack", { shown: "bot" }); } },
    "chat-setup-slack": { label: "Approve from Slack: bot token, app token, channel, owner (#43)", covers: ["Socket Mode", "tokens masked afterwards", "owner member id"], render: () => { page({ slackChat: "off" }); interactive("slack"); } },
    "chat-bad-owner": { label: "A @name is not an owner id: refused with why (#43)", covers: ["422 from PUT /alerts/channels/telegram/interactive", "numeric ids only"], render: () => { page({ chat: "off" }); toasts([["Not saved: a Telegram user id is a number, like 5123456789 (from @userinfobot), not a @name", "bad"]]); } },
    "chat-test": { label: "A test offer sent: nothing is decided (#43)", covers: ["POST /alerts/channels/:ch/interactive/test", "audited", "the press is checked against the owner id"], render: () => { page({ chat: "on" }); interactive("telegram", { testing: true }); } },
    "chat-tested": { label: "The test press came back from the right account (#43)", covers: ["alert.remote.test"], render: () => { page({ chat: "on" }); toasts([["Test offer reached Telegram and the press came back from you · nothing was decided", "ok"]]); } },
    "chat-paused": { label: "Slack's socket cannot open: buttons paused, the Inbox works (#43)", covers: ["backoff", "nothing decided by a timeout", "listener status"], render: () => page({ slackChat: "paused" }) },
    "desktop-decide-off": { label: "Linux, buttons available, Approve from notifications off (#72)", covers: ["PUT /alerts/macos/decide", "opt-in switch", "status: available"], render: () => page({ os: "linux", desktop: "off" }) },
    "desktop-decide-on": { label: "Linux, Approve from notifications on (#72)", covers: ["macos_decide", "only the notification server counts", "last press"], render: () => page({ os: "linux", desktop: "on" }) },
    "desktop-decide-verify": { label: "Linux, an installed tool has not passed the session bus line: switch unavailable, says which tool (#72)", covers: ["verify_first", "no Approve token without it", "Verify safety's session bus line"], render: () => page({ os: "linux", desktop: "verify" }) },
    "desktop-decide-on-unverified": { label: "Linux, on, but a new tool version has not passed the line: buttons off, open ones taken away (#72)", covers: ["desktop_upkeep", "plain notification instead"], render: () => page({ os: "linux", desktop: "on-unverified" }) },
    "desktop-decide-on-unknown": { label: "Linux, on, the answering program could not be read: says unknown (#72)", covers: ["answered_by: null", "never silent"], render: () => page({ os: "linux", desktop: "on-unknown" }) },
    "desktop-decide-held-muted": { label: "Linux, on, but approvals are muted on the desktop: says no button will appear (#72)", covers: ["held_back", "macos_muted"], render: () => page({ os: "linux", desktop: "held-muted" }) },
    "desktop-decide-held-daily": { label: "Linux, on, but the desktop is on a daily summary: says no button will appear (#72)", covers: ["held_back", "macos_when daily"], render: () => page({ os: "linux", desktop: "held-daily" }) },
    "desktop-decide-config-off": { label: "notifications: false in hangar.yaml: the card says there is nothing to put buttons on (#72)", covers: ["state off", "muted line"], render: () => page({ os: "linux", desktop: "config-off" }) },
    "desktop-decide-no-actions": { label: "Linux, the server has no actions: switch unavailable, says why (#72)", covers: ["GetCapabilities without actions", "plain notification as today"], render: () => page({ os: "linux", desktop: "no-actions" }) },
    "desktop-decide-no-bus": { label: "Linux without a session bus: switch unavailable, says why (#72)", covers: ["DesktopStatus unavailable"], render: () => page({ os: "linux", desktop: "no-bus" }) },
    "desktop-decide-macos": { label: "macOS keeps a notification that opens the Inbox, and says why (#72)", covers: ["osascript cannot add buttons", "no signed helper app"], render: () => page({ os: "macos", desktop: "macos" }) },
    "desktop-decide-preview": { label: "What the notification shows: the whole text, Approve, Reject, Open (#72)", covers: ["text and limit as the chat shows it", "never-offered list", "privacy note"], render: () => { page({ os: "linux", desktop: "on" }); desktopPreview(); } },
    "desktop-decide-long": { label: "A long draft: Reject and Open only, never Approve (#72)", covers: ["text does not fit: no Approve"], render: () => { page({ os: "linux", desktop: "on" }); desktopPreview({ long: true }); } },
    "desktop-decide-refused": { label: "A press refused: a notification says why (#72)", covers: ["changed or decided draft refused with a reason"], render: () => { page({ os: "linux", desktop: "on" }); toasts([["Not decided: this draft changed after it was shown. Nothing was sent; open it in Hangar.", "bad"]]); } },
    tested: { label: "Test sent", covers: ["alert.channel.test"], render: () => { page(); toasts([["Test sent to Slack", "ok"]]); } },
    "linux-desktop": { label: "On Linux: the desktop target is 'This computer', its card 'Desktop notifications' (#51)", covers: ["GET /meta os", "stored key stays macos", "words only"], render: () => page({ os: "linux" }) },
    "linux-quiet": { label: "On Linux: quiet hours name 'This computer' (#51)", covers: ["quiet table row", "Where option"], render: () => { W = desktopWords("linux"); quietPage(); } },
    empty: { label: "No alerts yet", render: () => page({ none: true }) },
    loading: { label: "Loading", render: () => page({ loading: true }) },
  },
});
