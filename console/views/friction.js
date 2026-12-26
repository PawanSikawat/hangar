import { view, layout, top, html, head, card, kv, grid, btn, toggle, tbl, toasts, lnk, dialog, empty, alert, spark, code } from "../mock.js";
import { findKey } from "../oswords.js";

// #41: the friction log. Settings → Friction. Everything here is counts and times
// measured on this machine; no text of drafts, prompts, items or searches is ever kept.

/** Area, measure, p50, p90, samples, weekly p50 (oldest first). */
const METRICS = [
  ["Decisions", "Draft ready to seen", "1h 12m", "9h 40m", 214, [60, 71, 66, 80, 77, 74, 70, 72]],
  ["Decisions", "Seen to decided", "38 s", "4m 10s", 214, [52, 49, 47, 44, 41, 40, 39, 38]],
  ["Decisions", "Time on the page before deciding", "24 s", "2m 05s", 198, [40, 36, 33, 30, 28, 26, 25, 24]],
  ["Decisions", "Clicks and keys per decision", "2", "5", 198, [4, 4, 3, 3, 3, 2, 2, 2]],
  ["Decisions", "Decisions per sitting", "4", "11", 52, [3, 3, 4, 4, 4, 5, 4, 4]],
  ["Waiting on you", "Inbox length", "3", "9", 1180, [4, 4, 3, 3, 4, 3, 3, 3]],
  ["Waiting on you", "Oldest row in the Inbox", "5h 20m", "2d 3h", 1180, [8, 7, 7, 6, 6, 6, 5, 5]],
  ["Waiting on you", "Held by something only you can do", "1h 50m", "1d 4h", 9, [3, 3, 2, 2, 2, 2, 2, 2]],
  ["Waiting on Hangar", "Held while Hangar checks a tool (nothing for you to do)", "2m 40s", "6m 05s", 14, [4, 4, 3, 3, 3, 3, 3, 3]],
  ["Interruptions", "Notifications per day", "6", "14", 56, [9, 8, 8, 7, 7, 6, 6, 6]],
  ["Interruptions", "Notifications per day: macos", "2", "6", 56, [3, 3, 3, 2, 2, 2, 2, 2]],
  ["Interruptions", "Notifications per day: telegram", "3", "9", 56, [5, 4, 4, 4, 3, 3, 3, 3]],
  ["Interruptions", "Notifications per day: slack", "0", "3", 56, [1, 1, 1, 1, 0, 0, 0, 0]],
  ["Interruptions", "Notification to action", "14m", "3h 05m", 301, [30, 26, 22, 20, 18, 16, 15, 14]],
  ["Interruptions", "Notification to action, in Telegram (#43)", "41 s", "6m 20s", 88, [120, 90, 70, 60, 52, 48, 44, 41]],
  ["Interruptions", "Notification to action, in Slack (#43)", "1m 05s", "9m 10s", 27, [0, 0, 150, 110, 90, 80, 70, 65]],
  ["Navigation", "Pages per sitting", "5", "13", 52, [7, 7, 6, 6, 6, 5, 5, 5]],
  ["Navigation", "Time to find with Go to… (⌘K)", "6 s", "21 s", 88, [11, 10, 9, 8, 7, 7, 6, 6]],
  ["Setup and creation", "New… opened to drafted", "48 s", "3m 10s", 9, [70, 62, 60, 55, 52, 50, 49, 48]],
  ["Setup and creation", "New… drafted to saved", "2m 05s", "8m 30s", 8, [4, 4, 3, 3, 3, 2, 2, 2]],
  ["Setup and creation", "New… saved to first run", "11m", "2d 1h", 7, [20, 18, 15, 14, 12, 12, 11, 11]],
  ["Setup and creation", "New… saved to enabled", "26m", "3d 2h", 6, [40, 36, 33, 30, 28, 27, 26, 26]],
  ["Setup and creation", "Fix… to applied", "2m 20s", "9m", 12, [5, 4, 4, 3, 3, 3, 2, 2]],
];
/** Rates and counts that are not times. */
const RATES = [
  ["Decisions", "Approved as drafted", "71%", "152 of 214"],
  ["Decisions", "Edited then approved", "19%", "41 of 214 · most under 10% of the text"],
  ["Decisions", "Rejected", "10%", "21 of 214"],
  ["Decisions", "Sends undone in the window", "2%", "4 of 171"],
  ["Decisions", "Decided from (#43)", "Inbox 99 · Telegram 88 · Slack 27", "of 214; where each decision was made"],
  ["Interruptions", "Notifications seen / acted on / ignored", "78% / 61% / 22%", "336 sent in 8 weeks"],
  ["Interruptions", "Notifications sent", "336", "macos 112 · slack 28 · telegram 196 (the same split for seen, acted on and ignored)"],
  ["Interruptions", "Held for a daily summary", "41", "quiet hours (#50) are not built yet"],
  ["Setup and creation", "New… drafted from a sentence", "11", ""],
  ["Setup and creation", "New… drafted from an example (#48)", "4", "the same step names; the path is the only difference"],
  ["Setup and creation", "New… saved from a sentence", "9", ""],
  ["Setup and creation", "New… saved from an example (#48)", "3", ""],
  ["Setup and creation", "New… from an example, first run (#48)", "67%", "2 of 3 saved"],
  ["Setup and creation", "New… from an example, enabled (#48)", "33%", "1 of 3 saved"],
  ["Navigation", "Pages left without acting (dead ends)", "34%", "of 612 page visits"],
  ["Navigation", "Go to… with no result", "9%", "8 of 88"],
  ["Errors and confusion", "Error toasts", "17", "conflict 9 · invalid 5 · server 2 · network 1"],
  ["Errors and confusion", "Same action tried again within 30 s", "6", ""],
  ["Errors and confusion", "Help (?) opened · rage clicks", "5 · 2", ""],
  ["Trust", "Suggestions taken / turned down", "9 / 6", "of 19 offered"],
  ["Trust", "Sent automatically · put back by you", "48 · 1", ""],
];
const SLOWEST = [
  ["Reply to the dev list", "list-reply", "52 s", "6m 10s", 41],
  ["Comment on a pull request", "pr-comment", "44 s", "4m 40s", 63],
  ["Weekly digest post", "digest-post", "31 s", "2m 15s", 19],
  ["Reply to a discussion", "discuss-reply", "27 s", "1m 55s", 58],
  ["Docs link report", "docs-report", "9 s", "41 s", 33],
];
const BY_AUTOMATION = [
  ["Lumen pull-request review", "pr-review", "pr-comment", "44 s", "4m 40s", "63", "74% · 16% · 10%"],
  ["Lumen discussions", "issue-triage", "discuss-reply", "27 s", "1m 55s", "58", "70% · 21% · 9%"],
  ["Weekly PR digest", "pr-digest", "digest-post", "31 s", "2m 15s", "19", "68% · 24% · 8%"],
  ["Docs link check", "docs-links", "docs-report", "9 s", "41 s", "33", "88% · 6% · 6%"],
];

const rowsFor = (os) => METRICS.map(([area, what, p50, p90, n, wk]) => [
  html`${what.replace("⌘K", findKey(os))}<div class="sub2">${area}</div>`, html`<b>${p50}</b>`, p90, String(n), spark(wk, "var(--text-2)", 96, 24),
]);

function numbers(os) {
  const rows = rowsFor(os);
  return html`
    ${grid(4, [kv("Time to decide", "38 s", "p50 · p90 4m 10s"), kv("Clicks and keys per decision", "2", "p50 · p90 5"), kv("Waiting in the Inbox", "3", "oldest 5h 20m"), kv("Pages left without acting", "34%", "dead ends, last 8 weeks")])}
    ${card({ icon: "pulse", title: "Measures", aside: "p50 and p90, last 8 weeks; the line is each week's p50", body: tbl(["Measure", ["p50", "num"], ["p90", "num"], ["Samples", "num"], "Weekly trend"], rows),
      note: "Durations are measured with a monotonic clock in your browser or in Hangar; the wall clock only groups them by week. A draft's age from ready to seen spans restarts, so it uses the saved times." })}
    ${card({ icon: "layers", title: "Rates and counts", body: tbl(["What", ["Value", "num"], "Detail"], RATES.map(([area, what, val, d]) => [html`${what}<div class="sub2">${area}</div>`, html`<b>${val}</b>`, d])) })}
    ${card({ icon: "clock", title: "The five slowest decision kinds", aside: "by p50 time from seen to decided", body: tbl(["Decision", ["p50", "num"], ["p90", "num"], ["Decisions", "num"]], SLOWEST.map(([name, action, p50, p90, n]) => [html`${name}<div class="sub2 mono">${action}</div>`, html`<b>${p50}</b>`, p90, String(n)])) })}
    ${card({ icon: "bot", title: "By automation", aside: "and the action its drafts use", body: tbl(["Automation", ["p50", "num"], ["p90", "num"], ["Decisions", "num"], "Approved · edited · rejected"], BY_AUTOMATION.map(([name, id, action, p50, p90, n, split]) => [html`${lnk(name, "#")}<div class="sub2 mono">${id} · ${action}</div>`, html`<b>${p50}</b>`, p90, n, split])) })}`;
}

function recorded() {
  return card({ icon: "shield", title: "What is recorded", body: html`<div class="pad">Kinds of event, ids of buttons and pages (<span class="mono">inbox.approve</span>), ids of drafts and automations, counts, durations, size buckets (an edit is <span class="mono">0, under 10%, under 50%, 50% or more</span>), this tab's random session id, and two clocks. <b>Never</b> the text of a draft, prompt, item, search or file path. It never leaves this machine: nothing is sent to an alert channel, an AI tool or anywhere else.</div>`,
    note: html`Kept 180 days, at most 200,000 events (the oldest go first). Every field: <span class="mono">docs/definitions.md</span>.` });
}

function controls({ on = true, events = 12408, since = "21 Jun" } = {}) {
  return card({ icon: "settings", title: "Recording", aside: on ? `${events.toLocaleString("en")} events since ${since}` : "off: nothing new is recorded",
    right: html`${btn("Export…", { icon: "download", cls: "sm" })}${btn("Delete all", { icon: "trash", cls: "sm", kind: "danger" })}`,
    body: html`<div class="pad stack">${toggle("Record friction on this machine (friction_log in hangar.yaml)", on)}</div>` });
}

function page({ mode = "default", os = "macos" } = {}) {
  top(["App", "Settings", "Friction"]);
  layout("canvas").detail(html`
    ${head("Friction log", ["this machine only", mode === "empty" ? "nothing recorded yet" : "12,408 events", "kept 180 days"], "How much effort Hangar asks of you: time, clicks, keys and waits behind every decision, interruption and setup step. Numbers to improve it by, never content.")}
    ${mode === "off" ? alert("Recording is off.", "Nothing new is recorded. What was recorded stays until you delete it or it is 180 days old.", "warn") : ""}
    ${controls({ on: mode !== "off", events: mode === "empty" ? 0 : 12408 })}
    ${mode === "empty"
      ? card({ icon: "pulse", title: "Measures", body: empty("Nothing recorded yet.", `Use Hangar as usual: decide a draft, open a page, press ${findKey(os)}. The numbers appear here as they come in. Nothing is guessed.`, { icon: "pulse" }) })
      : numbers(os)}
    ${recorded()}`);
}

function exportDialog() {
  dialog("Export the friction log", html`<div class="form one" style="padding:0"><div>Hangar writes one file on this machine. Nothing is sent anywhere.</div>
    <div class="field"><label>Format</label><div class="stack">${toggle("CSV (one row per event, for a spreadsheet)", true)}${toggle("JSON (one list of events)", false)}</div></div>
    <div class="field"><label>Saved as</label>${code("~/Hangar/exports/friction-2026-12-21.csv", { lang: "text" })}<span class="help">12,408 events, every column listed under What is recorded. Readable only by you.</span></div></div>`,
    html`${btn("Cancel", { kind: "quiet" })}${btn("Export", { kind: "primary", icon: "download" })}`, { icon: "download" });
}

function deleteDialog() {
  dialog("Delete the whole friction log?", html`<div>This removes all 12,408 events from the log for good. Files you exported earlier stay in exports/ in your home folder; delete them there if you want them gone. Hangar keeps recording afterwards unless you turn it off. Your drafts, runs and settings are not touched.</div>`,
    html`${btn("Cancel", { kind: "quiet" })}${btn("Delete all", { kind: "danger", icon: "trash" })}`, { icon: "trash" });
}

view("friction", {
  label: "Friction log", icon: "pulse", nav: "settings", shape: "canvas", summary: "Local-only measures of the owner's time, clicks and waits (#41).",
  states: {
    default: { tall: true, narrow: true, label: "Friction: the numbers", covers: ["GET /friction/summary", "p50/p90 per measure", "weekly trend", "five slowest decision kinds", "per automation and action"], render: () => page() },
    "default-linux": { tall: true, os: "linux", narrow: true, label: "Friction: the numbers on Linux, the measure names Ctrl K (T13-F009)", covers: ["GET /meta os", "shortcut hint by OS"], render: () => page({ os: "linux" }) },
    "empty-linux": { os: "linux", label: "Friction: nothing recorded yet, on Linux: press Ctrl K (T13-F009)", covers: ["empty state", "shortcut hint by OS"], render: () => page({ mode: "empty", os: "linux" }) },
    empty: { label: "Friction: nothing recorded yet", covers: ["empty state"], render: () => page({ mode: "empty" }) },
    off: { tall: true, label: "Friction: recording off", covers: ["friction_log: off", "kept data stays"], render: () => page({ mode: "off" }) },
    export: { tall: true, label: "Friction: export to a local file", covers: ["POST /friction/export", "CSV or JSON", "local file only"], render: () => { page(); exportDialog(); } },
    exported: { tall: true, label: "Friction: exported", render: () => { page(); toasts([[html`Exported <b>12,408</b> events to <span class="mono">~/Hangar/exports/friction-2026-12-21.csv</span>`, "ok"]]); } },
    "delete-confirm": { tall: true, label: "Friction: delete all, asked first", covers: ["DELETE /friction"], render: () => { page(); deleteDialog(); } },
    deleted: { label: "Friction: deleted", render: () => { page({ mode: "empty" }); toasts([["Deleted 12,408 events", "ok"]]); } },
  },
});
