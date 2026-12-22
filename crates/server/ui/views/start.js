// First run (#47): find what is already here, check the AI tool, try a few starters on real data in
// shadow, and only then switch one on. One confirmation writes; nothing is sent. Progress lives in
// Hangar (`/api/setup`), never in this browser, so a half-done setup is offered again after a restart.

import { api, post } from "../api.js";
import { html, v, head, card, btn, pill, check, alert, code, lnk, steps, ring, checkRing, skelCards } from "../components.js";
import { layout, load, toast } from "../page.js";
import { onChange } from "../live.js";
import { setCrumbs } from "../shell.js";
import { record } from "../friction.js";
import { navigate } from "../router.js";

const TONE = { ready: "ok", unchecked: "ok", blocked: "bad", skipped: "bad", signed_out: "warn", missing: "" };
const ORDER = { find: 0, check: 1, write: 1, try: 2, done: 3 };
const LEDE = "Hangar looks at what you already have, checks your AI tool, and tries a few starters on your real data. You confirm once; nothing is switched on or sent until you say so.";

const found = (tone, what, why, right = "", off = false) =>
  html`<div class="setup-row${off ? " off" : ""}">${ring(tone)}<div class="what"><b>${what}</b><span class="why">${why}</span></div><span>${right}</span></div>`;

function toolRow(t, proposed) {
  const why = {
    ready: `checked${t.version ? ` · version ${t.version}` : ""}`,
    unchecked: `signed in${t.version ? ` · version ${t.version}` : ""} · its safety check runs when you confirm`,
    signed_out: t.reason || "not signed in",
    missing: "not installed",
  }[t.state] || t.reason || t.state;
  const right = t.id === proposed ? pill(t.default ? "stays the default" : "will be the default", "ok")
    : t.state === "blocked" || t.state === "skipped" ? pill("passed over", "bad")
    : t.state === "signed_out" ? pill("not signed in", "warn") : "";
  return found(TONE[t.state] ?? "", t.name, why, right, t.id !== proposed);
}

function foundCard(d) {
  const gh = { signed_in: ["ok", "signed in · Hangar runs a few fixed read-only gh commands with your login; the token is never stored", pill("read only")], signed_out: ["warn", "found, not signed in: run gh auth login", pill("not signed in", "warn")], missing: ["", "not installed", ""] }[d.gh];
  return card({
    icon: "search", title: "Found on this machine", aside: "nothing has been changed",
    body: html`${d.tools.map((t) => toolRow(t, d.proposed))}
      ${found(gh[0], "GitHub CLI", gh[1], gh[2], d.gh !== "signed_in")}
      ${d.connectors.map((c) => found("ok", c.name, "connected in your Claude account · starters may search and read it, never send", pill("read only")))}`,
  });
}

function startersCard(list) {
  return card({
    icon: "bot", title: "Starters", aside: "each tries itself on your real data before it is switched on",
    body: html`<div class="pad stack">${list.map((s) => html`<div class="setup-pick">${check(html`<b>${s.name}</b>`, true, { a: { "data-starter": s.id } })}<span class="why">${s.summary} <span class="muted">Needs ${s.needs === "gh" ? "gh" : s.needs}.</span></span></div>`)}</div>`,
    note: "Read-only, paused, capped at $5 a month, and each drafts only a note to yourself. The try is a shadow run: nothing it drafts is saved or sent.",
  });
}

function findBody(d, skipped) {
  const tool = d.tools.find((t) => t.id === d.proposed);
  const lost = skipped.map((k) => alert(`${d.tools.find((t) => t.id === k.tool)?.name || k.tool} was passed over.`, html`${k.reason}. Nothing was written and nothing was tried. Fix it on the ${lnk("AI tools", "#/agents")} page, or use the next tool found.`, "bad"));
  if (!tool) {
    return html`${lost}${alert("No AI tool is signed in on this machine.", "Hangar can try itself without one, offline, on a demo home.", "warn")}
      ${foundCard(d)}
      ${card({ icon: "play", title: "Try the offline demo", aside: "needs no account", body: html`<div class="pad stack"><div>A demo home with fake tools: runs, drafts and findings, without calling any AI service or touching your files.</div>${code("hangar test", { lang: "text" })}</div>`, note: "Installing an AI tool is yours to do; when you have, this page finds it." })}
      <div class="setup-go">${btn("Check again", { icon: "refresh", data: { again: 1 } })}${btn("Not now", { kind: "quiet", data: { dismiss: 1 } })}</div>`;
  }
  const n = d.starters.length;
  const label = n ? `Use ${tool.name} and set up ${n} starter${n === 1 ? "" : "s"}` : `Use ${tool.name} as the default`;
  return html`${lost}${foundCard(d)}
    ${n ? startersCard(d.starters) : alert("No starter fits yet.", html`Starters read GitHub or Gmail. Sign in to the GitHub CLI (<code>gh auth login</code>) or connect Gmail in your Claude account, then press Check again.`, "info")}
    <div class="setup-go">${btn(label, { kind: "primary", icon: "check", data: { go: tool.id } })}${n ? "" : btn("Check again", { icon: "refresh", data: { again: 1 } })}${btn("Not now", { kind: "quiet", data: { dismiss: 1 } })}<span class="muted">One confirmation. Hangar checks the tool's safety first, then writes the starters paused. Nothing is switched on.</span></div>`;
}

function trialRow(s) {
  const t = s.trial;
  const running = !t && !s.tried && !s.note;
  const state = t ? (t.ran && s.tried?.good ? "ready" : "failed") : s.tried ? (s.tried.good ? "ready" : "failed") : "waiting";
  const right = { waiting: pill(running ? "waiting" : "waiting"), ready: pill("first draft ready", "ok"), failed: pill("could not try", "bad") }[state];
  const draft = (x) => html`<div class="shadow-draft"><div class="tag-line"><span class="mono">${s.id}</span> · shadow draft · ${x.action === "note-to-self" ? "a note to you" : x.action} · not saved, never sent</div><div class="draft-text">${x.body}</div></div>`;
  return html`<div class="setup-try" data-trial="${s.id}">
    <div class="setup-row">${state === "ready" ? ring("ok") : state === "failed" ? ring("bad") : ring("", "hollow")}<div class="what"><b>${s.name}</b><span class="why">${s.summary}</span></div><span>${right}</span></div>
    ${t && t.drafts.length ? html`<div class="pad">${t.drafts.map(draft)}</div>` : ""}
    ${t && state === "ready" && !t.drafts.length ? html`<div class="pad muted">${t.summary || "It finished and proposed no draft."}</div>` : ""}
    ${state === "failed" && (t?.why || s.note) ? html`<div class="pad muted">${t?.why || s.note} It was written paused; open it in Automations to look.</div>` : ""}
    ${!t && s.tried?.good ? html`<div class="pad muted">It was tried (${s.tried.drafts} draft${s.tried.drafts === 1 ? "" : "s"}); Hangar restarted since, so run it from Automations to see the draft again.</div>` : ""}
    ${s.written && state !== "waiting" ? html`<div class="pad setup-on">${s.on ? pill("switched on", "ok") : btn("Switch on", { kind: "primary", cls: "sm", icon: "play", data: { on: s.id } })}${btn("Open it", { cls: "sm", icon: "bot", href: `#/automations/${s.id}` })}${s.on ? "" : html`<span class="muted">It stays paused until you do.</span>`}</div>` : ""}
  </div>`;
}

function progressBody(sv) {
  const checking = sv.step === "check" || sv.step === "find";
  const tried = sv.starters.filter((s) => s.tried).length;
  const aside = sv.step === "done" ? `${sv.starters.filter((s) => s.tried?.good).length} first draft(s), nothing sent` : `${tried} of ${sv.starters.length} tried · one at a time`;
  return html`${checking ? card({
      icon: "shield", title: "Checking the tool", aside: "Verify safety · about a minute",
      body: html`<div class="checks"><div class="check-row">${checkRing("skip")}<span class="lab">Verify safety</span><span class="det"><span class="muted">checking…</span></span></div></div>`,
      note: "The same check as the AI tools page. Nothing is written until it passes; a tool that fails is passed over and the next is offered.",
    }) : ""}
    ${sv.starters.length && !checking ? card({ icon: "flask", title: "First drafts", aside, body: sv.starters.map(trialRow),
      note: "A try uses the same private copy as New… from an example: the starter is not in the live definitions while it runs, and a try is cancelled if you leave." }) : ""}
    ${sv.step === "done" ? html`<div class="setup-go">${btn("Done for now", { kind: "quiet", data: { leave: 1 } })}<span class="muted">The starters stay in Automations, paused, if you leave.</span></div>` : ""}`;
}

export async function renderStart(host) {
  setCrumbs(["Work", "Set up"]);
  const { detail } = layout(host, "canvas");
  let det = null;
  let confirmed = false;
  let dismissed = false;
  let last = null;

  const draw = async (fresh = false) => {
    const sv = await api("/setup");
    last = sv;
    const active = sv.running || (sv.state === "open" && sv.step !== "find") || sv.state === "done";
    if (!active && (fresh || !det)) det = await post("/setup/detect");
    const cur = ORDER[sv.step] ?? 0;
    const bar = steps([["Find", cur > 0 ? "done" : "cur", 1], ["Check", cur > 1 ? "done" : cur === 1 ? "cur" : "", 2], ["Try", cur > 2 ? "done" : cur === 2 ? "cur" : "", 3], ["Switch on", cur === 3 ? "cur" : "", 4]]);
    const resume = sv.interrupted ? alert(`Setup stopped at ${sv.step === "write" ? "writing the starters" : sv.step}.`, "Hangar restarted before it finished. Pick up from there.", "warn", btn("Continue", { kind: "primary", cls: "sm", icon: "play", data: { resume: 1 } })) : "";
    const body = active ? progressBody(sv) : findBody(det, sv.skipped);
    detail.innerHTML = v(html`<div class="setup">${head("Set up Hangar", ["about two minutes", "nothing is switched on or sent"], LEDE)}${bar}${resume}${body}</div>`);
    wire();
  };

  const guarded = (b, fn) => async () => {
    b.disabled = true;
    try { await fn(); } catch (e) { toast(e.message, "bad"); b.disabled = false; }
    draw();
  };

  function wire() {
    detail.querySelectorAll("[data-go]").forEach((b) => (b.onclick = guarded(b, async () => {
      const starters = [...detail.querySelectorAll("[data-starter]")].filter((c) => c.checked).map((c) => c.dataset.starter);
      confirmed = true;
      await post("/setup/start", { tool: b.dataset.go, starters });
    })));
    detail.querySelectorAll("[data-again]").forEach((b) => (b.onclick = async () => { b.disabled = true; await draw(true); }));
    detail.querySelectorAll("[data-resume]").forEach((b) => (b.onclick = guarded(b, () => { confirmed = true; return post("/setup/resume"); })));
    detail.querySelectorAll("[data-dismiss]").forEach((b) => (b.onclick = guarded(b, async () => { dismissed = true; await post("/setup/dismiss"); navigate("#/overview"); })));
    detail.querySelectorAll("[data-leave]").forEach((b) => (b.onclick = () => navigate("#/overview")));
    detail.querySelectorAll("[data-on]").forEach((b) => (b.onclick = guarded(b, async () => {
      await post(`/setup/starters/${b.dataset.on}/on`);
      toast("Switched on", "ok");
    })));
  }

  await load(detail, () => draw(), { skel: skelCards(3), what: "setup" });
  const stop = onChange(["setup", "registry", "agents"], () => { if (last?.running || last?.state === "open") draw().catch(() => {}); }, 300);
  return {
    teardown() {
      stop();
      // Left without confirming anything: where setup was abandoned (ids only).
      if (!confirmed && !dismissed && last && last.state === "new") record("setup.abandoned", { element: "find" });
    },
  };
}
