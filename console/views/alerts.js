// #26: Alerts. Every notification is one typed alert, kept here; channels
// (macOS, Slack, Microsoft Teams, Telegram, a webhook) get the kinds the owner routes to them.
// What leaves the Mac is only Hangar's own words: the automation's id, the
// kind, numbers and a link back to this app.
import { view, layout, top, html, head, card, tbl, tabs, empty, lnk, btn, pill, alert, field, input, check, select, dialog, dialogActions, toasts, skelDetail, checkPill } from "../mock.js";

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

function channels({ failing = false, slack = true, teams = false, daily = false, chat = "", slackChat = "" } = {}) {
  const row = (name, status, kinds, last, actions) => card({ icon: "bell", title: name, aside: status, body: html`<div class="pad stack"><div>${kinds}</div><div class="muted">${last}</div><div class="tune-btns">${actions}</div></div>` });
  return html`<div class="grid two">
    ${row("macOS notifications", checkPill("pass"), html`Every kind but <span class="mono">learning</span> · muted: learning`, "On this Mac only, with the full detail.", btn("Kinds…", { cls: "sm" }))}
    ${slack ? row("Slack", failing ? checkPill("fail") : checkPill("pass"), html`held, run_failed, budget, disk, source, delivery, limits · <span class="mono">hooks.slack.com/…/•••••</span>`, failing ? html`<span class="bad">Last 3 sends failed: HTTP 404. Alerts wait; you were told once on this Mac.</span>` : html`Last sent 4m ago.${chatLine(slackChat, "Slack", "U02…8Q")}`, html`${btn("Test", { cls: "sm" })}${btn("Kinds…", { cls: "sm" })}${chatBtn(slackChat)}${btn("Remove", { cls: "sm" })}`)
      : row("Slack", pill("not set up"), html`<span class="muted">An incoming webhook in your workspace.</span>`, "", btn("Set up…", { cls: "sm", kind: "primary" }))}
    ${teams ? row("Microsoft Teams", checkPill("pass"), html`held, run_failed, budget, disk, source, delivery, limits · <span class="mono">logic.azure.com/…/•••••</span>`, html`Last sent 1m ago. <span class="muted">Teams answers before it posts; if a test does not appear, check the workflow's run history.</span>`, html`${btn("Test", { cls: "sm" })}${btn("Kinds…", { cls: "sm" })}${btn("Remove", { cls: "sm" })}`)
      : row("Microsoft Teams", pill("not set up"), html`<span class="muted">A workflow in a channel, made from Teams' Workflows.</span>`, "", btn("Set up…", { cls: "sm", kind: "primary" }))}
    ${daily ? row("Telegram", checkPill("pass"), html`<b>Daily at 09:00</b> · budget, run_failed, limits · bot <span class="mono">•••••:AAE…</span>, chat <span class="mono">5123…</span>`, html`4 waiting for today's summary. Last summary 1d ago. <span class="muted">Held, disk and system alerts still go at once.</span>`, html`${btn("Test", { cls: "sm" })}${btn("Kinds and timing…", { cls: "sm" })}${btn("Remove", { cls: "sm" })}`)
      : row("Telegram", checkPill("pass"), html`budget, disk, held · bot <span class="mono">•••••:AAE…</span>, chat <span class="mono">5123…</span>`, html`Last sent 1d ago.${chatLine(chat, "Telegram", "5123…")}`, html`${btn("Test", { cls: "sm" })}${btn("Kinds…", { cls: "sm" })}${chatBtn(chat)}${btn("Remove", { cls: "sm" })}`)}
    ${row("Webhook", pill("not set up"), html`<span class="muted">Any https address that takes JSON (ntfy, Discord, your own).</span>`, "", btn("Set up…", { cls: "sm", kind: "primary" }))}
  </div>`;
}

function page({ kind = "", none = false, loading = false, failing = false, slack = true, teams = false, daily = false, chat = "", slackChat = "" } = {}) {
  top(["Govern", "Alerts"]);
  const { detail } = layout("canvas");
  if (loading) { detail(skelDetail(3)); return; }
  const rows = none ? [] : ROWS.filter((r) => !kind || r[1] === kind);
  detail(html`
    ${head("Alerts", ["kept 90 days", "the text sent out is Hangar's own"], "Everything Hangar tells you, and where it goes. What leaves this Mac names the automation, what happened and a link back here; never a run's title, text or errors.")}
    ${channels({ failing, slack, teams, daily, chat, slackChat })}
    ${tabs([["Everything", null, ""], ["Runs", null, "run_failed"], ["Held", null, "held"], ["Budget", null, "budget"], ["Limits", null, "limits"], ["Learning", null, "learning"]], kind, "", { hrefFor: () => "#" })}
    ${rows.length ? card({ icon: "bell", title: "History", body: tbl([["When", "nw"], "Kind", "Automation", "Sent", "To"], rows.map(([when, k, auto, text, to]) => [
      `${when} ago`, html`<span class="mono">${k}</span>`, auto ? lnk(auto, "#") : html`<span class="muted">—</span>`, text, to.join(", "),
    ])), note: "The links in an alert open this app, so they work on this Mac only." }) : empty("No alerts yet.", "When Hangar has something to tell you, it is kept here, and sent to the channels you set up.", { icon: "bell" })}`);
}

// #31: each channel (and this Mac) takes alerts at once or in one daily summary.
function timing() {
  const body = html`<div class="stack">
    <div class="grid two">${field("When", select([["now", "At once: each alert as it happens"], ["daily", "Daily: one summary"]], "daily", { name: "when" }))}${field("Summary at", input("09:00", { name: "at", type: "time" }), { help: "Local time." })}</div>
    <div class="muted">Held, disk and system alerts always go at once. The summary counts alerts by kind and automation, in Hangar's own words, with a link here; a day with nothing sends nothing.</div>
    <div><b>Kinds to send</b></div><div class="grid two">${KINDS.map(([k, l]) => check(html`${l} <span class="muted mono">${k}</span>`, ["budget", "run_failed", "limits", "held", "disk", "system"].includes(k)))}</div></div>`;
  dialog("Kinds and timing for Telegram", body, dialogActions("Save", { icon: "check" }), { icon: "bell", wide: true });
}

function setup(kind = "slack") {
  if (kind === "teams") {
    const body = html`<div class="stack">${field("Workflow URL", input("", { ph: "https://….logic.azure.com:443/workflows/…" }), { help: "In a Teams channel: Workflows → “Post to a channel when a webhook request is received”, then copy its URL. Kept in Hangar's private state and shown masked from now on." })}
      <div><b>Kinds to send</b></div><div class="grid two">${KINDS.map(([k, l]) => check(html`${l} <span class="muted mono">${k}</span>`, k !== "learning"))}</div>
      ${alert("What Teams will see.", "A card with Hangar's own words: what happened, the automation's id, and a link to this app. A held alert tells the channel that an automation was flagged.", "info")}
      <div class="muted">Teams answers before it posts. If the test does not appear in the channel, check the workflow's run history in Teams.</div></div>`;
    dialog("Send alerts to Microsoft Teams", body, dialogActions("Save and send a test", { icon: "check" }), { icon: "bell", wide: true });
    return;
  }
  const body = kind === "slack"
    ? html`<div class="stack">${field("Incoming webhook URL", input("", { ph: "https://hooks.slack.com/services/…" }), { help: "Kept in Hangar's private state, never in a definition, and shown masked from now on." })}
      <div><b>Kinds to send</b></div><div class="grid two">${KINDS.map(([k, l]) => check(html`${l} <span class="muted mono">${k}</span>`, ["held", "run_failed", "budget", "disk", "source", "delivery", "limits"].includes(k)))}</div>
      ${alert("What Slack will see.", "Only Hangar's own words: the automation's id, what happened, and a link to this app. A held alert tells the channel that an automation was flagged.", "info")}</div>`
    : html`<div class="stack">${field("Address", input("", { ph: "https://ntfy.sh/your-topic" }))}<div class="muted">https on port 443, a host name (no IP address), no user or password in it. Hangar posts JSON: kind, severity, automation, text, link, time.</div>
      ${alert("A webhook is a third party.", "Whoever runs that address sees every alert you route to it.", "warn")}</div>`;
  dialog(kind === "slack" ? "Send alerts to Slack" : "Send alerts to a webhook", body, dialogActions("Save and send a test", { icon: "check" }), { icon: "bell", wide: true });
}

// #43: what the chat shows, so the owner knows exactly what a press decides.
const PREVIEW = html`<div class="mono ev-diff"><div>Hangar: approval needed</div><div>issue-triage proposes: Reply on the dev list</div><div>Replies to: [DISCUSS] Deprecate the legacy plugin API from author@example.org</div><div>To: dev@lists.example.org</div><div>Subject: Re: [DISCUSS] Deprecate the legacy plugin API</div><div>&nbsp;</div><div>--- Draft text ---</div><div>┃ Thanks for writing this up. I'm in favour of deprecating the legacy plugin compatibility layer in 3.3 …</div><div>--- Draft text ends ---</div><div>&nbsp;</div><div>Why (the automation's own words): you asked to weigh in on deprecations in your areas.</div><div>&nbsp;</div><div>[ Approve ]  [ Reject ]  [ Open in Hangar ]</div></div>`;
const NEVER = html`<div class="muted"><b>Never offered in chat:</b> drafts from a held automation or a case flagged for possible injection, drafts over their action's contract, actions marked <span class="mono">never_remote: true</span> in <span class="mono">actions.yaml</span>, and actions that use a connector's <span class="mono">destructive</span> tools. They wait in the Inbox. A draft that changes after it was shown is refused when you press.</div>`;

function interactive(kind = "telegram", { bad = false, testing = false } = {}) {
  const tg = kind === "telegram";
  const body = html`<div class="stack">
    ${field(tg ? "Your Telegram user id" : "Your Slack member id", input(bad ? "@pawan" : tg ? "5123456789" : "U02ABCD8Q", { name: "owner" }), { help: tg ? "The number from @userinfobot, not your @name. Only presses from this account count; anyone else is refused and recorded." : "In Slack: your profile → ⋮ → Copy member ID. Only presses from this account count; anyone else is refused and recorded." })}
    ${bad ? alert("That is not a Telegram user id.", "It is a number, like 5123456789. A @name can be taken over by someone else, so Hangar does not accept one.", "bad") : ""}
    ${tg ? html`<div class="muted">Hangar asks Telegram for updates (long polling) with the bot you already set up: no public address, nothing listens on this Mac but the app. Use a chat with only you in it.</div>` : html`${field("Bot token", input("", { ph: "xoxb-…" }), { help: "Posts the message and updates it (chat:write). Kept in Hangar's private state, shown masked." })}${field("App-level token", input("", { ph: "xapp-…" }), { help: "Opens Socket Mode (connections:write), an outbound WebSocket. Kept in Hangar's private state, shown masked." })}${field("Channel id", input("D02ABCD8Q", { name: "channel" }), { help: "Where offers are posted: a direct message with the app is best." })}`}
    <div><b>What you will see in ${tg ? "Telegram" : "Slack"}</b></div>${PREVIEW}
    <div class="muted">Each button works once, for 24 hours, for exactly the text shown. Approve goes through the same gate as the Inbox: if the draft changed, was decided elsewhere or the button was used, Hangar refuses and says so. An approval waits out the same undo window; Undo is in the Inbox.</div>
    ${NEVER}
    ${testing ? alert("A test offer was sent.", `Press Approve in ${tg ? "Telegram" : "Slack"}: nothing is decided. Hangar checks the press reaches it from your account and edits the message to say so.`, "ok") : ""}</div>`;
  dialog(`Approve from ${tg ? "Telegram" : "Slack"}`, body, dialogActions("Save and send a test offer", { icon: "check" }), { icon: "bell", wide: true });
}

view("alerts", {
  label: "Alerts", icon: "bell", summary: "Every alert Hangar raised, and the channels it goes to.", shape: "canvas",
  states: {
    default: { label: "History and channels", covers: ["GET /alerts", "typed alerts", "per-channel status"], render: () => page() },
    "filter-held": { label: "Filtered by kind", covers: ["?kind=held"], render: () => page({ kind: "held" }) },
    "setup-slack": { label: "Set up Slack: the webhook, its kinds, what it will see", covers: ["POST /alerts/channels/slack", "secret masked", "learning off by default"], render: () => { page({ slack: false }); setup("slack"); } },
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
    "chat-setup-slack": { label: "Approve from Slack: bot token, app token, channel, owner (#43)", covers: ["Socket Mode", "tokens masked afterwards", "owner member id"], render: () => { page({ slackChat: "off" }); interactive("slack"); } },
    "chat-bad-owner": { label: "A @name is not an owner id: refused with why (#43)", covers: ["422 from PUT /alerts/channels/telegram/interactive", "numeric ids only"], render: () => { page({ chat: "off" }); toasts([["Not saved: a Telegram user id is a number, like 5123456789 (from @userinfobot), not a @name", "bad"]]); } },
    "chat-test": { label: "A test offer sent: nothing is decided (#43)", covers: ["POST /alerts/channels/:ch/interactive/test", "audited", "the press is checked against the owner id"], render: () => { page({ chat: "on" }); interactive("telegram", { testing: true }); } },
    "chat-tested": { label: "The test press came back from the right account (#43)", covers: ["alert.remote.test"], render: () => { page({ chat: "on" }); toasts([["Test offer reached Telegram and the press came back from you · nothing was decided", "ok"]]); } },
    "chat-paused": { label: "Slack's socket cannot open: buttons paused, the Inbox works (#43)", covers: ["backoff", "nothing decided by a timeout", "listener status"], render: () => page({ slackChat: "paused" }) },
    tested: { label: "Test sent", covers: ["alert.channel.test"], render: () => { page(); toasts([["Test sent to Slack", "ok"]]); } },
    empty: { label: "No alerts yet", render: () => page({ none: true }) },
    loading: { label: "Loading", render: () => page({ loading: true }) },
  },
});
