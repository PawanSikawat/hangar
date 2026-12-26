import { view, layout, top, html, head, card, kv, grid, btn, toggle, code, tbl, toasts, lnk, input, select, dialog, dialogActions, empty, pill, alert, diff } from "../mock.js";
import { awayCard } from "../away.js";
import { desktopWords } from "../desktop.js";

const LAYOUT = [
  ["hangar.yaml", "these settings"],
  ["profile.yaml", "your named values: addresses, names, handles"],
  ["triage.md", "your rules for triaging items you capture"],
  ["analyse.md", "your rules for what Hangar proposes"],
  ["connectors.yaml", "services and what each access level grants"],
  ["actions.yaml", "outward actions an approved draft can run"],
  ["automations/<id>/automation.yaml", "an automation (+ runbook, local skills/ and guidelines/)"],
  ["skills/<id>/SKILL.md", "global skills"],
  ["guidelines/<id>.md", "global guidelines"],
  ["knowledge/<id>/knowledge.yaml", "knowledge packs"],
  ["state/hangar.db", "runs, items, drafts, audit (never edit by hand)"],
  ["runs/<run-id>/", "each run's prompt, transcript and workspace"],
];

/** #17: the owner's named values, referenced from definitions as {{profile.key}}. */
const PROFILE = [
  ["handle", "samexample", "handle", "My project handle", []],
  ["dev_list", "dev@lists.example.org", "email", "The Lumen dev list", [["actions.yaml · list-reply", "instructions"], ["actions.yaml · list-reply", "contract.to"], ["pr-review", "description"]]],
  ["email", "you@example.org", "email", "The address I send from", []],
  ["github", "sam-example", "handle", "", []],
  ["name", "Sam Example", "text", "How I sign messages", [["guidelines/public-voice.md", "body"]]],
];

function profileCard({ editing = "", none = false } = {}) {
  if (none) {
    return card({ icon: "user", title: "Profile", right: btn("Add a value", { icon: "plus", cls: "sm" }),
      body: empty("No profile yet.", html`Put your address, name and handles here once, and refer to them from any definition as <span class="mono">{{profile.email}}</span> instead of writing them out.`, { icon: "user" }),
      note: html`Saved in <span class="mono">profile.yaml</span>. Not for secrets: a credential belongs to a Hangar-run tool.` });
  }
  const rows = PROFILE.map(([k, val, type, desc, used]) => [
    html`<span class="mono">${k}</span>${desc ? html`<div class="sub2">${desc}</div>` : ""}`,
    k === editing ? html`<div class="prof-edit">${input(val, { name: "value", mono: true })}${btn("Cancel", { cls: "sm", kind: "quiet" })}${btn("Save", { cls: "sm", kind: "primary" })}</div>` : html`<span class="mono">${val}</span>`,
    pill(type),
    used.length ? html`${used.map(([d, where], i) => html`${i ? html`<br>` : ""}${lnk(d, "#")} <span class="muted">· ${where}</span>`)}` : html`<span class="muted">not used</span>`,
    k === editing ? "" : html`<div class="tune-btns">${btn("", { icon: "edit", cls: "sm icon", title: "Edit" })}${btn("", { icon: "x", cls: "sm icon", title: "Remove" })}</div>`,
  ]);
  return card({ icon: "user", title: "Profile", tag: PROFILE.length, right: btn("Add a value", { icon: "plus", cls: "sm" }),
    body: tbl(["Key", "Value", "Type", "Used by", ""], rows),
    note: html`Definitions refer to a value as <span class="mono">{{profile.dev_list}}</span>. A run sees only the values its own definitions use, already filled in, never <span class="mono">profile.yaml</span>. Not for secrets: a credential belongs to a Hangar-run tool.` });
}

function addDialog() {
  dialog("Add a profile value", html`<div class="form one" style="padding:0">
    <div class="field"><label>Key</label>${input("sign_off", { name: "key", mono: true })}<span class="help">Lowercase letters, digits and _; used as <span class="mono">{{profile.sign_off}}</span>.</span></div>
    <div class="field"><label>Value</label>${input("Sam · Lumen contributor", { name: "value" })}<span class="help">One line. No { or }.</span></div>
    <div class="field"><label>Type</label>${select([["text", "text"], ["email", "email: one address"], ["url", "url: an http(s) link"], ["handle", "handle: a user name"]], "text", { name: "type" })}</div>
    <div class="field"><label>What it is for</label>${input("", { name: "description", ph: "Optional" })}</div></div>`, dialogActions("Add", { icon: "plus" }), { icon: "user" });
}

/** #14 slice 8: triage you can steer. `mode`: "default", "editing", "none", "broken". */
const RULES = "Anything about a pull-request review's deadline is required and mine.\nReading lists and \"look into\" notes are optional unless they name a date.";
function triageCard(mode = "default") {
  const corrections = [
    [html`priority <b>optional → recommended</b>`, "1", lnk("Look into uv workspaces before the next wave of reviews", "#")],
  ];
  const stats = grid(3, [kv("Triaged", "4 items", "captured by you, last 30 days"), kv("Kept as triage set them", "3 of 4", "no change within 48 hours"), kv("Model", "Claude Code · haiku", "triage_model in hangar.yaml")]);
  const rules = mode === "editing"
    ? html`<div class="pad"><textarea class="area sans" rows="4">${RULES}
The owner of a reply on a review thread is me.</textarea><div class="tune-btns" style="margin-top:8px">${btn("Cancel", { cls: "sm" })}${btn("Save…", { cls: "sm", kind: "primary" })}</div></div>`
    : mode === "none"
      ? html`<div class="empty-line">No rules yet: triage uses the AI tool's own judgement. Write one when you see it get something wrong below.${btn("Write rules", { cls: "sm", icon: "edit" })}</div>`
      : mode === "broken"
        ? html`<div class="pad">${alert("triage.md cannot be used.", "It is 5.1 KB; triage rules are at most 4 KB. Triage of new items fails, with this reason, until you shorten it.", "bad")}</div>`
        : html`<div class="pad"><div class="mono" style="white-space:pre-wrap">${RULES}</div><div class="tune-btns" style="margin-top:8px">${btn("Edit rules", { cls: "sm", icon: "edit" })}</div></div>`;
  return card({ icon: "sparkle", title: "Triage", aside: "how triage sets priority and owner on items you capture", id: "triage-card",
    body: html`${stats}
      <div class="pad"><b>Where triage and you disagreed</b> <span class="muted">(changed within 48 hours of triage)</span></div>
      ${tbl(["Change", "Times", "Items"], corrections)}
      <div class="pad"><b>Your rules</b> <span class="muted">· triage.md · version 3a9f</span></div>${rules}`,
    note: "Your rules go into every triage as yours; the item's own text stays fenced as data. Only your own edit of one item counts as a disagreement: bulk changes, runs and Hangar never do. Nothing is written for you." });
}

/** #14 slice 17: what Hangar suggested and what you answered, and your rules for proposals. */
const ARULES = "Never propose rules about greetings or sign-offs.\nStep rules only about format, never about what to check.";
function analyseCard(mode = "default") {
  const rows = [
    ["Rules from your edits", html`<span class="mono">guideline.text</span>`, "6", "3", "2", "1", ""],
    ["Rules for a step", html`<span class="mono">automation.steps</span>`, "2", "1", "1", "", ""],
    ["A slower schedule", html`<span class="mono">trigger.schedule</span>`, "3", "2", "1", "", ""],
    ["A later reminder", html`<span class="mono">lifecycle.stale_after_days</span>`, "1", "1", "", "", ""],
    ["A cheaper model", html`<span class="mono">executor.model</span>`, "1", "", "", "", "1"],
    ["Tighter contracts", html`<span class="mono">action.contract.*</span>`, "5", "1", "3", "1", ""],
    ["Lower connector levels", html`<span class="mono">capabilities.connectors.*</span>`, "2", "2", "", "", ""],
  ].map(([what, facet, ...n]) => [html`${what}<div class="sub2">${facet}</div>`, ...n]);
  const reasons = html`<div class="pad"><b>Your last reasons</b> <span class="muted">(as you wrote them)</span><div class="sub2">“Some pull requests need the full list” · “The author asks for it” · “We do link the mirror”</div></div>`;
  const rules = mode === "editing"
    ? html`<div class="pad"><textarea class="area sans" rows="3">${ARULES}
Never propose a rule that shortens a review.</textarea><div class="tune-btns" style="margin-top:8px">${btn("Cancel", { cls: "sm" })}${btn("Save…", { cls: "sm", kind: "primary" })}</div></div>`
    : mode === "none"
      ? html`<div class="empty-line">No rules yet: proposals follow only each automation's own evidence.${btn("Write rules", { cls: "sm", icon: "edit" })}</div>`
      : mode === "broken"
        ? html`<div class="pad">${alert("analyse.md cannot be used.", "It holds a hidden character (U+202E) on line 2. Proposals fail, with this reason, until you remove it.", "bad")}</div>`
        : html`<div class="pad"><div class="mono" style="white-space:pre-wrap">${ARULES}</div><div class="tune-btns" style="margin-top:8px">${btn("Edit rules", { cls: "sm", icon: "edit" })}</div></div>`;
  return card({ icon: "sparkle", title: "What Hangar suggests", aside: "and what you answered, last 180 days", id: "analyse-card",
    body: html`${tbl(["Suggestion", ["Offered", "nw"], ["Taken", "nw"], ["Turned down", "nw"], ["Put back", "nw"], ["Waiting", "nw"]], rows)}${reasons}
      <div class="pad"><b>Your rules for proposals</b> <span class="muted">· analyse.md · version 7c21</span></div>${rules}`,
    note: html`Your rules go into every proposal Hangar asks a model for (rules from your edits, rules for a step) as yours. Schedules, reminders, models, contracts and connector levels are worked out from records with no model, so these rules do not change them: turn one off for an automation with <span class="mono">analyse: skip</span>. Counts come from your own clicks only.` });
}

/** #71: the Away switch. `on`: away now; `critical`: whether critical alerts break through; `error`: a state file that cannot be read. */
const AWAY_DEADLINES = [
  { when: "Thursday 12:00", subject: "Re: [VOTE] Release 3.3.0rc1", automation: "release-vote", inside: true },
  { when: "Friday 08:00", subject: "Reply to the security report", automation: "pr-review", inside: true },
  { when: "Monday 10:00", subject: "Weekly digest for the platform channel", automation: "pr-digest", inside: false },
];
const awayModel = ({ on = false, critical = true, error = "", deadlines = AWAY_DEADLINES, os = "macos", formError = "", preset = "tomorrow", at = "", unread = null } = {}) => ({
  on, episode: on ? "e-1" : "", critical, critical_through: critical, until_when: "Friday 18:00", started_when: "today 08:41", held: on ? "4 alerts are" : "", error, formError, deadlines, preset, at, unread, words: desktopWords(os),
});

// Away form, unread (#88): what the form says about the deadlines it could not list. awayForm (away.js) draws only the list,
// so an empty list reads as "nothing will lapse" whether the server found none or failed to read some. The build adds
// both lines to awayForm; here they are put in after the fact, because away.js is a copy of the app's file.
const plural = (n, one, many) => `${n} ${n === 1 ? one : many}`;
export function unreadText(u) {
  const parts = [u.drafts ? plural(u.drafts, "waiting draft", "waiting drafts") : "", u.alerts ? plural(u.alerts, "held alert", "held alerts") : ""].filter(Boolean);
  return `Could not read ${parts.join(" and ")}; some deadlines may be missing.`;
}
function awayNotes(m) {
  const opt = document.querySelector(".away-form .away-opt");
  if (!opt) return;
  const bits = [];
  if (!m.deadlines.length && !m.unread) bits.push('<div class="snz-note away-none">No waiting draft has a deadline, so nothing will lapse while you are away.</div>');
  if (m.unread) bits.push(`<div class="away-unread" role="status"><svg class="i" viewBox="0 0 24 24" aria-hidden="true"><path d="M12 9v4M12 17h.01"/><path d="M10.3 3.9L2.4 18a2 2 0 0 0 1.7 3h15.8a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z"/></svg><span>${unreadText(m.unread)}${m.deadlines.length ? "" : " Nothing is listed below, which does not mean nothing will lapse."}</span></div>`);
  opt.insertAdjacentHTML("afterend", bits.join(""));
}

function page({ paused = false, reloaded = false, profile = {}, triage = null, analyse = null, away = null, reads = "open" } = {}) {
  top(["App", "Settings"]);
  layout("canvas").detail(html`
    ${head("Settings", [html`<span class="mono">~/Hangar</span>`, "v0.1.0"], "Hangar is local-first: definitions are files in this folder (keep it in a local git repository if you like), and everything it records stays on this machine.")}
    ${away ? awayCard(away) : ""}
    ${card({ icon: "settings", title: "Switches", right: btn("Reload definitions", { icon: "refresh", cls: "sm" }), body: html`<div class="pad stack">${toggle("Pause every schedule and event source (manual runs still work)", paused)}</div>` })}
    ${card({ icon: "server", title: "hangar.yaml", aside: "edit the file to change these", body: grid(4, [
      kv("Listens on", html`<span class="mono">127.0.0.1:7878</span>`), kv("Runs at once", 2), kv("AI tools", html`Claude Code (default), Codex · ${lnk("manage", "#")}`), kv("Triage", "Claude Code · haiku"),
      kv("Notifications", "on"), kv("Scheduler tick", "15 s"), kv("Disk warning below", "10 GB"), kv("Shell tools every run gets", "ls, cat, head, tail, wc, grep, find, diff, jq"),
      kv("A run may read", reads === "granted" ? html`only what it is given <span class="muted">(granted)</span> · ${lnk("see what it reads", "#")}` : html`anything not denied <span class="muted">(open)</span> · ${lnk("switch to granted…", "#")}`),
    ]) })}
    ${profileCard(profile)}
    ${triageCard(triage || "default")}
    ${analyseCard(analyse || "default")}
    ${card({ icon: "shield", title: "Sessions", tag: 2, right: btn("Sign out everywhere", { icon: "x", cls: "sm" }), body: tbl(["Browser", ["Opened", "nw"], ["Last used", "nw"], ""], [["Safari", "16 Dec", "now", html`<span class="muted">this one</span>`], ["Chrome", "2 Dec", "3d ago", ""]]), note: html`A browser gets a session from <span class="mono">hangar open</span>; one idle for 30 days ends. Signing out everywhere includes this browser.` })}
    ${card({ icon: "folder", title: "Where things live", body: tbl(["Path", "Holds"], LAYOUT.map(([p, h]) => [html`<span class="mono">${p}</span>`, h])) })}
    ${card({ icon: "terminal", title: "From the terminal", body: html`<div class="pad">${code("hangar open              # this app, signed in (--rotate signs every browser out)\nhangar serve --open      # start Hangar and open it\nhangar check             # validate definitions and run every health check\nhangar run <automation>  # start a run and wait for it\nhangar init              # a starter home with two examples", { lang: "text" })}</div>` })}`);
  if (reloaded) toasts([["Reloaded: 4 automations, 0 problems"]]);
  if (away && !away.on) awayNotes(away);
}

view("settings", {
  label: "Settings", icon: "settings", shape: "canvas", summary: "Where Hangar keeps things, its settings and the app-wide switches.",
  states: {
    default: { label: "Settings", covers: ["GET /meta", "pause all", "reload"], render: () => page({ reloaded: true }) },
    paused: { label: "Everything paused", paused: true, render: () => page({ paused: true }) },
    "pause-failed": { label: "Pausing failed: the switch stays off, and the toast says nothing was changed", covers: ["PUT /pause error", "switch shows the real state: not paused"], render: () => { page(); toasts([["Couldn’t pause everything: the state file is not writable (permission denied). Nothing was changed.", "bad"]]); } },
    away: { label: "Away: the switch, what it does, what you get on return", covers: ["PUT /away", "critical alerts break through by default", "deadlines inside the period named, not decided", "the message each channel gets"], narrow: true, render: () => page({ away: awayModel() }) },
    "away-on": { label: "Away until Fri 18:00", covers: ["GET /away", "Back now", "Change…", "what is held so far"], narrow: true, render: () => page({ away: awayModel({ on: true }) }) },
    "away-critical-off": { label: "Away with critical alerts turned off for the period", covers: ["explicit, per period", "deadlines then wait too, and it says so"], render: () => page({ away: awayModel({ critical: false }) }) },
    "away-unread-empty": { label: "Away: nothing listed, but part of what waits could not be read (a warning, not the empty state)", covers: ["AwayView.unread", "empty list is not read as nothing will lapse"], narrow: true, render: () => page({ away: awayModel({ deadlines: [], unread: { drafts: 2, alerts: 1 } }) }) },
    "away-unread-deadlines": { label: "Away: deadlines listed, and a note that more may be missing", covers: ["AwayView.unread", "the list is partial"], narrow: true, render: () => page({ away: awayModel({ unread: { drafts: 2, alerts: 0 } }) }) },
    "away-no-deadlines": { label: "Away: no waiting draft has a deadline", covers: ["the deadline note when there is nothing to name"], render: () => page({ away: awayModel({ deadlines: [] }) }) },
    "away-error": { label: "The away state cannot be read: loud, and nothing is held", covers: ["state/away.json unreadable", "never written over"], render: () => page({ away: awayModel({ error: "state/away.json cannot be read (expected value at line 1)." }) }) },
    "away-invalid": { label: "A time in the past is refused in the form, which keeps what was typed", covers: ["checked before anything is sent", "the problem in the form's own line"], render: () => page({ away: awayModel({ preset: "pick", at: "2020-01-01T10:00", formError: "Pick a time in the future." }) }) },
    "away-linux": { label: "On Linux: the desktop target is 'this computer' in the switch and the messages (#51)", covers: ["GET /meta os", "words only"], render: () => page({ away: awayModel({ os: "linux" }) }) },
    "away-conflict": { label: "Away changed elsewhere: the request is refused and the page shows it as it is now", covers: ["PUT /away names the period it was drawn from", "409 → redraw"], render: () => { page({ away: awayModel({ on: true }) }); toasts([["Away changed elsewhere: showing it as it is now.", "warn"]]); } },
    "away-back-now": { label: "Back now: what happens next", covers: ["DELETE /away", "held alerts go out as one message per channel"], render: () => { page({ away: awayModel() }); toasts([[html`Welcome back. <b>4 held alerts</b> go out as one message on each channel.`, "ok", "Open Today"]]); } },
    /* #69 reads: granted: the setting is shown here, the switch and its report are on Health */
    "reads-open": { label: "#69 A run may read: open (the default), with the way to switch", covers: ["reads in hangar.yaml", "the switch is on Health"], render: () => page({ reads: "open" }) },
    "reads-granted": { label: "#69 A run may read: only what it is given", covers: ["reads: granted"], render: () => page({ reads: "granted" }) },
    profile: { label: "Profile: your named values and what uses each", covers: ["GET /profile", "used by: definition and field", "type"], render: () => page() },
    "profile-edit": { label: "Editing a profile value in place", covers: ["PUT /profile/:key", "validated by type before writing", "atomic, reloaded"], render: () => page({ profile: { editing: "name" } }) },
    "profile-saved": { label: "Saved: every definition that uses it changes at once", render: () => { page(); toasts([[html`<b>name</b> saved · profile.yaml · used by 1 definition`, "ok"]]); } },
    "profile-invalid": { label: "A value of the wrong type is refused", covers: ["nothing written"], render: () => { page({ profile: { editing: "email" } }); toasts([["Not saved: `email` must be one plain address: `sam at example` is not", "bad"]]); } },
    "profile-add": { label: "Adding a value", covers: ["POST /profile"], render: () => { page(); addDialog(); } },
    "profile-remove-used": { label: "Removing a value that is still used is refused", covers: ["DELETE /profile/:key → 409", "names the users"], render: () => { page(); toasts([["Not removed: `dev_list` is used by list-reply (instructions), list-reply (contract.to), pr-review (description): remove those references first", "bad"]]); } },
    "profile-secret": { label: "A secret is refused", covers: ["key or value that looks like a credential"], render: () => { page(); toasts([["Not added: github_token looks like a credential. A profile is read into prompts; give credentials to a Hangar-run tool instead.", "bad"]]); } },
    triage: { tall: true, label: "Triage: where it and you disagreed, and your rules", covers: ["GET /triage", "corrections by change", "kept as set"], render: () => page() },
    "triage-edit": { tall: true, label: "Editing your triage rules", covers: ["PUT /triage/rules {text, hash}"], render: () => page({ triage: "editing" }) },
    "triage-confirm": { tall: true, label: "Save: the change first", covers: ["the diff", "atomic, audited"], render: () => { page({ triage: "editing" }); dialog("Save your triage rules?", html`<div>Hangar writes <span class="mono">triage.md</span>; the next triage uses it.</div>${diff([["+", "The owner of a reply on a review thread is me."]])}`, dialogActions("Save", { icon: "check" }), { icon: "edit" }); } },
    "triage-none": { tall: true, label: "Triage: no rules yet", render: () => page({ triage: "none" }) },
    analyse: { tall: true, label: "What Hangar suggests: your answers, and your rules for proposals", covers: ["GET /analyse/answers", "by family", "your reasons as text"], render: () => page() },
    "analyse-edit": { tall: true, label: "Editing your rules for proposals", covers: ["POST /analyse/rules {text, hash, dry_run}"], render: () => page({ analyse: "editing" }) },
    "analyse-confirm": { tall: true, label: "Save analyse.md: the change first", render: () => { page({ analyse: "editing" }); dialog("Save your rules for proposals?", html`<div>Hangar writes <span class="mono">analyse.md</span>; the next proposal uses it.</div>${diff([["+", "Never propose a rule that shortens a review."]])}`, dialogActions("Save", { icon: "check" }), { icon: "edit" }); } },
    "analyse-none": { tall: true, label: "No rules for proposals yet", render: () => page({ analyse: "none" }) },
    "analyse-broken": { tall: true, label: "analyse.md that cannot be used: loud", covers: ["hidden character → proposals fail, with why"], render: () => page({ analyse: "broken" }) },
    "triage-broken": { tall: true, label: "Triage rules that cannot be used: loud", covers: ["over 4 KB → triage failed, with why"], render: () => page({ triage: "broken" }) },
    "profile-none": { label: "No profile yet", covers: ["what it is for", "an example reference"], render: () => page({ profile: { none: true } }) },
  },
});
