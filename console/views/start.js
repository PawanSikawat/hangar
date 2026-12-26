import { view, layout, top, html, head, card, btn, pill, check, alert, code, lnk, steps, ring, checkRing, toasts, skelCards } from "../mock.js";

// #47: the first-run page. Find what is already here, check the AI tool, try a few starters on real
// data in shadow, and only then switch one on. One confirmation writes; nothing is sent.

const STARTERS = [
  { id: "first-pr-digest", name: "PR digest", needs: "gh", text: "Your open pull requests, grouped, with what has gone quiet.", draft: "3 open pull requests in 2 repositories. lumen#4711 has had no update for 9 days; the other two moved this week." },
  { id: "first-review-queue", name: "Review queue", needs: "gh", text: "The pull requests waiting for your review, oldest first.", draft: "2 waiting on you: lumen#4688 (7 days, large) then client#212 (2 days)." },
  { id: "first-mail-digest", name: "Mail digest", needs: "Gmail", text: "Unread mail that looks like it needs an answer. It reads and never replies.", draft: "4 unread threads look like they need an answer; 1 asks for a reply by Friday." },
];

/** A row of what was found: a ring, what and why, and where it leaves the owner. */
const found = (tone, what, why, right = "", off = false) =>
  html`<div class="setup-row${off ? " off" : ""}">${ring(tone)}<div class="what"><b>${what}</b><span class="why">${why}</span></div><span>${right}</span></div>`;

const proposal = (codex = "not installed") => card({
  icon: "search", title: "Found on this machine", aside: "nothing has been changed",
  body: html`
    ${found("ok", "Claude Code", "signed in (subscription) · version 2.4.0", pill("will be the default", "ok"))}
    ${found("", "Codex", codex, "", true)}
    ${found("warn", "Antigravity", "found, not signed in: run agy login to use it", pill("not signed in", "warn"), true)}
    ${found("ok", "GitHub CLI", "signed in · Hangar runs a few fixed read-only gh commands with your login; the token is never stored", pill("read only"))}
    ${found("ok", "Gmail", "connected in your Claude account · starters may search and read it, never send", pill("read only"))}`,
});

// #88 R06-F008: the monthly cap holds only where the tool reports what a run spent (Claude Code); on Codex and
// Antigravity the note names the limit that does hold, the 15-minute run.
const capNote = (tool = "Claude Code") => tool === "Claude Code"
  ? "Read-only, paused, capped at $5 a month, and each drafts only a note to yourself. The try is a shadow run: nothing it drafts is saved or sent."
  : `Read-only, paused, stopped after 15 minutes a run (${tool} does not report what a run spends, so no monthly cap applies), and each drafts only a note to yourself. The try is a shadow run: nothing it drafts is saved or sent.`;

const startersCard = (ticked = [true, true, true], list = STARTERS, tool = "Claude Code") => card({
  icon: "bot", title: "Starters", aside: "each tries itself on your real data before it is switched on",
  body: html`<div class="pad stack">${list.map((s, i) => html`<div class="setup-pick">${check(html`<b>${s.name}</b>`, ticked[i])}<span class="why">${s.text} <span class="muted">Needs ${s.needs}.</span></span></div>`)}</div>`,
  note: capNote(tool),
});

const confirmBar = (label = "Use Claude Code and set up 3 starters") =>
  html`<div class="setup-go">${btn(label, { kind: "primary", icon: "check", kbd: "↵" })}${btn("Not now", { kind: "quiet" })}<span class="muted">One confirmation. Hangar checks the tool's safety first, then writes the starters paused. Nothing is switched on.</span></div>`;

const trial = (s, state) => {
  const right = { waiting: pill("waiting"), trying: pill("trying on your real data…", "info"), ready: pill("first draft ready", "ok"), failed: pill("could not try", "bad") }[state];
  return html`<div class="setup-try">
    <div class="setup-row">${state === "ready" ? ring("ok") : state === "failed" ? ring("bad") : ring("", "hollow")}<div class="what"><b>${s.name}</b><span class="why">${s.text}</span></div><span>${right}</span></div>
    ${state === "ready" ? html`<div class="pad"><div class="shadow-draft"><div class="tag-line"><span class="mono">${s.id}</span> · shadow draft · a note to you · not saved, never sent</div><div>${s.draft}</div></div></div>` : ""}
    ${state === "ready" ? html`<div class="pad setup-on">${btn("Switch on", { kind: "primary", cls: "sm", icon: "play" })}<span class="muted">It stays paused until you do.</span></div>` : ""}
    ${state === "failed" ? html`<div class="pad muted">gh could not read your pull requests: it answered "HTTP 401". It was written paused; open it to look, or run gh auth login and try again.</div>` : ""}
  </div>`;
};

const tryCard = (states, aside) => card({
  icon: "flask", title: "First drafts", aside, body: STARTERS.map((s, i) => trial(s, states[i])),
  note: "A try uses the same private copy as New… from an example: the starter is not in the live definitions while it runs, and a try is cancelled if you leave.",
});

const checkCard = (state) => card({
  icon: "shield", title: "Checking Claude Code", aside: state === "running" ? "Verify safety · about a minute" : "passed",
  body: html`<div class="checks">
    ${["A write outside the run is refused", "An unlisted host is unreachable", "Hangar's API is unreachable", "Secrets stay out of reach"].map((l, i) => html`<div class="check-row">${checkRing(state === "running" ? (i < 2 ? "pass" : "skip") : "pass")}<span class="lab">${l}</span><span class="det">${state === "running" && i >= 2 ? html`<span class="muted">checking…</span>` : "enforced"}</span></div>`)}
  </div>`,
  note: "The same check as the AI tools page. Nothing is written until it passes; a tool that fails is passed over and the next is offered.",
});

function page({ mode = "find", loading = false } = {}) {
  top(["Work", "Set up"]);
  const { detail } = layout("canvas");
  if (loading) { detail(skelCards(3)); return; }
  const cur = { find: 0, "tool-failed": 0, "no-tool": 0, "no-starters": 0, "foreign-cpu": 0, resume: 1, checking: 1, trying: 2, done: 3, "done-failed": 3 }[mode];
  const bar = steps([["Find", cur > 0 ? "done" : "cur", 1], ["Check", cur > 1 ? "done" : cur === 1 ? "cur" : "", 2], ["Try", cur > 2 ? "done" : cur === 2 ? "cur" : "", 3], ["Switch on", cur === 3 ? "cur" : "", 4]]);
  const lede = "Hangar looks at what you already have, checks your AI tool, and tries a few starters on your real data. You confirm once; nothing is switched on or sent until you say so.";
  const body = {
    find: html`${proposal()}${startersCard()}${confirmBar()}`,
    "tool-failed": html`${alert("Claude Code failed its safety check, so Hangar passed it over.", html`A write outside the run folder succeeded. Nothing was written and nothing was tried. Fix it on the ${lnk("AI tools", "#")} page, or use the next tool found.`, "bad")}
      ${card({ icon: "search", title: "Found on this machine", aside: "nothing has been changed", body: html`
        ${found("bad", "Claude Code", "failed its safety check: a write outside the run folder succeeded", pill("passed over", "bad"), true)}
        ${found("ok", "Codex", "signed in · version 0.178.0", pill("will be the default", "ok"))}
        ${found("ok", "GitHub CLI", "signed in · fixed read-only commands only", pill("read only"))}
        ${found("", "Gmail", "starters that read Gmail need Claude Code, which could not be used", pill("not offered"), true)}` })}
      ${startersCard([true, true], STARTERS.slice(0, 2), "Codex")}${confirmBar("Use Codex and set up 2 starters")}`,
    "no-tool": html`${alert("No AI tool is signed in on this machine.", "Hangar can try itself without one, offline, on a demo home.", "warn")}
      ${card({ icon: "search", title: "Found on this machine", aside: "nothing has been changed", body: html`
        ${found("", "Claude Code", "not installed", "", true)}${found("", "Codex", "not installed", "", true)}${found("", "Antigravity", "not installed", "", true)}${found("ok", "GitHub CLI", "signed in", pill("read only"))}` })}
      ${card({ icon: "play", title: "Try the offline demo", aside: "needs no account", body: html`<div class="pad stack"><div>A demo home with fake tools: runs, drafts and findings, without calling any AI service or touching your files.</div>${code("hangar test", { lang: "text" })}</div>`, note: "Installing an AI tool is yours to do; when you have, this page finds it." })}
      <div class="setup-go">${btn("Check again", { icon: "refresh" })}${btn("Not now", { kind: "quiet" })}</div>`,
    "foreign-cpu": html`${proposal("`codex` cannot run on this machine: it is built for x86_64 and this machine is aarch64 (no build for this machine's CPU)".replaceAll("`", ""))}${startersCard()}${confirmBar()}`,
    "no-starters": html`${proposal()}
      ${alert("No starter fits yet.", html`Starters read GitHub or Gmail. Sign in to the GitHub CLI (<code>gh auth login</code>) or connect Gmail in your Claude account, then press Check again. Meanwhile Hangar can still set Claude Code as the default.`, "info")}
      <div class="setup-go">${btn("Use Claude Code as the default", { kind: "primary", icon: "check" })}${btn("Check again", { icon: "refresh" })}${btn("Not now", { kind: "quiet" })}</div>`,
    resume: html`${alert("Setup stopped at Check.", "Hangar restarted while it was checking Claude Code. Nothing had been written yet. Pick up from there.", "warn", btn("Continue", { kind: "primary", cls: "sm", icon: "play" }))}${checkCard("running")}`,
    checking: html`${checkCard("running")}${startersCard()}`,
    trying: html`${tryCard(["ready", "trying", "waiting"], "1 of 3 tried · one at a time")}`,
    done: html`${tryCard(["ready", "ready", "ready"], "3 first drafts, nothing sent")}<div class="setup-go">${btn("Done for now", { kind: "quiet" })}<span class="muted">The starters stay in Automations, paused, if you leave.</span></div>`,
    "done-failed": html`${tryCard(["ready", "failed", "ready"], "2 first drafts · 1 could not be tried")}<div class="setup-go">${btn("Try the Review queue again", { icon: "refresh" })}${btn("Done for now", { kind: "quiet" })}</div>`,
  }[mode];
  detail(html`<div class="setup">${head("Set up Hangar", ["about two minutes", "nothing is switched on or sent"], lede)}${bar}${body}</div>`);
}

view("start", {
  label: "First run", icon: "play", nav: "overview", shape: "canvas", summary: "Find, check and try before switching on (#47).",
  states: {
    default: { tall: true, label: "Found: what Hangar sees, one confirmation", covers: ["POST /setup/detect (proposals only)", "tools, gh, connectors", "starters that fit", "POST /setup/start"], render: () => page() },
    checking: { tall: true, label: "Checking the tool: Verify safety, with progress", covers: ["setup step check", "agent_ready before any write"], render: () => page({ mode: "checking" }) },
    trying: { tall: true, label: "Trying the starters in shadow, one at a time", covers: ["setup step try", "shadow_trial_of (#48)", "trial_gate"], render: () => page({ mode: "trying" }) },
    done: { tall: true, label: "First drafts shown, everything still paused", covers: ["shadow drafts", "POST /setup/starters/:id/on", "friction: first good try"], render: () => page({ mode: "done" }) },
    "done-failed": { tall: true, label: "One starter could not be tried: its reason, the others still shown", covers: ["Tried { ran, good }", "note per starter"], render: () => page({ mode: "done-failed" }) },
    "tool-failed": { tall: true, label: "A tool failed its check: shown with the reason, the next one offered", covers: ["skipped tool with its reason", "next tool proposed", "connector starters need Claude Code", "cap note names the limit that holds on Codex (#88 R06-F008)"], render: () => page({ mode: "tool-failed" }) },
    "no-tool": { tall: true, label: "No AI tool at all: the offline demo", covers: ["offline_demo", "hangar test"], render: () => page({ mode: "no-tool" }) },
    "no-starters": { tall: true, label: "A tool but nothing to start from", covers: ["no gh and no connector", "no starter offered"], render: () => page({ mode: "no-starters" }) },
    "foreign-cpu": { tall: true, label: "A tool built for another CPU: not installed, with the reason (#52)", covers: ["ToolFinding.reason for a missing tool", "cannot run on this machine"], render: () => page({ mode: "foreign-cpu" }) },
    resume: { tall: true, label: "Resumed after a restart, from the step where it stopped", covers: ["Progress in Hangar's own state", "POST /setup/resume", "friction: setup.abandoned"], render: () => page({ mode: "resume" }) },
    loading: { label: "Looking…", render: () => page({ loading: true }) },
    error: { tall: true, label: "Setting up failed: the reason, and where to retry", render: () => { page({ mode: "tool-failed" }); toasts([["Could not set Codex as the default: automation example-review needs Claude Code", "bad"]]); } },
  },
});
