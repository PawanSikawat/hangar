// Alerts (#26, Teams #27): every alert Hangar raised, in its own words, and the
// channels they go to. A channel's secret is entered here once and never
// shown again; what leaves the Mac names the automation, what happened and
// a link back to this app, never a run's text.

import { api, post, put, del } from "../api.js";
import { html, v, head, card, tbl, tabs, empty, skelDetail, lnk, btn, pill, alert, field, input, check, select, checkPill } from "../components.js";
import { layout, load, hashFor, ago, dialog, toast } from "../page.js";
import { onChange } from "../live.js";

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
    ? html`<span class="bad">Sends fail since ${ago(st.failing_since, " ago")}: ${st.last_code ? `HTTP ${st.last_code}` : "no answer"}. You were told once on this Mac.${signIn}</span>`
    : st.last_sent ? `Last sent ${ago(st.last_sent, " ago")}.` : c.configured ? "Nothing sent yet." : "";
  const note = c.configured && c.channel === "teams" && !failing ? html` <span class="muted">${ACCEPTED}</span>` : "";
  const actions = c.configured
    ? html`${btn("Test", { cls: "sm", data: { test: c.channel } })}${btn("Kinds and timing…", { cls: "sm", data: { kinds: c.channel } })}${btn("Remove", { cls: "sm", data: { remove: c.channel } })}`
    : btn("Set up…", { cls: "sm", kind: "primary", data: { setup: c.channel } });
  return card({ icon: "bell", title: NAMES[c.channel], aside: status, id: `channel-${c.channel}`,
    body: html`<div class="pad stack"><div>${c.configured ? html`${timingText(c.when, c.waiting)} · ${kindsList(c.kinds)} · <span class="mono">${c.masked}</span>` : html`<span class="muted">${BLURB[c.channel]}</span>`}</div>${last ? html`<div class="muted">${last}${note}</div>` : ""}<div class="tune-btns">${actions}</div></div>` });
}

function macCard(view) {
  const muted = view.macos_muted;
  const body = view.notifications
    ? html`${timingText(view.macos_when, view.macos_waiting)} · ${muted.length ? html`every kind but ${muted.join(", ")}` : "every kind"} <span class="muted">· on this Mac only, with the full detail</span>`
    : html`<span class="muted">Off (<span class="mono">notifications: false</span> in hangar.yaml). Alerts are still kept here and sent to channels.</span>`;
  return card({ icon: "bell", title: "macOS notifications", aside: checkPill(view.notifications ? "pass" : "skip"), id: "channel-macos",
    body: html`<div class="pad stack"><div>${body}</div><div class="tune-btns">${btn("Kinds and timing…", { cls: "sm", data: { mutes: "1" } })}</div></div>` });
}

function kindChecks(view, on) {
  return html`<div class="grid two">${view.kinds.map(([k, label]) => check(html`${label} <span class="muted mono">${k}</span>`, on.includes(k), { name: k }))}</div>`;
}

const chosen = (values, view) => view.kinds.map(([k]) => k).filter((k) => values[k] === true);

async function setUp(ch, view, refresh) {
  const fields = ch === "telegram"
    ? html`${field("Bot token", input("", { name: "token", ph: "123456:ABC…" }))}${field("Chat id", input("", { name: "chat", ph: "-100123456 or @channel" }))}`
    : ch === "teams"
    ? field("Workflow URL", input("", { name: "url", ph: "https://….logic.azure.com:443/workflows/…" }),
      { help: "In a Teams channel: Workflows → “Post to a channel when a webhook request is received”, then copy its URL." })
    : field(ch === "slack" ? "Incoming webhook URL" : "Address", input("", { name: "url", ph: ch === "slack" ? "https://hooks.slack.com/services/…" : "https://ntfy.sh/your-topic" }),
      { help: ch === "webhook" ? "https on port 443, a host name (no IP address), no user or password in it." : "" });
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
    await put(`/alerts/channels/${ch}`, { secret, kinds: chosen(r.values, view) });
  } catch (e) { toast(`Not saved: ${e.message}`, "bad"); return; }
  try {
    await post(`/alerts/channels/${ch}/test`);
    toast(`Saved · ${reached(ch)}`, "ok");
  } catch (e) { toast(`Saved, but the test failed: ${e.message}`, "bad"); }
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
  const r = await dialog("Kinds and timing on this Mac", html`<div class="stack">${timingFields(view.macos_when)}<div><b>Kinds to show</b></div>${kindChecks(view, on)}</div>`, html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Save", { kind: "primary", icon: "check", data: { act: "yes" } })}`, { icon: "bell", wide: true });
  if (!r || r.act !== "yes") return;
  const keep = chosen(r.values, view);
  try {
    await put("/alerts/macos", { muted: view.kinds.map(([k]) => k).filter((k) => !keep.includes(k)), when: whenOf(r.values) });
    toast("This Mac's kinds saved", "ok");
    refresh();
  } catch (e) { toast(`Not saved: ${e.message}`, "bad"); }
}

export async function renderAlerts(host, params) {
  const { detail } = layout(host, "canvas");
  const kind = params.query.get("kind") || "";
  const draw = async () => {
    const both = await load(detail, () => Promise.all([api("/alerts/settings"), api(`/alerts?${new URLSearchParams(kind ? { kind } : {})}`)]), { skel: skelDetail(3), what: "alerts" });
    if (!both) return;
    const [view, rows] = both;
    detail.innerHTML = v(html`
      ${head("Alerts", ["kept 90 days", "the text sent out is Hangar's own"], "Everything Hangar tells you, and where it goes. What leaves this Mac names the automation, what happened and a link back here; never a run's title, text or errors.")}
      ${view.problem ? alert("Alert settings cannot be read.", `${view.problem}. Channels get nothing until state/alerts.json is fixed or removed; Hangar does not write over it.`, "bad") : ""}
      <div class="grid two">${macCard(view)}${view.channels.map(channelCard)}</div>
      ${tabs(FILTERS.map(([l, k]) => [l, null, k]), kind, "", { hrefFor: (k) => hashFor("#/alerts", { kind: k }) })}
      ${rows.length ? card({ icon: "bell", title: "History", id: "alert-history", body: tbl([["When", "nw"], "Kind", "Automation", "Sent", "To"], rows.map((a) => [
        ago(a.at, " ago"), html`<span class="mono">${a.kind}</span>`, a.automation ? lnk(a.automation, `#/automations/${a.automation}`) : html`<span class="muted">—</span>`,
        a.link ? lnk(a.text, `#/${a.link}`) : a.text, a.sent_to.join(", ") || html`<span class="muted">nowhere</span>`,
      ])), note: "The links in an alert open this app, so they work on this Mac only." }) : empty("No alerts yet.", "When Hangar has something to tell you, it is kept here, and sent to the channels you set up.", { icon: "bell" })}`);
    detail.querySelectorAll("[data-setup]").forEach((b) => (b.onclick = () => setUp(b.dataset.setup, view, draw)));
    detail.querySelectorAll("[data-kinds]").forEach((b) => (b.onclick = () => editKinds(b.dataset.kinds, view, draw)));
    detail.querySelector("[data-mutes]")?.addEventListener("click", () => editMutes(view, draw));
    detail.querySelectorAll("[data-test]").forEach((b) => (b.onclick = async () => {
      try { await post(`/alerts/channels/${b.dataset.test}/test`); toast(b.dataset.test === "teams" ? "Teams accepted the test" : `Test sent to ${NAMES[b.dataset.test]}`, "ok"); } catch (e) { toast(`Test failed: ${e.message}`, "bad"); }
      draw();
    }));
    detail.querySelectorAll("[data-remove]").forEach((b) => (b.onclick = async () => {
      try { await del(`/alerts/channels/${b.dataset.remove}`); toast(`${NAMES[b.dataset.remove]} removed`, "ok"); draw(); } catch (e) { toast(e.message, "bad"); }
    }));
  };
  await draw();
  return onChange(["alert"], draw, 1000);
}
