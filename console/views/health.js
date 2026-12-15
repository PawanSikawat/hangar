import { view, layout, top, html, head, card, btn, tbl, lnk, checkRing, checkPill, stats, skelDetail, toasts } from "../mock.js";

const row = (status, label, cat, det, fix = "") => html`<div class="check-row">${checkRing(status)}<span class="lab">${label}<small>${cat}</small></span><span class="det">${det}</span>${fix && status !== "pass" ? html`<span class="fix">Fix: <code>${fix}</code></span>` : ""}</div>`;
const checks = (rows) => html`<div class="checks">${rows}</div>`;

const APP = [row("pass", "Claude Code", "app", "claude 2.3.1 at /opt/homebrew/bin/claude"), row("pass", "Free disk", "app", "212 GB free (warn below 10 GB)"), row("pass", "Home folder", "app", "~/Hangar is writable")];
const REPORTS = {
  "pr-digest": ["fail", [row("pass", "Executor: claude", "executor", "claude 2.3.1"), row("fail", "Connector: github", "connector", "gh auth status: You are not logged into any GitHub hosts.", "gh auth login")]],
  "lumen-discuss": ["warn", [row("pass", "Executor: claude", "executor", "claude 2.3.1"), row("warn", "Knowledge: lumen-dev-list", "knowledge", "stale: last fresh 3d ago (limit 48 h); last refresh timed out", "open Knowledge and press Refresh now"), row("skip", "Connector: gmail", "connector", "account connectors can only be checked from inside Claude")]],
  "release-vote": ["pass", [row("pass", "Executor: claude", "executor", "claude 2.3.1"), row("pass", "Tool: gpg", "tool", "gpg (GnuPG) 2.4.7"), row("pass", "Tool: java", "tool", "openjdk 17.0.13"), row("pass", "Path: ~/rc-checks", "path", "exists, writable"), row("skip", "Connector: gmail", "connector", "account connectors can only be checked from inside Claude")]],
  "example-script": ["pass", [row("pass", "Executor: sh", "executor", "/bin/sh")]],
};

function page({ allGood = false, problems = false, loading = false, checked = false } = {}) {
  top(["Govern", "Health"]);
  const { detail } = layout("canvas");
  if (loading) { detail(skelDetail(3)); return; }
  const reports = allGood ? Object.fromEntries(Object.entries(REPORTS).map(([k]) => [k, REPORTS["release-vote"]])) : REPORTS;
  const count = (s) => Object.values(reports).filter(([st]) => st === s).length + (s === "pass" ? 1 : 0);
  detail(html`
    ${head("Health", ["Checks come from each automation's definition: its executor, tools, paths, connectors, knowledge and extra checks. A failing check blocks runs."])}
    <div class="note-act">${stats([["Healthy", count("pass"), "ok"], ["Warnings", count("warn"), count("warn") ? "warn" : ""], ["Failing", count("fail"), count("fail") ? "bad" : ""], ["Definition problems", problems ? 2 : 0, problems ? "bad" : ""]])}${btn("Re-check everything", { icon: "refresh" })}</div>
    ${problems ? card({ icon: "alert", title: "Definition problems", tag: 2, body: tbl(["File", "Problem"], [[html`<span class="mono">automations/release-notes/automation.yaml</span>`, "line 9, column 14: mapping values are not allowed here. A value containing “: ” needs quotes, or a folded block (>)."], [html`<span class="mono">automations/lumen-discuss/automation.yaml</span>`, "links guideline “tone” which does not exist (global or local)"]]), note: "Fix the file and save; Hangar reloads definitions on its own." }) : ""}
    ${card({ icon: "server", title: "Hangar", right: checkPill("pass"), body: checks(APP) })}
    ${Object.entries(reports).sort(([, [a]], [, [b]]) => ["fail", "warn", "skip", "pass"].indexOf(a) - ["fail", "warn", "skip", "pass"].indexOf(b)).map(([id, [st, rows]]) => card({ icon: "bot", title: id, right: html`${checkPill(st)}${lnk("open", "#")}`, body: checks(rows) }))}`);
  if (checked) toasts([["Checked"]]);
}

view("health", {
  label: "Health", icon: "pulse", shape: "canvas", summary: "Can each automation run right now? Every failing check comes with its fix.",
  states: {
    failing: { label: "Failing and warnings", covers: ["GET /health", "remedies", "skip is neutral"], render: () => page() },
    problems: { label: "Definition problems", covers: ["registry problems"], render: () => page({ problems: true }) },
    healthy: { label: "All healthy", badges: { health: 0 }, render: () => page({ allGood: true, checked: true }) },
    checking: { label: "Re-checking", render: () => page({ loading: true }) },
  },
});
