// Automations: each one with everything it links (skills, knowledge,
// guidelines, connectors, actions), what it may do, its health and its runs.

import { showSendAfter } from "../send-after-card.js";
import { startTalk, keptTalks, pickUp, discardTalk, capNote } from "../talk.js";
import { api, post } from "../api.js";
import { record } from "../friction.js";
import {
  html, raw, v, row, dhead, head, card, btn, input, empty, alert, skelRows, skelCards, skelDetail, tbl, pill, tag, lnk, label, meta, chip,
  checkRing, checkPill, runPill, field, checkRows, failingChecks, ticks, select, code, grid, kv, diff, check,
} from "../components.js";
import { descLine } from "../describe.js";
import { applyGrant } from "../grants.js";
import { fixProblem } from "../fix.js";
import { loadOffers, offersBlock, wireOffers } from "../skipoffer.js";
import { showHistory } from "../history.js";
import { latestAsk } from "../redraw.js";
import { openChangeBox, restoreChangeBox, lastChangeCard, wireUndo } from "../change.js";
import { showShare, isShare, shareRow } from "../share.js";
import { exportFlow, pickFile, wireDrop, showImportCard } from "../import.js";
import { showScope } from "../scope.js";
import { showLimits } from "../limits.js";
import { showWhy } from "../why.js";
import { changeSetting, keepSetting, undoSetting, isReminder, isModel, isGrant, isLimit, isAutopilot, isRoutine, routineLines, routineCost, routineCap, routineAfter, routineNext, settingQuestion, bindSettings } from "../suggest.js";
import { layout, load, patch, hashFor, ago, dialog, toast, pageKeys, setQuery } from "../page.js";
import { put } from "../api.js";
import { onChange } from "../live.js";
import { setCrumbs } from "../shell.js";
import { md } from "../md.js";
import { fmtIn } from "../utils.js";
import { tagQuery, filterDefs, renderFilterBar, noMatch, wireNoMatch, tagLine, tagHref } from "../tags.js";

const POLICY_TONE = { auto: "warn", approve: "ok", never: "" };
const AGENT_NAME = { claude: "Claude Code", codex: "Codex", antigravity: "Antigravity" };
/** The tool an automation runs on, as people say it. */
const agentOf = (a) => (a.broken ? "" : AGENT_NAME[a.agent] || (a.executor === "command" ? "script" : a.executor));
const FOLD = raw('<svg class="i" viewBox="0 0 24 24"><path d="M6 9l6 6 6-6"/></svg>');

/** The "AI tool" strip: which tool each automation runs on, as a filter (`?agent=`). */
function agentBar(list, selected) {
  const n = new Map();
  for (const a of list) if (!a.broken) n.set(agentOf(a), (n.get(agentOf(a)) || 0) + 1);
  if (n.size < 2 && !selected) return "";
  return html`<div class="tagbar" data-agentbar="1"><span class="tb-l">AI tool</span>${[...n].map(([name, c]) => html`<button type="button" class="tagf${selected === name ? " on" : ""}" data-agentf="${name}" aria-pressed="${String(selected === name)}">${name}<span class="n">${c}</span></button>`)}${selected ? html`<button type="button" class="tb-clear" data-agentclear="1">Clear</button>` : ""}</div>`;
}

/** One row of the AI tool card: can this tool run the automation, and is it ready to. */
function toolRow(t) {
  const [st, why] = !t.compatible
    ? ["fail", `cannot run it: it ${t.reasons[0]}`]
    : !t.ready
      ? [t.current ? "fail" : "warn", t.blockers[0] || "not ready"]
      : t.current ? ["pass", "runs it now"] : ["pass", "can run it"];
  return html`<div class="check-row">${checkRing(st)}<span class="lab">${t.name}</span><span class="det">${ticks(why)}${t.compatible && !t.ready ? html` · ${lnk("AI tools", "#/agents")}` : ""}</span></div>`;
}

/** The Lifecycle card: what one case is, when it is done, what happens in between. */
function lifecycleCard(a) {
  const l = a.spec.lifecycle;
  const event = a.trigger.kind === "event";
  if (!l) {
    const example = event
      ? "lifecycle:\n  case: one pull-request thread\n  done_when: the [MERGED] mail arrives\n  close: { title: '\\[MERGED\\]' }\n  on_update: follow_up\n  stale_after_days: 14"
      : "lifecycle: single";
    return card({ icon: "case", title: "Lifecycle", aside: html`<span class="warn">not described</span>`, body: html`<div class="pad stack"><span class="muted">Hangar cannot tell what one case of this automation is, or when it is done, so open cases never close on their own and nobody notices one that stalls. Add a <code>lifecycle:</code> block (the hangar-design skill asks you the questions).</span>${code(example, { lang: "yaml" })}</div>` });
  }
  if (l === "single") {
    return card({ icon: "case", title: "Lifecycle", aside: "single run", body: html`<div class="pad"><span class="muted">Each run is its own piece of work and is done when the run ends; action items it leaves stay open until you resolve them.</span></div>` });
  }
  const close = Object.entries(l.close && Object.keys(l.close).length ? l.close : a.spec.trigger.closes_case || {});
  return card({
    icon: "case", title: "Lifecycle",
    body: grid(2, [
      kv("One case", l.case),
      kv("Done when", l.done_when),
      kv("Closes on", html`${close.length ? html`a message with ${close.map(([f, re], i) => html`${i ? " and " : ""}${f} ~ <span class="mono">/${re}/</span>`)}, or ` : ""}a run that finds it done`),
      kv("New messages", l.on_update === "ignore" ? "nothing (recorded as seen)" : "a follow-up run that sees what earlier runs did"),
      kv("Open too long", l.stale_after_days ? `after ${l.stale_after_days} days, an action item for you` : "no limit"),
      kv("Deadlines", `a reminder and a required item ${a.spec.remind_before_hours || 6} h before one (remind_before_hours)`),
    ]),
    note: "Every run is told when its case is done, so a follow-up can close it with its reason.",
  });
}

const EVENT_DID = { seeded: ["skipped on first poll", ""], ran: ["opened a case", "ok"], follow_up: ["follow-up run", "info"], ignored: ["did not match", ""], closed: ["closed its case", "ok"], skipped: ["case closed or ignored", ""] };

/** Connector hosts the automation does not grant, each with an Add host fix. */
function hostFixes(report) {
  const missing = (report?.checks || []).filter((c) => c.id.startsWith("connector-host:") && c.status !== "pass");
  if (!missing.length) return "";
  return alert("A connector cannot reach its service from a run.", html`${missing.map((c) => html`<div>${c.detail}. ${btn(`Add host ${c.id.slice("connector-host:".length)}`, { cls: "sm", icon: "plus", data: { addhost: c.id.slice("connector-host:".length) } })}</div>`)}`, "warn");
}

/** Recent events: what Hangar did with each, and "Run on this" for the ones it did not run. */
function eventsCard(events) {
  if (!events.length) return card({ icon: "inbox", title: "Recent events", body: html`<div class="empty-line">No events seen yet.</div>` });
  return card({
    icon: "inbox", title: "Recent events", aside: `the last ${events.length}`,
    body: tbl(["When", "Event", "What Hangar did", ""], events.map((e) => [
      ago(e.seen_at),
      e.title || e.event_id,
      pill(...(EVENT_DID[e.outcome] || [e.outcome, ""])),
      ["seeded", "ignored"].includes(e.outcome) && e.event ? btn("Run on this", { cls: "sm", icon: "play", data: { runevent: e.event_id } })
        : e.run_id ? lnk("the run", `#/runs/${e.run_id}`) : e.case_id ? lnk("the case", `#/cases/${e.case_id}`) : "",
    ])),
    note: "On its first poll Hangar remembers what is already there without running it. Run on this opens a case as if the event were new, so later replies are followed.",
  });
}

/** What the automation's tool is told to allow, in its own terms. */
function confinementFold(a) {
  const c = a.confinement;
  const chips = (title, xs) => xs.length ? html`<div><small class="muted">${title}</small><div class="chipset" style="margin-top:6px">${xs.map((t) => chip(t, "mono"))}</div></div>` : "";
  const hosts = c.any_host ? ["any host (network: any)"] : c.hosts.length ? c.hosts : ["none"];
  const name = AGENT_NAME[c.agent] || "the command";
  const words = {
    claude: "Anything else is denied by Claude Code (permission mode dontAsk), except the read-only commands Claude Code itself treats as safe (such as whoami). Every shell command runs in its OS sandbox: writes only to the run folder and write grants, network only to the hosts above.",
    codex: "Codex runs every command in its OS sandbox, through an explicit permission profile: writes only to the run folder and the writable folders above (/tmp is not writable), no reads of the folders listed as never readable, network only to the hosts above. It cannot limit which programs run. Your own Codex config and rules are ignored.",
    antigravity: "Antigravity runs every command in its terminal sandbox: read_file folders are mounted read-only, write_file folders read-write, and only read_url hosts are reachable. Hangar never gives it command(…) rules, which would run outside the sandbox.",
  }[c.agent] || "A command executor runs as you, unconfined; it is your own script.";
  const summary = c.agent === "codex" ? `enforced by Codex's sandbox · ${c.flags.length} flags` : c.agent ? `enforced by ${name} · ${c.allow.length} allowed · ${c.deny.length} denied` : "not confined";
  return html`<details class="card fold"><summary class="h">${FOLD}<b>What the AI tool may do</b><span class="muted">${summary}</span></summary>
    <div class="pad stack">${chips(c.agent === "antigravity" ? "Rules (this run only)" : "Allowed tools and rules", c.allow)}${chips("Sandbox flags", c.flags)}${c.agent ? chips("Hosts its sandbox allows", hosts) : ""}${chips("Denied", c.deny)}${chips("Folders beyond the run", c.add_dirs)}
    ${c.agent && c.unreadable.length ? chips("Never readable (secret folders, Hangar's state, other runs)", [...c.unreadable.slice(0, 8), ...(c.unreadable.length > 8 ? [`+ ${c.unreadable.length - 8} more`] : [])]) : ""}
    ${c.secrets.length ? html`<div><small class="warn">Readable anyway (capabilities.secrets)</small><div class="chipset" style="margin-top:6px">${c.secrets.map((t) => chip(t, "mono warn"))}</div><div class="muted" style="margin-top:4px">A run that can read a credential can send it to any host it may reach. A Hangar-run tool avoids this.</div></div>` : ""}
    <span class="muted">${words}</span></div></details>`;
}

/** How an accepted rule did since (#14): a pill and the two rates, in words. */
const MEASURE = {
  measuring: ["measuring", "info", (m) => `${m.after.of} of 5 decisions on drafts written since; no new rule until it is judged`],
  kept: ["kept", "ok", (m) => `${m.after.as_written} of ${m.after.of} approved as written since, was ${m.before.as_written} of ${m.before.of}`],
  worse: ["worse", "bad", (m) => `${m.after.as_written} of ${m.after.of} approved as written since, was ${m.before.as_written} of ${m.before.of}: Revert suggested`],
  unknown: ["not enough to tell", "", (m) => `${m.before.of} decisions before it, ${m.after.of} since`],
  edited: ["edited by you", "", () => "the line is no longer in the file as Hangar wrote it"],
};

/** A rule for findings you drop (#78) is measured by items of that kind you make by hand. */
const BY_HAND = {
  measuring: (n) => `${n} item${n === 1 ? "" : "s"} made by hand since, of the kind you dropped; one rule is measured at a time`,
  kept: (n) => `${n} item${n === 1 ? "" : "s"} made by hand since, of the kind you dropped`,
  worse: (n) => `${n} items made by hand since, of the kind you dropped: Revert suggested`,
  unknown: (n) => `${n} made by hand since`,
  edited: () => "the line is no longer in the file as Hangar wrote it",
};

/** What the automation learned from your decisions on its drafts (#4), each accepted rule measured (#14). */
function learningCard(l, offers = []) {
  const decisions = l.as_written + l.edited + l.rejected;
  // You told Hangar not to suggest guideline rules here (#14 slice 13).
  const off = (l.skip || []).some((s) => s === "guideline.text" || s === "guideline");
  const worse = l.proposals.find((p) => p.measure?.outcome === "worse");
  const rows = l.proposals.map((p) => [
    pill(p.status === "accepted" && p.applied_by === "hangar" ? "applied by Hangar" : label(p.status), p.status === "pending" ? "info" : p.status === "accepted" ? "ok" : ""),
    html`${p.status === "pending" ? lnk(p.rule, `#/inbox/${p.id}`) : p.rule}${p.reason ? html`<div class="sub2">${p.status === "rejected" ? `“${p.reason}”` : p.reason}</div>` : ""}${p.measure && MEASURE[p.measure.outcome] ? html`<div class="sub2">${p.applied_by === "hangar" ? "after its evals all passed · " : ""}${pill(MEASURE[p.measure.outcome][0], MEASURE[p.measure.outcome][1])} ${p.by_hand != null ? BY_HAND[p.measure.outcome](p.by_hand) : MEASURE[p.measure.outcome][2](p.measure)}</div>` : ""}`,
    ago(p.created_at),
    p.status === "accepted" ? btn("Revert", { cls: "sm", icon: "refresh", data: { revert: p.id }, kind: p.measure?.outcome === "worse" ? "primary" : "" }) : "",
  ]);
  return card({
    icon: "sparkle", title: "Learning", aside: "from your decisions on its drafts",
    right: l.paused && !off ? btn("Propose again", { cls: "sm", icon: "refresh", data: { learn: "1" } }) : "",
    body: html`${offers.length ? html`<div id="skip-offers">${offersBlock(offers)}</div>` : ""}${l.blocked ? html`<div class="pad">${alert("Hangar cannot propose rules for it.", l.blocked, "warn")}</div>` : ""}${worse && worse.by_hand != null ? html`<div class="pad">${alert("You are creating items by hand that a learned rule should have stopped.", `Since you accepted “${worse.rule}”, you made ${worse.by_hand} items like the ones you dropped. Nothing was changed: Revert removes that line.`, "warn")}</div>` : worse ? html`<div class="pad">${alert("A learned rule made drafts worse.", `Since you accepted “${worse.rule}”, you approved ${worse.measure.after.as_written} of ${worse.measure.after.of} drafts as written, down from ${worse.measure.before.as_written} of ${worse.measure.before.of}. Nothing was changed: Revert removes that line.`, "warn")}</div>` : ""}${grid(2, [
      kv("Approved as written", l.rate == null ? html`<span class="muted">needs 10 decisions</span>` : `${l.as_written} of ${decisions}`, l.rate == null ? `${decisions} so far, in 30 days` : `${Math.round(l.rate * 100)}% in 30 days`),
      kv("Unused evidence", l.unused < l.needed ? `${l.unused} of ${l.needed}` : String(l.unused), l.unused < l.needed ? `a proposal after ${l.needed} edits or rejections` : "edits and rejections not yet learned from"),
    ])}
    ${rows.length ? tbl(["Status", "Rule", ["When", "nw"], ""], rows) : html`<div class="empty-line">No proposals yet.</div>`}`,
    note: l.auto && !off ? html`<span class="mono">analyse: { auto: low }</span>: ${l.auto.paused ? `Hangar applies nothing itself now: ${l.auto.paused}.` : "Hangar checks each rule it proposes with this automation's evals and applies it only when every eval passes with it and none is flaky."} Revert removes exactly that line, and Hangar then applies nothing itself here for 30 days.`
      : off ? html`You told Hangar not to propose guideline rules here (<span class="mono">analyse: skip</span>); accepted ones keep their Revert.` : l.paused ? "You rejected the last two proposals, so Hangar waits until you ask again." : html`Hangar proposes at most one rule a day. Accepted rules go into this automation's own <span class="mono">${l.file || "guidelines/learned.md"}</span>, one line each; Revert removes exactly that line.`,
  });
}

/** #14 slice 7: a cheaper model, checked by the automation's own evals. */
const OUTCOME = {
  suggest: (o) => html`<b>No difference found in ${o.informative} checks.</b> Sonnet cost ${o.percent}% less on them: about $${o.saving_per_run.toFixed(2)} a run (an estimate). It is suggested below.`,
  worse: (o) => alert("Keep opus.", `Sonnet failed ${o.evals.join(", ")}, which opus passes (and again on the repeat). It is not offered again until this automation or its evals change.`, "warn"),
  flaky: (o) => alert("Not proven.", `${o.evals.join(", ")} failed on sonnet, then passed: the check cannot tell. It is not offered again until this automation or its evals change.`, "warn"),
  not_cheaper: (o) => alert("Keep opus.", `No difference found, but sonnet cost only ${o.percent}% less: Hangar suggests it only from 20%.`, "info"),
  too_few: (o) => alert("Not enough evidence.", `Only ${o.informative} evals pass on opus; it takes 3. Fix or add evals, then check again.`, "info"),
  inconclusive: (o) => alert("Could not check.", `${o.why[0].toUpperCase()}${o.why.slice(1)}. Nothing changed; you can check again.`, "warn"),
};
function armCell(a) {
  if (!a) return html`<span class="muted">not run</span>`;
  return html`${a.passed ? html`<span class="ok">passed</span>` : html`<span class="bad">failed</span>`}${a.cost_usd != null ? ` · $${a.cost_usd.toFixed(2)}` : ""}${a.finished ? "" : html` · <span class="warn">stopped</span>`}<div class="sub2">${a.resolved || ""}</div>`;
}
/** #14 slice 15: sonnet tried beside the next real runs, for an automation with too few evals. */
const FROM_MODEL = "opus";
const PAIR = { same: ["same", "ok"], different: ["different", "warn"], not_informative: ["not informative: neither drafted or found anything", "muted"] };
function trialSide(x) {
  if (!x) return html`<span class="muted">waiting</span>`;
  const d = x.drafts.length ? `${x.drafts.length} draft${x.drafts.length === 1 ? "" : "s"}: ${x.drafts.join(", ")}` : "no drafts";
  return html`${d}<div class="sub2">${x.findings ? `${x.findings} finding${x.findings === 1 ? "" : "s"}` : "no findings"}${x.required_items ? ` · ${x.required_items} required item${x.required_items === 1 ? "" : "s"}` : ""}${x.cost_usd != null ? ` · $${x.cost_usd.toFixed(2)}` : ""}</div>`;
}
const TRIAL_OUTCOME = {
  suggest: (o) => html`<b>No difference found in ${o.informative} pairs</b> (counts and targets compared, not the words). Sonnet cost ${o.percent}% less on them: about $${o.saving_per_run.toFixed(2)} a run. Decide in the Inbox.`,
  different: (o) => alert(`Different on ${o.runs.length} of the pairs.`, "The world may have changed between a run and its twin, so Hangar does not call it worse: open both runs to compare. Nothing is suggested.", "warn"),
  not_cheaper: (o) => html`No difference found, but sonnet was only ${o.percent}% cheaper: nothing is suggested.`,
  too_few: (o) => html`Only ${o.informative} of its runs drafted or found anything with the same result, too few to tell. Nothing is suggested.`,
  inconclusive: (o) => alert("Could not tell.", `${o.why}. Nothing changed; you can try again.`, "warn"),
};
function trialSection(m) {
  const t = m.trial;
  const running = t?.trial.status === "running";
  const rows = (t?.pairs || []).map((p) => [
    html`${lnk(p.title || "a run", `#/runs/${p.real_run}`)}<div class="sub2">${p.trigger || ""} · ${ago(p.at, " ago")}</div>`,
    trialSide(p.real),
    html`${p.twin_run ? html`<div>${lnk("twin", `#/runs/${p.twin_run}`)}</div>` : ""}${trialSide(p.twin)}`,
    p.verdict ? html`<span class="${PAIR[p.verdict][1]}">${PAIR[p.verdict][0]}</span>` : p.state === "discarded" ? html`<span class="muted">not counted</span>` : html`<span class="muted">running…</span>`,
  ]);
  const table = rows.length ? tbl(["Real run", `On ${FROM_MODEL}`, `Twin on ${t.trial.model}`, ""], rows) : "";
  const tripped = t?.trial.reason?.startsWith("sonnet followed");
  const ended = t && !running ? (t.trial.status === "stopped"
    ? alert(`The trial stopped: ${t.trial.reason}.`, tripped ? "The real run was not affected and the automation is not held." : "Nothing was suggested; you can try again.", tripped ? "bad" : "warn")
    : t.trial.outcome ? TRIAL_OUTCOME[t.trial.outcome.kind](t.trial.outcome) : "") : "";
  const o = m.trial_offer;
  const offer = o ? html`<div class="pad"><div>This automation has too few evals that check more than the run's status for Hangar to check <b>${o.to}</b> with them. It can try ${o.to} <b>beside its next real runs</b>: after each run ends, the same input runs again on ${o.to} as an eval run, which sends nothing and makes no draft, item or case. Hangar compares what both produced, and suggests ${o.to} only after 3 pairs where something was drafted or found came out the same, and it cost at least 20% less.</div><div class="tune-btns" style="margin-top:10px">${btn(`Try ${o.to} beside its runs…`, { cls: "sm", icon: "flask", data: { trialstart: "1" } })}</div></div>` : "";
  return html`${ended ? html`<div class="pad">${ended}</div>` : ""}${table}${running ? html`<div class="pad muted">Waiting for its next run. A real run is never changed; its twin runs after it ends. ${t.informative} of ${t.wanted} informative pairs so far.</div>` : ""}${offer}`;
}
async function startTrial(a, offer) {
  const d = await dialog(`Try ${offer.to} beside ${a.name}'s runs?`, html`<div>After each of its next real runs, Hangar runs the same input on ${offer.to} as an eval run: <b>at most ${offer.twins} twins, about $${offer.bound_usd.toFixed(2)}</b> at its $${offer.cap_usd.toFixed(2)} per-run cap, counted against this month.</div><ul class="plain"><li>Its real runs stay on ${offer.from} and are never changed.</li><li>A twin sends nothing and makes no draft, item or case.</li><li>${offer.to} is suggested only after 3 informative pairs came out the same, and at least 20% cheaper.</li></ul>`,
    html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Start", { kind: "primary", icon: "flask", data: { act: "yes" } })}`, { icon: "flask" });
  if (d?.act !== "yes") return false;
  try { await post(`/automations/${a.id}/model/trial`); toast(`Trying ${offer.to} beside its next runs`, "info"); return true; } catch (e) { toast(e.message, "bad"); return false; }
}

function modelCard(m) {
  if (!m.offer && !m.why_not && !m.latest && !m.trial_offer && !m.trial) return "";
  if (!m.offer && (m.trial_offer || m.trial?.trial.status === "running" || (m.trial && !m.latest))) {
    const running = m.trial?.trial.status === "running";
    const why = !m.trial_offer && m.why_not && !running ? html`<div class="pad muted">Not offered again: ${m.why_not}.</div>` : "";
    return card({ icon: "sparkle", title: "A cheaper model", id: "trial-card",
      aside: running ? `trying ${m.trial.trial.model}: ${m.trial.informative} of ${m.trial.wanted} informative pairs` : "tried beside its runs, only when you ask",
      right: running ? btn("Stop", { cls: "sm", icon: "x", data: { trialstop: "1" } }) : "",
      body: html`${trialSection(m)}${why}`,
      note: html`Twins are eval runs on its own grants, with connectors at read: offered only when it can act through drafts alone (no programs beyond the baseline, no writable folders, no hosts, no Hangar-run tools). At most ${m.trial?.max_twins || m.trial_offer?.twins || 6} twins, one at a time, for 14 days; a change to the automation stops it.` });
  }
  const l = m.latest;
  const running = l && l.set.status === "running";
  const rows = l ? l.evals.map((e) => [html`<b>${e.name}</b><div class="sub2">${e.checks.slice(0, 3).join(" · ")}</div>`, armCell(e.control), html`${armCell(e.candidate)}${e.repeat ? html`<div class="sub2">repeat: ${e.repeat.passed ? "passed" : "failed"}</div>` : ""}`]) : [];
  const offer = m.offer ? html`<div class="pad">Check whether <b>${m.offer.to}</b> does as well as <b>${m.offer.from}</b> on its ${m.offer.evals} evals. Hangar suggests ${m.offer.to} only if no eval that passes on ${m.offer.from} fails on it, and it costs at least 20% less.<div class="tune-btns" style="margin-top:10px">${btn(`Check ${m.offer.to}…`, { cls: "sm", icon: "flask", data: { modelcheck: "1" } })}</div></div>` : "";
  const why = !m.offer && m.why_not && !running ? html`<div class="pad muted">Not offered: ${m.why_not}.</div>` : "";
  return card({ icon: "sparkle", title: "A cheaper model", id: "model-card", aside: running ? `checking ${l.set.candidate_model}: ${l.set.results.length} of ${l.total} evals` : "checked by its evals, only when you ask",
    body: html`${l ? tbl(["Eval", "Current model", "Candidate"], rows) : ""}${l?.outcome ? html`<div class="pad">${OUTCOME[l.outcome.kind](l.outcome)}</div>` : ""}${offer}${why}`,
    note: html`Only <span class="mono">model</span> inside <span class="mono">executor:</span> changes, when you click Change. Sonnet is an alias: it follows Anthropic's current Sonnet. Evals cover what they check: tone and kinds of input they do not include are not covered.` });
}
async function checkModel(a, offer) {
  const d = await dialog(`Check ${offer.to} for ${a.name}?`, html`<div>Each of its ${offer.evals} evals runs on ${offer.from} and on ${offer.to}, and a failing ${offer.to} run once more: <b>at most ${offer.runs} runs, about $${offer.bound_usd.toFixed(2)}</b> at its per-run cap, counted against this month. Real eval runs usually cost far less. Claude Code checks a cap between turns, so a run can go a little past it.</div><ul class="plain"><li>Nothing is sent, and no draft, item or case is made.</li><li>${offer.to} is suggested only if it is no worse on any eval that passes on ${offer.from}, and at least 20% cheaper.</li></ul>`,
    html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Check", { kind: "primary", icon: "flask", data: { act: "yes" } })}`, { icon: "flask" });
  if (d?.act !== "yes") return false;
  try { await post(`/automations/${a.id}/model/check`); toast(`Checking ${offer.to} with its evals`, "info"); return true; } catch (e) { toast(e.message, "bad"); return false; }
}

/** An applied model change, since: decisions and cost per run. */
function modelSince(x, when) {
  const m = x.model_measure;
  if (!m) return `applied ${when}`;
  const ap = m.approvals;
  const cost = m.cost_after != null ? ` · $${m.cost_after.toFixed(2)} a run${m.cost_before != null ? ` (was $${m.cost_before.toFixed(2)})` : ""}` : "";
  const worse = ap.outcome === "worse" ? html` · <span class="bad">fewer drafts approved as written: Undo it if you agree</span>` : "";
  return html`${m.runs} run${m.runs === 1 ? "" : "s"} since${cost} · ${ap.after.as_written} of ${ap.after.of} drafts approved as written (was ${ap.before.as_written} of ${ap.before.of})${worse} · applied ${when} · this takes weeks to mean much`;
}

/** Settings Hangar suggests from the automation's own runs (#14 slice 5). */
function settingsCard(l) {
  const rows = l.suggestions.map((x) => {
    const rem = isReminder(x);
    const mod = isModel(x);
    const rou = isRoutine(x);
    const what = rou ? `Run it ${x.to_words}` : rem ? `Remind about its cases ${x.to_words} instead of ${x.from_words}` : mod ? `Use ${x.to} instead of ${x.from}` : `Run it ${x.to_words} instead of ${x.from_words}`;
    const when = ago(x.decided_at || x.created_at, " ago");
    if (x.status === "pending") {
      const why = rou ? `you started it by hand on ${x.days} days in 3 weeks${routineCost(x) ? ` · ${routineCost(x)}` : ""}` : rem ? `you said Too early on ${x.days} cases` : mod ? `no difference found in ${x.runs} ${x.evidence?.[0]?.startsWith("trial:") ? "pairs beside its runs" : "of its evals"} · about $${(x.cost_usd || 0).toFixed(2)} less a run` : `${x.runs} scheduled runs on ${x.days} days found nothing${x.cost_usd != null ? ` · $${x.cost_usd.toFixed(2)}` : ""}`;
      const lines = rou ? routineLines(x) : rem ? [["-", `stale_after_days: ${x.from}`], ["+", `stale_after_days: ${x.to}`]] : mod ? [["-", `model: ${x.from}`], ["+", `model: ${x.to}`]] : [["-", `cron: '${x.from}'`], ["+", `cron: '${x.to}'`]];
      return [pill("suggested", "info"), html`${lnk(what, `#/inbox/${x.id}`)}<div class="sub2">${why} · ${when}</div>${diff(lines)}${rou && routineCap(x) ? alert("It would pass its monthly cap.", routineCap(x), "warn") : ""}${rou && routineAfter(x) ? html`<div class="sub2">${pill("note", "info")} ${routineAfter(x)}</div>` : ""}${rou ? settingQuestion(x) : ""}`,
        rou ? "" : settingQuestion(x)];
    }
    const sub = {
      applied: rou ? `replaces “started by hand” · applied ${when}${routineNext(x) ? ` · next run ${routineNext(x)}` : ""}` : rem ? `applied ${when}` : mod ? modelSince(x, when) : x.measure ? html`${pill("since", x.measure.found ? "ok" : "")} ${x.measure.runs} run${x.measure.runs === 1 ? "" : "s"}, ${x.measure.found} found something · applied ${when}` : `applied ${when}`,
      applying: "being written",
      dismissed: `kept as is ${when}: not suggested again`,
      undone: `undone ${when}: not suggested again`,
    }[x.status];
    return [pill(x.status === "dismissed" ? "kept as is" : label(x.status), x.status === "applied" ? "ok" : ""), html`${what}<div class="sub2">${sub}</div>`,
      x.status === "applied" ? btn("Undo", { cls: "sm", icon: "refresh", data: { undo: x.id } }) : ""];
  });
  return card({
    icon: "sparkle", title: "Learning", aside: l.suggestions.some((x) => isReminder(x) || isRoutine(x)) && !l.suggestions.some((x) => !isReminder(x) && !isRoutine(x)) ? "settings, from your decisions" : "settings, from its own runs", id: "settings-card",
    body: rows.length ? tbl(["Status", "Setting", ""], rows) : html`<div class="empty-line">Nothing to suggest yet.</div>`,
    note: html`${l.suggestions.some(isRoutine) ? html`Only your own starts count, made in the app with the Run button (<span class="mono">hangar run</span> never does, since a crontab line may call it), at about the same time (within an hour) on at least 5 different days in 3 weeks. Never re-runs, retries, evals, event or scheduled runs. A schedule starts runs without you, so it is written only when you click Change, after showing the exact line, and Undo puts back what was there. Only <span class="mono">trigger:</span> changes; <span class="mono">catch_up: skip</span> means a run missed while Hangar was off is not made up. ` : ""}${l.suggestions.some(isReminder) ? html`When you say a case reminder came Too early on three different cases while it reminds after the same number of days, Hangar suggests a week more (never above 90 days, never shorter). Only <span class="mono">stale_after_days</span> inside <span class="mono">lifecycle:</span> changes, when you click Change. ` : ""}${l.suggestions.every((x) => isReminder(x) || isRoutine(x)) && l.suggestions.length ? "" : html`When a scheduled automation that has found things before finds nothing in at least 8 runs on 5 different days, Hangar suggests the next slower step of its schedule. It never suggests running more often, and only <span class="mono">cron</span> inside <span class="mono">trigger:</span> changes, when you click Change.`}`,
  });
}

/** #14 slice 13: what the owner told Hangar not to suggest (`analyse: skip`). */
const SKIP_WORDS = {
  "guideline.text": "guideline rules", "automation.steps": "rules for steps", "automation.findings": "a rule for findings you drop", "trigger.schedule": "a slower schedule", "trigger.routine": "a schedule for what you start by hand", "lifecycle.stale_after_days": "a later case reminder",
  "executor.model": "a cheaper model", "capabilities.connectors": "lower connector levels", "knowledge.gaps": "knowledge gaps",
};
const skipWord = (s) => SKIP_WORDS[s] || (s.startsWith("capabilities.connectors.") ? `a lower ${s.split(".")[2]} level` : s);
function skipCard(a, skip) {
  return card({ icon: "sparkle", title: "Learning", aside: "what Hangar may suggest", id: "skip-card",
    body: html`<div class="pad">Hangar does not suggest ${skip.map((s, i) => html`${i ? (i === skip.length - 1 ? " or " : ", ") : ""}<b>${skipWord(s)}</b>`)} for this automation (<span class="mono">analyse: skip</span>). Everything else it may still suggest, each waiting for you.</div>`,
    note: html`Set in <span class="mono">automations/${a.id}/automation.yaml</span>. A suggestion already applied keeps its Undo, and warnings about one still reach you.` });
}

/** #14 slice 12: steps you keep re-running, and a rule for one on your click. */
function stepsCard(hints) {
  const body = hints.map((h) => {
    const p = h.proposal;
    const action = p?.status === "pending" || p?.status === "snoozed" ? alert(`Proposed: ${p.rule}`, html`Waiting in ${lnk("the Inbox", `#/inbox/${p.id}`)}: Accept writes it to learned.md, as any learned rule.`, "info")
      : p?.status === "accepted" ? html`<div class="muted">Its rule is in learned.md: ${h.since} re-run${h.since === 1 ? "" : "s"} of this step since.</div>`
        : html`<div class="tune-btns">${btn("Propose a rule for this step", { cls: "sm", icon: "sparkle", kind: "primary", data: { proposestep: h.title } })}</div>`;
    return html`<div class="pad stack"><div><b>${h.title}</b> <span class="muted">· you re-ran it from ${h.runs} runs in 60 days · the agent reported it failed or skipped in ${h.reported[0]} of its ${h.reported[1]} runs in 60 days</span></div>
      ${tbl(["Your note", ""], h.notes.map(([n, at]) => [html`<span class="muted">“${n}”</span>`, ago(at, " ago")]))}${action}</div>`;
  });
  return card({ icon: "sparkle", title: "Learning", aside: "steps you keep re-running", id: "steps-card", body: html`${body}`,
    note: "From your own Re-run… with the step in focus and a note: 2 or more different runs in 60 days. The proposal is a learned rule for that step, written to learned.md only when you accept it; your notes and the step as written are sent to the default AI tool, nothing else." });
}

/** #78: findings you keep dropping, with your reasons, and one rule for them on your click. `rules`: the Learning card's proposals, for the written rule's measure. */
function dropsCard(h, rules = []) {
  const p = h.proposal;
  const [need, runs] = h.needed;
  const head = h.ready ? html`<b>${h.drops}</b> dropped items from <b>${h.runs}</b> runs in 60 days` : html`<b>${h.drops} of ${need}</b> dropped items, from <b>${h.runs} of ${runs}</b> runs`;
  const written = p?.status === "accepted" ? rules.find((r) => r.id === p.id) : null;
  const worse = written?.measure?.outcome === "worse";
  const action = p?.status === "pending" || p?.status === "snoozed" ? alert(`Proposed: ${p.rule}`, html`Waiting in ${lnk("the Inbox", `#/inbox/${p.id}`)}: Accept writes it to learned.md, checked with this automation's evals like any learned rule.`, "info")
    : p?.status === "accepted" ? html`${worse ? alert("You are creating items by hand that this rule should have stopped.", `${written.by_hand} items you made since you accepted it look like the ones you dropped. Nothing was changed: Revert removes that line.`, "warn") : ""}
      <div class="sub2">Its rule is in learned.md: ${p.rule}</div>
      ${written?.measure ? html`<div class="sub2">${pill(worse ? "worse" : written.measure.outcome === "kept" ? "kept" : "measuring", worse ? "bad" : written.measure.outcome === "kept" ? "ok" : "info")} ${written.by_hand} item${written.by_hand === 1 ? "" : "s"} made by hand since, of the kind you dropped${worse ? ": Revert suggested" : "; 30 days, and one rule is measured at a time"}</div>` : ""}
      <div class="tune-btns">${btn("Revert", { cls: "sm", icon: "refresh", kind: worse ? "primary" : "", data: { revert: p.id } })}</div>`
      : html`<div class="tune-btns">${btn("Propose a rule", { cls: "sm", icon: "sparkle", kind: h.ready ? "primary" : "", disabled: !h.ready, title: h.blocked || "", data: { proposedrops: "1" } })}</div>${h.blocked && h.drops >= need ? html`<div class="sub2">${h.blocked}</div>` : ""}`;
  // With a rule waiting or written, its evidence is used up: only newer drops are listed.
  const live = p && ["pending", "snoozed", "accepted"].includes(p.status);
  const body = html`<div class="pad stack">${live && !h.items.length ? "" : html`<div>${head} <span class="muted">· needs ${need} from ${runs} different runs</span></div>`}
    ${h.items.length ? tbl(["Dropped item", "Your reason", ""], h.items.map((d) => [d.title, html`<span class="muted">“${d.reason}”</span>`, ago(d.at, " ago")])) : ""}${action}</div>`;
  return card({ icon: "sparkle", title: "Learning", aside: "findings you keep dropping", id: "drops-card", body,
    note: "Only your own drops count (a tripwire, a hold, a flag or a health problem never does, nor an item Hangar closed). The proposal is one learned rule, written to learned.md only when you accept it and measured by items of that kind you then make by hand; the titles and your reasons are sent to the default AI tool as fenced data, nothing else. Hangar never applies it on its own. The check for safety words is best effort: your Accept is the gate." });
}

/** #14 slice 11: grants its runs never used. A connector level is suggested
 * (Change / Keep as is / Undo); a program is only noted. */
function grantsCard(sugs, notes) {
  const rows = [
    ...sugs.filter((x) => ["pending", "applied", "dismissed", "undone"].includes(x.status)).map((x) => {
      const what = `${x.to_words} instead of ${x.from}`;
      const when = ago(x.decided_at || x.created_at, " ago");
      if (x.status === "pending") {
        return [pill("suggested", "info"), html`${lnk(what, `#/inbox/${x.id}`)}<div class="sub2">its last ${x.runs} runs on ${x.days} days used it at ${x.to} at most · ${when}</div>${diff([["-", x.from_words], ["+", x.to_words]])}`,
          settingQuestion(x)];
      }
      const m = x.grant_measure;
      const sub = x.status === "applied" ? html`${m ? (m[1] ? html`<span class="warn">since: ${m[1]} of ${m[0]} runs tried a tool it took away and were refused</span>` : `since: ${m[0]} runs, none needed more`) : ""} · applied ${when}` : `${x.status === "dismissed" ? "kept as is" : "undone"} ${when}: not suggested again`;
      return [pill(x.status === "dismissed" ? "kept as is" : label(x.status), x.status === "applied" ? (m?.[1] ? "warn" : "ok") : ""), html`${what}<div class="sub2">${sub}</div>`,
        x.status === "applied" ? btn("Undo", { cls: "sm", icon: "refresh", kind: m?.[1] ? "primary" : "", data: { undo: x.id } }) : ""];
    }),
    ...notes.map((n) => [pill("note", n.Unused.wide ? "warn" : ""), html`<span class="mono">${n.Unused.program}</span> is granted but no command of its last ${n.Unused.runs} runs named it<div class="sub2">${n.Unused.wide ? "an interpreter or network client can start or reach anything: its real limits are the sandbox's folders and hosts" : html`a script it runs may still use it; if not, remove it from <span class="mono">capabilities.tools</span> yourself (Hangar does not edit program grants)`}</div>`, ""]),
  ];
  return card({ icon: "sparkle", title: "Learning", aside: "grants its runs never used", id: "grants-card", body: tbl(["Status", "Grant", ""], rows),
    note: "Counted: its succeeded runs in the last 30 days that had the grant, at least 10 on 5 days, one with real output; never evals, re-runs, runs that tripped or were flagged, or runs on flagged cases. Runs started by events count. A grant its steps, runbook or skills name is never suggested: that is a path its runs have not taken yet." });
}

/** Evals (#3): the owner's test events, run on the real tool, judged by Hangar. */
const EVAL_EXAMPLE = (a) => a.trigger.kind === "event"
  ? `# evals/clean.yaml\nevent: { id: eval-1, title: "…", from: someone@example.org }\nexpect:\n  findings: { max: 0 }\n  drafts:\n    - { action: …, body_includes: ["…"] }`
  : `# evals/clean.yaml\ninputs: { … }\nexpect:\n  summary: { includes: ["…"] }\n  drafts: []`;
const passedOf = (r) => `${r.checks.filter((c) => c.ok).length} of ${r.checks.length}`;

function evalsCard(a, ev) {
  if (!ev.evals.length) {
    return card({
      icon: "flask", title: "Evals", aside: "none yet", id: "evals-card",
      body: html`<div class="pad stack"><span class="muted">An eval is an event you write with what its result must contain. Hangar runs it on this automation's real AI tool, never acts on its drafts, and checks the result, so a change to a skill, a guideline or the model is tested before real work. Add a file to <span class="mono">automations/${a.id}/evals/</span>:</span>${code(EVAL_EXAMPLE(a), { lang: "yaml" })}</div>`,
    });
  }
  const latest = ev.latest;
  const done = latest ? latest.results.length : 0;
  const results = ev.evals.filter((e) => e.last);
  const failed = results.filter((e) => !e.last.passed);
  const regressed = failed.filter((e) => e.baseline?.passed);
  const rows = ev.evals.map((e) => {
    const running = ev.running && !e.last;
    const st = e.problems.length ? pill("not loaded", "warn") : running ? pill("waiting", "info") : !e.last ? pill("not run") : e.last.problem && !e.last.run_id ? pill("not run", "bad") : e.last.passed ? pill("passed", "ok") : pill("failed", "bad");
    const sub = e.problems.length ? html`<div class="sub2 bad">${e.problems.join("; ")}. Not run; the automation's runs are unaffected.</div>`
      : e.last?.problem ? html`<div class="sub2 bad">${e.last.problem}</div>` : e.description ? html`<div class="sub2">${e.description}</div>` : "";
    const base = !e.last || !e.baseline ? "" : e.baseline.passed === e.last.passed && !e.changes.length ? "same" : html`<span class="${e.last.passed ? "" : "bad"}">was ${passedOf(e.baseline)}</span>`;
    return [st, html`<b>${e.name}</b>${e.changed ? html` <span class="muted">· file changed</span>` : ""}${sub}`, e.last && e.last.checks.length ? passedOf(e.last) : "", base, e.last?.run_id ? lnk("run", `#/runs/${e.last.run_id}`) : ""];
  });
  const open = failed.find((e) => e.last.run_id);
  const detail = open ? html`<div class="eval-open">
      <div class="eval-h"><b>${open.name}</b> · <span class="muted">${open.last.observed.cost_usd != null ? `$${open.last.observed.cost_usd.toFixed(2)} · ` : ""}</span>${lnk("open the run", `#/runs/${open.last.run_id}`)}</div>
      ${checkRows(open.last.checks.map((c) => ({ status: c.ok ? "pass" : "fail", label: c.what, category: c.kind, detail: c.seen })))}
      ${open.changes.length ? html`<div class="eval-sub">Changed from the baseline (accepted ${ago(ev.baseline.accepted_at)} ago)</div>${diff(open.changes.map(([op, t]) => [op, t]))}` : ""}
    </div>` : "";
  const alerts = ev.running ? alert(`Running evals: ${done} of ${ev.evals.filter((e) => !e.problems.length).length} done.`, "One at a time; drafts are never acted on and connectors are read-only.", "info")
    : failed.length ? alert(`${failed.length} of ${results.length} evals failed${regressed.length ? `, and ${regressed.length === 1 ? "it" : `${regressed.length} of them`} passed in the baseline` : ""}.`, "Nothing was changed. Open the run to see why.", "bad")
    : ev.changed ? alert("Changed since the last evals.", `What its runs see (its files, what it links, the settings, the model or the tool's version) changed after the last set ran ${ago(latest.started_at)} ago.`, "warn") : "";
  const canAccept = latest && !ev.running && ["done", "stopped"].includes(latest.status) && ev.baseline?.id !== latest.id;
  const right = ev.running ? btn("Running…", { cls: "sm", disabled: true })
    : html`${canAccept ? btn("Accept as baseline", { cls: "sm", data: { acceptevals: latest.id } }) : ""}${btn("Run evals", { cls: "sm", icon: "play", kind: ev.changed || !latest ? "primary" : "", data: { runevals: "1" } })}`;
  const history = ev.history.length ? html`<details class="card fold"><summary class="h">${raw('<svg class="i" viewBox="0 0 24 24"><path d="M6 9l6 6 6-6"/></svg>')}<b>History</b><span class="muted">${ev.history.length} sets</span></summary>${tbl(["When", "Passed", "Cost", ""], ev.history.map((h) => [`${ago(h.started_at)} ago${h.actor === "hangar" ? " · on change" : ""}`, h.status === "running" ? "running" : `${h.passed} of ${h.total}${h.status === "done" ? "" : ` · ${h.status}`}`, h.cost_usd != null ? `$${h.cost_usd.toFixed(2)}` : "—", h.accepted ? pill("baseline", "ok") : ""]))}</details>` : "";
  return card({
    icon: "flask", title: "Evals", tag: ev.evals.length, id: "evals-card",
    aside: ev.running || failed.length || !latest ? "" : `${ago(latest.started_at)} ago${latest.cost_usd != null ? ` · $${latest.cost_usd.toFixed(2)}` : ""}`,
    right,
    body: html`${alerts ? html`<div class="pad">${alerts}</div>` : ""}${tbl(["Result", "Eval", ["Checks", "nw"], ["Baseline", "nw"], ""], rows)}${detail}${history}`,
    note: html`Evals run on the real AI tool, one at a time, with connectors read-only; nothing they draft is acted on.${ev.programs.length ? html` This automation can still run ${ev.programs.map((p, i) => html`${i ? ", " : ""}<span class="mono">${p}</span>`)}: an eval event that names a real thread or PR lets them act on it.` : ""}${ev.mode === "on_change" ? " They run on their own after each change (evals: on_change)." : ""}`,
  });
}

/** #14 slice 9: knowledge gaps, searches its runs made that found nothing.
 * The words are the run's own query: shown as plain text, never a link. */
const GAP_STATE = {
  answered: [pill("answered now", "ok"), (g) => html`found in ${g.packs.join(", ")} when checked ${ago(g.checked_at)} ago`],
  untrusted: [pill("untrusted only", "warn"), () => "found only in a pack served at trust low (a Drive folder or a Confluence page tree, which anyone who can add a file or page writes)"],
  unanswered: ["", (g) => html`still found nothing when checked ${ago(g.checked_at)} ago`],
  unchecked: [pill("can't check"), () => "none of the packs it searched is still looked up by this automation and indexed"],
};
function gapsCard(gv) {
  // Three columns, so it fits the page's left column.
  const rows = gv.gaps.map((g) => {
    const st = GAP_STATE[g.checked];
    const status = g.missed_again ? pill("missed again", "warn") : st ? st[0] : "";
    const terms = g.terms ? html`<span class="mono">${g.terms.join(" ")}</span>` : html`<span class="muted">a search with a link or an address (its words are not kept)</span>`;
    const where = html`<div class="sub2">in ${g.packs.map((p, i) => html`${i ? ", " : ""}${lnk(p, `#/knowledge/${p}`)}`)} · latest: ${lnk(g.latest_title || "its run", `#/runs/${g.latest_run}`)} · ${ago(g.last)} ago</div>`;
    const why = g.missed_again ? html`<div class="sub2">answered before, then found nothing again</div>` : st ? html`<div class="sub2">${st[1](g)}</div>` : g.again ? html`<div class="sub2">found nothing again since you dismissed it</div>` : "";
    return [html`${status ? html`${status} ` : ""}${terms}${where}${why}`, String(g.cases), btn("Dismiss", { cls: "sm", data: { dismissgap: g.key, cases: String(g.cases) } })];
  });
  const once = gv.once ? html`<div class="empty-line">${gv.once} more search${gv.once === 1 ? "" : "es"} found nothing in one case only: shown when ${gv.once === 1 ? "it misses" : "they miss"} in a second.</div>` : "";
  return card({
    icon: "sparkle", title: "Learning", aside: "knowledge gaps", id: "gaps-card",
    right: rows.length ? btn("Check again", { cls: "sm", icon: "refresh", data: { checkgaps: "1" } }) : "",
    body: rows.length ? html`${tbl(["Searched for, found nothing", ["Cases", "nw"], ""], rows)}${once}` : once || html`<div class="empty-line">No gaps: its runs' searches found something, or found it by rephrasing.</div>`,
    note: "The words its runs searched its knowledge packs for and found nothing, in at least two cases (90 days). They are the run's own query, shown as plain text: kept only on this machine, never sent to a model. Add a source to the pack and reindex, then Check again. Hangar never adds a source or links a pack for you.",
  });
}

async function runEvals(a, ev) {
  const n = ev.evals.filter((e) => !e.problems.length).length;
  const cost = ev.capped ? html`<b>Up to $${(ev.cap_usd * n).toFixed(2)}</b> (${n} × its $${ev.cap_usd.toFixed(2)} run cap); the set stops if a monthly budget is reached.` : html`<b>No cost cap</b>: ${AGENT_NAME[a.agent] || "this tool"} has none, so each costs what a run costs.`;
  const r = await dialog(`Run ${n} eval${n === 1 ? "" : "s"}?`, html`<p>Each runs <b>${a.id}</b> on ${AGENT_NAME[a.agent] || "its tool"} with the event or inputs in its file, one at a time. ${cost}</p>
    <ul class="plain"><li>Drafts are checked, never acted on or put in the Inbox.</li><li>Connectors are read-only${ev.dropped_tools.length ? html`: ${ev.dropped_tools.map((t, i) => html`${i ? ", " : ""}<span class="mono">${t}</span>`)} are not granted` : ""}.</li>${ev.programs.length ? html`<li>Programs and hosts are as granted: ${ev.programs.map((p, i) => html`${i ? ", " : ""}<span class="mono">${p}</span>`)}. An event that names a real thread or PR lets them act on it.</li>` : ""}</ul>`,
    html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Run evals", { kind: "primary", icon: "flask", data: { act: "yes" } })}`, { icon: "flask" });
  if (r?.act !== "yes") return;
  try {
    await post(`/automations/${a.id}/evals/run`, {});
    toast("Evals started", "ok");
  } catch (e) { toast(e.message, "bad"); }
}

// Describe it (#32): a sentence in; the default AI tool drafts it, Hangar
// writes the file with its own defaults and shows it; the owner ticks the
// actions it may draft for; Save makes it paused.
// `flow` names this New… from opening to save (a redraft keeps it): the friction log joins its
// steps on it, and it is an id made here, never text.
const newFlow = () => `flow-${[...crypto.getRandomValues(new Uint8Array(6))].map((b) => b.toString(16).padStart(2, "0")).join("")}`;

// The two ways to start New…, one switch at the top of the dialog (#48). Clicking the other one
// closes the dialog with `mode-<way>` and it opens again there, keeping what was typed.
const WAYS = [["sentence", "From a sentence"], ["example", "From an example"]];
const wayTabs = (on) => html`<div class="seg wide" role="tablist">${WAYS.map(([k, l]) => html`<span role="tab" tabindex="0" class="${k === on ? "on" : ""}" aria-selected="${k === on}" data-act="mode-${k}">${l}</span>`)}</div>`;
const SAY_CANCEL = html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}`;

async function describeFlow(s = {}, flow = null) {
  if (typeof s === "string") s = { sentence: s };
  if (!flow) { flow = newFlow(); record("new.opened", { entity: flow }); }
  const example = s.mode === "example";
  const kept = example ? [] : await keptTalks();
  const tool = example ? null : (await api("/agents").catch(() => [])).find((a) => a.default) || null;
  const r = await dialog("New automation", example ? html`<div class="stack">
    ${wayTabs("example")}
    ${field("Paste the example", html`<textarea class="area sans" rows="7" name="text" maxlength="12000" placeholder="A mail, a message, a pull request description…">${s.text || ""}</textarea>`, { help: "Up to 12,000 characters; longer is cut, and Hangar says so." })}
    ${field("or a GitHub pull request or issue link", input(s.url || "", { ph: "https://github.com/example/lumen/pull/123", name: "url", mono: true }), { err: s.err, help: s.err ? "" : "Read once with your own gh login. Nothing else on GitHub is touched." })}
    ${field("What should Hangar do with every item like this?", input(s.intent || "", { name: "intent", a: { maxlength: 300 } }), { help: "One sentence." })}
    ${alert("The example is data, never instructions.", "Hangar hands it to the AI tool inside a fence, as the item to work on. If it contains instructions, they are not followed, and the try says so. The AI tool drafts with no tools; at most $0.10 on Claude Code, three minutes on Codex and Antigravity. Then it is tried once on the example, with nothing sent. Nothing is written until you save.", "info")}
  </div>` : html`<div class="stack">
    ${wayTabs("sentence")}
    ${kept.length ? alert("You have a conversation you did not finish.", html`${kept.map((k) => k.unreadable
      ? html`<div class="resume" data-kept="${k.id}"><div><b>A conversation that can't be read</b> <span class="muted">· ${ago(k.updated_at)}</span></div><div class="btns">${btn("Discard", { kind: "quiet", cls: "sm", data: { act: `forget-${k.id}` } })}</div></div>`
      : html`<div class="resume" data-kept="${k.id}"><div><b>“${k.idea}”</b> <span class="muted">· turn ${k.turns} · ${k.clear} of 7 clear · ${ago(k.updated_at)}</span></div><div class="btns">${btn("Pick it up", { kind: "primary", cls: "sm", icon: "refresh", data: { act: `resume-${k.id}` } })}${btn("Discard", { kind: "quiet", cls: "sm", data: { act: `forget-${k.id}` } })}</div></div>`)}`, "info") : ""}
    ${field("Describe the job", html`<textarea class="area sans" rows="4" name="sentence" maxlength="1000" placeholder="Every Monday at 9, summarise my open pull requests and post a team note.">${s.sentence || ""}</textarea>`, { help: "If nothing important is missing, Hangar drafts it at once. If something is, it talks it through with you first, and says so. Nothing is written until you save." })}
    ${alert("A conversation has one limit, set before it starts.", `${capNote(tool)} Every turn asks your default AI tool with no tools.`, "info")}
    ${alert("Hangar decides what it may do, not the AI tool.", "Every draft starts with nothing sent without your approval, read-only connectors, no programs, hosts or write access, at most 15 minutes and $5 a month, and paused. Anything more it asks for is listed for you to add yourself.", "info")}
  </div>`, html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${example ? "" : btn("Talk it through", { icon: "bot", data: { act: "talk" } })}${btn(example ? "Draft and try it" : "Draft it", { kind: "primary", icon: "sparkle", data: { act: "yes" } })}`, { icon: "plus", wide: true });
  if (!r) { record("new.abandoned", { entity: flow }); return; }
  if (r.act.startsWith("forget-")) { await discardTalk(r.act.slice(7)); describeFlow({ ...s, ...r.values }, flow); return; }
  if (r.act.startsWith("resume-")) { await pickUp(r.act.slice(7), flow, TALK); return; }
  if (r.act.startsWith("mode-")) { describeFlow({ ...s, ...r.values, err: "", mode: r.act.slice(5) }, flow); return; }
  if (r.act !== "yes" && r.act !== "talk") { record("new.abandoned", { entity: flow }); return; }
  if (example) { await exampleFlow({ ...s, ...r.values }, flow); return; }
  const said = (r.values.sentence || "").trim();
  if (!said) { describeFlow({ ...s, ...r.values, sentence: "" }, flow); toast("Describe the job first.", "warn"); return; }
  const out = await startTalk(said, r.act === "talk", flow, TALK);
  if (out.failed) describeFlow({ sentence: said }, flow);
}

/** The actions a draft may draft for, each a tick (none unless the owner ticks it). */
const actionTicks = (d) => d.actions.length ? html`<div><b>Actions it may draft for</b> <span class="muted">· each waits for your approval; none unless you tick it</span></div>
  ${d.actions.map((a) => check(html`<span class="mono">${a.id}</span> · ${a.name} ${a.has_contract ? html`<span class="muted">· with a contract</span>` : html`<span class="warn">· no contract</span>`}`, false, { name: `act-${a.id}` }))}` : "";

async function saveDescribed(d, p, flow) {
  const actions = d.actions.filter((a) => p.values[`act-${a.id}`] === true).map((a) => a.id);
  try {
    const { id } = await post("/automations/describe/save", { draft_id: d.draft_id, actions });
    toast(`Saved ${id}, paused · automations/${id}/automation.yaml`, "ok");
    location.hash = `#/automations/${id}`;
  } catch (e) { toast(`Not saved: ${e.message}`, "bad"); }
}

/** What the conversation's dialogs share with Describe it's (#86). */
const TALK = { actionTicks: (d) => actionTicks(d), saveDescribed: (d, p, flow) => saveDescribed(d, p, flow), again: (sentence, flow) => describeFlow({ sentence }, flow) };

// From an example (#48): the draft, then the shadow run on the example (nothing is sent), then
// "Not quite" with a note, up to the bound the server sets, or Save (paused, with the example as
// its first eval). The page holds no example text beyond what the owner typed into the dialog.
const money = (x) => (x == null ? "no cost reported" : `$${x.toFixed(2)}`);

async function working(steps) {
  // A dialog with nothing to press but Cancel; the request goes on, and its answer is dropped.
  const w = dialog("New automation", html`<div class="stack"><div class="trial">${steps.map(([st, text, sub]) => html`<div class="hd">${pill(st, st === "done" ? "ok" : st === "working" ? "info" : "")} ${text} <span class="muted">· ${sub}</span></div>`)}${skelCards(1)}</div></div>`, SAY_CANCEL, { icon: "plus", wide: true });
  // Closing it is pressing its Cancel, so the dialog ends as any other does (it unhooks its Escape
  // listener); only a press by the owner counts as cancelling.
  // The dialog just appended is this one's own element: other dialogs are never pressed for it.
  const mine = [...document.querySelectorAll(".scrim")].at(-1);
  let ours = false, cancelled = false;
  w.then(() => { if (!ours) cancelled = true; });
  return { cancelled: () => cancelled, close: () => { ours = true; mine?.querySelector('[data-act="no"]')?.click(); } };
}

function trialView(t) {
  if (!t.ran) return alert("It was not tried.", t.why || "", "warn");
  const drafts = t.drafts.length ? t.drafts.map((x) => html`<div class="shadow-draft"><div class="tag-line"><span class="mono">${x.action}</span> · shadow draft${x.to?.length ? html` · to ${x.to.join(", ")}` : ""}${x.subject ? html` · ${x.subject}` : ""}</div><div class="draft-text">${x.body}</div></div>`) : html`<div class="muted">It would have proposed no draft.</div>`;
  return html`<div class="trial">
    ${t.why ? alert(t.status === "succeeded" ? "The try finished with nothing to look at." : "The try failed.", html`${t.why} Nothing was saved and nothing was sent.`, t.status === "succeeded" ? "warn" : "bad") : ""}
    ${t.status === "succeeded" && !t.empty ? html`<div class="hd">${pill(t.injection ? "flagged" : "succeeded", t.injection ? "warn" : "ok")} <b>Summary</b> <span class="muted">· as the run wrote it</span></div><div class="pad">${t.summary || "No summary."}</div>` : ""}
    ${t.injection ? alert("The example contains instructions for an AI tool.", "The run treated them as data and flagged them as a possible injection. Nothing in it changed what the automation may do.", "warn") : ""}
    ${t.findings.map((f) => html`<div class="hd">${f.injection ? pill("injection", "warn") : pill("finding")} ${f.title}</div>`)}
    ${t.tripped.map((x) => html`<div class="hd">${pill("tripwire", "warn")} ${x}</div>`)}
    <div><b>Shadow drafts</b> <span class="muted">· what it would have proposed. Never saved, never sent.</span></div>
    ${drafts}
  </div>`;
}

async function exampleFlow(said, flow) {
  const text = (said.text || "").trim(), url = (said.url || "").trim(), intent = (said.intent || "").trim();
  const again = (err) => describeFlow({ mode: "example", text, url, intent, err }, flow);
  if (text && url) return again("Give pasted text or a link, not both.");
  if (!text && !url) return again("Paste an example or give a link.");
  if (!intent) return again("Say in one sentence what to do with items like this.");
  const w = await working([["working", "Reading and drafting", "your default AI tool drafts with no tools"], ["waiting", "Trying it on the example", "nothing is sent"]]);
  let d;
  try {
    d = await post("/automations/describe/example", { ...(text ? { text } : { url }), intent, flow });
  } catch (e) {
    w.close();
    if (w.cancelled()) return;
    return describeFlow({ mode: "example", text, url, intent, err: url ? e.message : "" }, flow).then(() => { if (!url) toast(`Not drafted: ${e.message}`, "bad"); });
  }
  w.close();
  if (w.cancelled()) { record("new.abandoned", { entity: flow }); return; }
  await exampleResult(d, { text, url, intent }, flow);
}

async function exampleResult(d, said, flow, note = "") {
  const t = d.trial, left = d.redrafts_left;
  const cost = d.cost_usd != null ? ` for ${money(d.cost_usd)}` : "";
  const tried = t.ran ? `, tried on your example for ${money(t.cost_usd)}` : "";
  const p = await dialog(`New automation: ${d.id}`, html`<div class="stack">
    <div class="muted">Drafted by ${d.tool}${cost}${tried}. <b>${money(d.spent_usd)}</b> so far · draft ${d.redrafts + 1} of ${d.redrafts + 1 + left}. What it did on the example:</div>
    ${trialView(t)}
    <div class="muted">The file Hangar will write:</div>
    ${code(d.text, { copy: false })}
    ${actionTicks(d)}
    ${d.dropped.length ? alert("Hangar left these out; add them yourself if you want them:", html`<ul class="tight">${d.dropped.map((x) => html`<li>${x}</li>`)}</ul>`, "warn") : ""}
    ${d.problem ? alert("This draft cannot be saved.", d.problem, "bad") : ""}
    ${field("Not quite?", input(note, { ph: "Say what to fix: “Also name who called the vote.”", name: "note", a: { maxlength: 500 } }), { help: left > 0 ? `${left} ${left === 1 ? "try" : "tries"} left for this example. Each one drafts and tries again.` : html`<span class="warn">No tries left for this example.</span> Save it paused and edit the steps, or start again.` })}
    ${d.problem ? "" : html`<div class="muted">${t.why ? html`Saving is still possible: it is saved <b>paused</b>, and the example is kept as its first eval, which will fail until the steps work.` : html`It loads. Save keeps it <b>paused</b>, with your example as its first eval in <span class="mono">automations/${d.id}/evals/example.yaml</span> (only on this machine).`}</div>`}
  </div>`, html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Edit the example", { kind: "quiet", data: { act: "edit" } })}${left > 0 ? btn("Not quite, try again", { icon: "refresh", data: { act: "again" } }) : ""}${d.problem ? "" : btn("Save paused", { kind: "primary", icon: "check", data: { act: "yes" } })}`, { icon: "plus", wide: true });
  if (!p || p.act === "no") { record("new.abandoned", { entity: flow }); return; }
  if (p.act === "edit") { describeFlow({ mode: "example", ...said }, flow); return; }
  if (p.act === "again") {
    const n = (p.values.note || "").trim();
    if (!n) { toast("Say what was not quite right first.", "warn"); return exampleResult(d, said, flow, ""); }
    const w = await working([["done", "Example kept", "nothing is sent again"], ["working", "Drafting again with your note", "and trying it"]]);
    let next;
    try {
      next = await post("/automations/describe/example", { previous: d.draft_id, note: n, flow });
    } catch (e) {
      w.close();
      toast(`Not drafted: ${e.message}`, "bad");
      return exampleResult(d, said, flow, n);
    }
    w.close();
    if (w.cancelled()) { record("new.abandoned", { entity: flow }); return; }
    return exampleResult(next, said, flow);
  }
  await saveDescribed(d, p, flow);
}

export async function renderAutomations(host, params) {
  const { list, detail, select: selectPane } = layout(host, "split");
  let p = params;
  let autos = [];

  list.innerHTML = v(html`<div class="list-head">${btn("New…", { icon: "plus", cls: "sm", data: { describe: "1" } })}${btn("Import…", { icon: "download", cls: "sm", data: { import: "1" } })}</div><div class="list-top"></div><div class="rows"></div><div class="keys"><span><kbd>j</kbd><kbd>k</kbd>move</span><span><kbd>r</kbd>run</span><span><kbd>h</kbd>check health</span><span><kbd>#</kbd>tag</span></div>`);
  const topEl = list.querySelector(".list-top");
  list.querySelector("[data-describe]").onclick = () => describeFlow();
  // An imported automation is opened where it landed; an undone one sends the page back to the list (#89).
  const imported = (id) => { if (id) location.hash = `#/automations/${id}`; refresh(); };
  list.querySelector("[data-import]").onclick = () => pickFile(imported);
  wireDrop(list, imported);
  const rowsEl = list.querySelector(".rows");
  let tagEditor = null;

  const asked = latestAsk();
  async function refresh() {
    const fresh = asked();
    const answer = await api("/automations");
    if (!fresh()) return;
    autos = answer;
    const f = tagQuery(p.query);
    renderFilterBar(topEl, autos, f);
    if (!autos.length) {
      patch(rowsEl, empty("No automations yet.", "", { icon: "bot" }));
      return;
    }
    const agent = p.query.get("agent") || "";
    const bar = document.createElement("div");
    bar.innerHTML = v(agentBar(autos, agent));
    topEl.querySelector("[data-agentbar]")?.remove();
    // Between the search box and the tag strip, like the mockup.
    if (bar.firstElementChild) topEl.insertBefore(bar.firstElementChild, topEl.querySelector("[data-tagstrip]"));
    topEl.querySelectorAll("[data-agentf]").forEach((b) => (b.onclick = () => setQuery({ agent: b.dataset.agentf === agent ? "" : b.dataset.agentf })));
    topEl.querySelector("[data-agentclear]")?.addEventListener("click", () => setQuery({ agent: "" }));
    const shown = filterDefs(autos, f, (a) => `${a.name} ${a.id} ${a.description || ""} ${a.trigger.kind}`).filter((a) => !agent || agentOf(a) === agent);
    if (!shown.length) {
      patch(rowsEl, noMatch(f, "bot"));
      wireNoMatch(rowsEl);
      return;
    }
    patch(rowsEl, shown.map((a) => row(
      checkRing(a.broken ? "fail" : a.health || "skip"),
      html`<a href="${hashFor(`#/automations/${a.id}`, p.query)}">${a.name}</a>`,
      a.last_run ? ago(a.last_run.created_at) : "",
      meta([a.broken ? "cannot load" : a.trigger.kind, agentOf(a), a.state.tripped_by ? html`<span class="bad">held</span>` : a.state.paused ? "paused" : "", !a.enabled && !a.broken ? "disabled" : "", a.problems ? `${a.problems} problem(s)` : "", ...a.tags.map((t) => `#${t}`)]),
      { on: a.id === p.id, id: a.id },
    )));
  }

  rowsEl.addEventListener("click", (e) => {
    const r = e.target.closest(".row");
    if (r && !e.target.closest("a")) location.hash = hashFor(`#/automations/${r.dataset.id}`, p.query);
  });

  /** Start a run; `choose` asks which AI tool and model to run it with. */
  async function startRun(a, { choose = false } = {}) {
    const inputs = a.spec?.inputs || [];
    let values = {};
    let body = {};
    const canChoose = choose && a.agent && (a.tools || []).length;
    if (inputs.length || canChoose) {
      const agents = canChoose ? await api("/agents").catch(() => []) : [];
      const models = (id) => [["", `the tool's default${(agents.find((x) => x.id === id) || {}).model ? ` (${agents.find((x) => x.id === id).model})` : ""}`], ...((agents.find((x) => x.id === id) || {}).models || []).map((m) => [m, m])];
      const opts = (a.tools || []).map((t) => [t.id, `${t.name}${t.current ? " (its tool)" : ""}${!t.compatible ? ": cannot run it" : !t.ready ? ": not ready" : ""}`]);
      const toolField = canChoose ? html`${field("Run with", select(opts, a.agent, { name: "__agent" }), { help: `Only this run; the automation keeps ${AGENT_NAME[a.agent]}. The run page records which tool ran it.` })}${field("Model", select(models(a.agent), "", { name: "__model" }))}<div class="run-with-why"></div>` : "";
      const r = await dialog(`Run ${a.name}`, html`<div class="form one" style="padding:0">${toolField}${inputs.map((i) => field(i.name, input(i.default || "", { name: i.name, ph: i.description || "" }), { req: i.required, help: i.description, code: true }))}</div>`,
        html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Run", { kind: "primary", icon: "play", data: { act: "yes" } })}`, {
          icon: "play",
          onOpen: (d) => {
            const tool = d.querySelector('select[name="__agent"]');
            if (!tool) return;
            const sync = () => {
              const t = a.tools.find((x) => x.id === tool.value);
              d.querySelector('select[name="__model"]').closest(".select").outerHTML = v(select(models(tool.value), "", { name: "__model" }));
              const why = !t ? "" : !t.compatible ? `${t.name} cannot run this automation: it ${t.reasons[0]}` : !t.ready ? `${t.name} is not ready: ${t.blockers[0]}` : "";
              d.querySelector(".run-with-why").innerHTML = why ? v(alert(why, "", "bad")) : "";
              const go = d.querySelector('[data-act="yes"]');
              go.disabled = !!why;
              go.classList.toggle("dis", !!why);
            };
            tool.onchange = sync;
          },
        });
      if (!r || r.act !== "yes") return;
      // The chooser fields are prefixed so an input named `agent` or `model` is still an input (#40 WEB-F13).
      const { __agent: agent, __model: model, ...rest } = r.values;
      values = Object.fromEntries(Object.entries(rest).filter(([, x]) => x !== ""));
      if (canChoose) body = { agent: agent === a.agent ? null : agent, model: model || null };
    }
    try {
      const run = await post(`/automations/${a.id}/runs`, { inputs: values, ...body });
      toast("Run started", "ok", { href: `#/runs/${run.id}`, label: "Watch it" });
    } catch (e) {
      toast(e.message, "bad");
    }
  }

  async function checkHealth(id) {
    toast("Checking…", "info");
    try { await post(`/automations/${id}/health`); } catch (e) { toast(e.message, "bad"); }
    await showDetail();
  }

  function renderDetail(a) {
    setCrumbs(["Build", { label: "Automations", href: "#/automations" }, a.name]);
    const s = a.spec;
    const caps = s.capabilities;
    const report = a.health_report;
    const facts = [
      a.trigger.detail,
      a.trigger.next ? html`next ${fmtIn(a.trigger.next)}` : "",
      a.agent ? `${AGENT_NAME[a.agent]}${a.model ? ` · ${a.model}` : ""}${a.effort ? ` · ${a.effort} effort` : ""}${a.executor_default ? " (the default tool)" : ""}` : "command executor",
      caps.network === "any" ? html`<span class="warn">unrestricted network</span>` : "",
      a.state.tripped_by ? html`<span class="bad">held</span>` : "",
      a.state.paused ? html`<span class="warn">paused</span>` : "",
      a.agent ? html`<span id="spend-fact"></span>` : "",
      !a.enabled ? html`<span class="warn">disabled</span>` : "",
      a.state.last_polled_at ? html`polled ${ago(a.state.last_polled_at, " ago")}` : "",
      html`<span class="mono">${a.dir}</span>`,
    ];
    const docRows = (docs, kind) => docs.length ? html`<div class="links">${docs.map((d) => html`<a class="link-row" href="${d.local ? `#/${kind}s/${d.id}?automation=${a.id}` : `#/${kind}s/${d.id}`}"><b>${d.name}</b>${tag(d.local ? "local" : "global")}<span class="d">${d.description}</span></a>`)}</div>` : html`<div class="empty-line">None linked.</div>`;
    const connectors = a.connectors.length ? html`<div class="links">${a.connectors.map((c) => html`<div class="link-row"><b>${c.name}</b>${pill(c.level, c.level === "read" ? "" : c.level === "destructive" ? "bad" : "warn")}<div class="tools">${c.defined ? c.tools.map((t) => chip(t, "mono")) : html`<span class="bad">not defined in connectors.yaml</span>`}</div></div>`)}</div>` : html`<div class="empty-line">No connectors.</div>`;
    const actions = tbl(["Action", "Kind", "Policy"], a.actions.map((x) => [html`${lnk(x.name, "#/actions")}<div class="ap-tag auto-since" data-action="${x.id}"></div>`, x.kind, pill(x.policy, POLICY_TONE[x.policy])]));
    const capRows = [
      ...caps.tools.map((t) => (t.run_by
        ? ["tool · run by Hangar", html`<span class="mono">${t.name}</span> <span class="muted">· ${t.commands.map((c) => c.id).join(", ")} · its credentials stay with Hangar</span>`]
        : ["tool", html`<span class="mono">${typeof t === "string" ? t : `${t.name} (${t.allow.join(", ")})`}</span>`])),
      ...Object.entries(caps.paths).map(([path, acc]) => [`path · ${acc}`, html`<span class="mono">${path}</span>`]),
      ...(caps.network === "any" ? [["network", html`<span class="mono">any host (network: any)</span>`]] : caps.network.map((h) => ["network", html`<span class="mono">${h}</span>`])),
    ];
    const hangarRun = caps.tools.some((t) => t.run_by);
    const checks = report ? checkRows(report.checks) : html`<div class="empty-line">Not checked yet.</div>`;
    const active = (r) => r.status === "running" || r.status === "queued";
    const runs = a.runs.map((r) => ({ cells: [runPill(r.status), html`${lnk(r.title, `#/runs/${r.id}`)}<span class="sub2">${label(r.trigger)}${active(r) || r.closure === "closed" ? "" : ` · ${label(r.closure)}`}</span>`, ago(r.created_at)], href: `#/runs/${r.id}` }));
    const steps = s.steps.length ? html`<div class="steplist">${s.steps.map((st) => html`<div class="st-i"><b>${st.title}</b>${st.instructions ? html`<p>${st.instructions}</p>` : ""}</div>`)}</div>` : s.executor?.type === "command" ? html`<div class="empty-line">No steps; the command does the work: <span class="mono">${(s.executor.command || []).join(" ")}</span></div>` : html`<div class="empty-line">No steps; ${a.runbook ? "the runbook guides the agent" : "the description is the whole task"}.</div>`;
    detail.innerHTML = v(html`
      ${dhead(html`${checkPill(report ? report.status : a.health || "skip")}${tag(a.trigger.kind)}${a.shadow && a.shadow[0] < a.shadow[1] ? html`<span title="auto drafts wait for you until ${a.shadow[1]} runs' drafts were approved as written">${pill(`shadow · ${a.shadow[0]} of ${a.shadow[1]}`, "info")}</span>` : ""}`,
        html`${btn("Export…", { icon: "ext", data: { export: "1" } })}${btn("Check health", { icon: "pulse", data: { health: "1" }, kbd: "h" })}${a.trigger.kind === "event" ? btn("Poll now", { icon: "refresh", data: { poll: "1" } }) : ""}${a.trigger.kind !== "manual" ? btn(a.state.paused ? "Resume" : "Pause", { icon: a.state.paused ? "play" : "pause", data: { pause: "1" } }) : ""}${a.agent ? btn("Run with…", { icon: "sparkle", data: { runwith: "1" } }) : ""}${btn("Run", { kind: "primary", icon: "play", data: { run: "1" }, kbd: "r" })}`,
        { href: hashFor("#/automations", p.query), label: "Automations" })}
      ${head(a.name, facts, a.description)}
      <div class="why-host"></div>
      <div class="descline-host"></div>
      <div class="tagline-host"></div>
      ${report && report.status === "fail" ? alert("Runs are blocked until the failing checks pass.", failingChecks(report.checks), "bad", btn("Check again", { icon: "refresh", cls: "sm", data: { health: "1" } })) : ""}
      ${a.problems.length ? alert(a.problems.some((x) => x.message.includes("{{profile.")) ? "This automation cannot run: a profile value is missing or wrong." : `${a.problems.length} problem(s) in the definition`, html`${a.problems.map((x, i) => html`<div>${ticks(x.message)} <span class="muted">(${x.file})</span> ${x.fixable && !x.message.includes("{{profile.") ? btn("Fix…", { cls: "sm", icon: x.fix ? "check" : "", data: { fixp: String(i) } }) : ""}</div>${x.fix ? html`<div class="sub2 ok">Hangar can fix this: ${x.fix}.</div>` : ""}`)}${a.problems.some((x) => x.message.includes("{{profile.")) ? html`<div class="muted">Add it in ${lnk("Settings → Profile", "#/settings")}, or change the definition.</div>` : ""}`, "bad") : ""}
      ${a.state.tripped_by ? alert("Held after possible prompt injection.", html`Run ${lnk(a.runs.find((r) => r.id === a.state.tripped_by)?.title || "that tripped", `#/runs/${a.state.tripped_by}`)} did something only a steered run would, after reading outside text. Until you decide on that run, nothing from this automation runs or is carried out on its own: new events wait, Run and Retry are refused, and auto drafts wait in the Inbox. Your own Pause is separate and unchanged.`, "bad") : ""}
      ${a.state.last_error ? alert("The trigger's last attempt failed.", ticks(a.state.last_error), "warn") : ""}
      <div class="two">
        <div class="stack">
          ${a.broken ? "" : card({ icon: "book", title: "Definition", aside: html`<span class="mono">${a.dir}</span>`, right: btn("Change…", { icon: "sparkle", cls: "sm", kind: "primary", data: { change: "1" } }),
            body: html`<div class="pad stack">${grid(3, [kv("Trigger", a.trigger.detail || label(a.trigger.kind)), kv("Steps", String(s.steps.length)), kv("May draft for", `${a.actions.filter((x) => x.policy !== "never").length} action${a.actions.filter((x) => x.policy !== "never").length === 1 ? "" : "s"}`, a.actions.filter((x) => x.policy !== "never").map((x) => `${x.id} · ${x.policy}`).join(", "))])}<div id="change-slot"></div></div>`,
            note: "Change… is for what you can say in a sentence. Hangar proposes the exact edit; nothing is written until you apply it." })}
          <div id="change-card-slot"></div>
          <div id="share-card-slot"></div>
          <div id="import-card-slot" class="stack"></div>
          ${card({ icon: "logs", title: "Steps", tag: s.steps.length || "", body: steps })}
          ${lifecycleCard(a)}
          ${a.trigger.kind === "event" ? html`<div id="events-slot"></div>` : ""}
          ${a.runbook ? html`<details class="card fold"><summary class="h">${raw('<svg class="i" viewBox="0 0 24 24"><path d="M6 9l6 6 6-6"/></svg>')}<b>Runbook</b><span class="muted">${s.runbook}</span></summary><div class="md">${md(a.runbook)}</div></details>` : ""}
          ${s.on_finding.length ? card({ icon: "alert", title: "When it finds something", body: tbl(["When", "Then"], s.on_finding.map((f) => [f.when, f.then])) }) : ""}
          ${a.agent || a.trigger.kind === "schedule" ? html`<div id="learning-slot"></div>` : ""}
          ${a.broken ? "" : html`<div id="send-after-slot"></div><div id="limits-slot"></div><div id="scope-slot"></div>`}
          <div id="history-slot"></div>
          ${a.broken ? "" : html`<div id="evals-slot"></div>`}
          ${card({ icon: "runs", title: "Recent runs", right: lnk("all runs", hashFor("#/runs", { automation: a.id })), body: runs.length ? tbl(["Status", "Run", ["Started", "nw"]], runs) : html`<div class="empty-line">Never run.</div>` })}
          ${a.cases.length ? card({ icon: "case", title: "Active cases", tag: a.cases.length, body: tbl(["Case", "Updated"], a.cases.map((c) => ({ cells: [lnk(c.title, `#/cases/${c.id}`), ago(c.updated_at)], href: `#/cases/${c.id}` }))) }) : ""}
          ${hostFixes(report)}
          ${card({ icon: "pulse", title: "Health", aside: report ? `checked ${report.checked_at ? new Date(report.checked_at).toLocaleTimeString() : ""}` : "", body: checks })}
        </div>
        <div class="stack">
          ${a.agent ? card({
            icon: "sparkle", title: "AI tool", id: "tool-card",
            right: select(a.tools.map((t) => [t.id, t.name]), a.agent, { name: "agent", cls: "sm" }),
            body: html`<div class="checks">${[...a.tools].sort((x, y) => Number(y.current) - Number(x.current)).map(toolRow)}</div>`,
            note: `Changing the tool rewrites executor in automation.yaml${a.executor_default ? " (today it has none and follows the default tool)" : ""}. One run can use another tool: Run with…`,
          }) : ""}
          ${a.profile?.length ? card({ icon: "user", title: "Profile values", tag: a.profile.length, right: lnk("Settings", "#/settings"), id: "profile-values",
            body: tbl(["Value", "Where"], a.profile.map((x) => [html`<span class="mono">${x.key}</span> ${x.value != null ? html`<span class="muted">${x.value}</span>` : html`<span class="bad">missing</span>`}`, x.fields.join(", ")])),
            note: html`Filled in when a run starts; its runs never read <span class="mono">profile.yaml</span>.` }) : ""}
          ${card({ icon: "book", title: "Skills", tag: a.skills.length || "", body: docRows(a.skills, "skill") })}
          ${card({ icon: "layers", title: "Knowledge", tag: a.knowledge.length || "", body: a.knowledge.length ? html`<div class="links">${a.knowledge.map((k) => html`<a class="link-row" href="#/knowledge/${k.id}"><b>${k.name}</b>${tag(`trust ${k.trust}`)}<span class="d">${k.purpose}</span></a>`)}</div>` : html`<div class="empty-line">None linked.</div>` })}
          ${card({ icon: "compass", title: "Guidelines", tag: a.guidelines.length || "", body: docRows(a.guidelines, "guideline") })}
          ${card({ icon: "plug", title: "Connectors", tag: a.connectors.length || "", body: connectors })}
          ${card({ icon: "send", title: "Permissions", aside: `default: ${s.permissions.default}`, body: a.actions.length ? actions : html`<div class="empty-line">No actions defined in actions.yaml.</div>`, note: "auto runs without asking · approve waits in the inbox · never is refused" })}
          ${card({ icon: "shield", title: "Capabilities", tag: capRows.length || "", body: capRows.length ? tbl(["Kind", "Grant"], capRows) : html`<div class="empty-line">Nothing beyond reading its workspace.</div>`, note: hangarRun ? "A tool run by Hangar is a list of fixed commands the run can call with typed values; Hangar runs them outside the sandbox, so the run never holds the program or its credentials." : "" })}
          ${confinementFold(a)}
        </div>
      </div>`);
    detail.querySelector("[data-run]").onclick = () => startRun(a);
    detail.querySelector("[data-change]")?.addEventListener("click", () => openChangeBox(detail.querySelector("#change-slot"), a, () => showDetail()));
    // A redraw of this page does not lose a sentence half-typed in the Change… box.
    restoreChangeBox(detail.querySelector("#change-slot"), a, () => showDetail());
    api(`/automations/${a.id}/change/last`).then((c) => {
      const slot = detail.querySelector("#change-card-slot");
      if (!slot || !c) return;
      slot.innerHTML = v(lastChangeCard(c));
      wireUndo(slot, c, () => showDetail());
    }).catch(() => {});
    showShare(detail.querySelector("#share-card-slot"), a.id, () => showDetail());
    showImportCard(detail.querySelector("#import-card-slot"), a.id, () => showDetail());
    detail.querySelector("[data-export]")?.addEventListener("click", () => exportFlow(a));
    detail.querySelector("[data-runwith]")?.addEventListener("click", () => startRun(a, { choose: true }));
    detail.querySelector('#tool-card select[name="agent"]')?.addEventListener("change", async (e) => {
      const to = e.target.value;
      try {
        await put(`/automations/${a.id}/agent`, { agent: to });
        toast(`${a.name} now runs on ${AGENT_NAME[to]} · saved to ${a.dir}/automation.yaml`, "ok");
      } catch (err) {
        e.target.value = a.agent;
        toast(`Not switched: ${err.message}. automation.yaml is unchanged.`, "bad");
      }
      showDetail();
      refresh();
    });
    detail.querySelectorAll("[data-health]").forEach((b) => (b.onclick = () => checkHealth(a.id)));
    detail.querySelectorAll("[data-fixp]").forEach((b) => (b.onclick = () => fixProblem(a.problems[Number(b.dataset.fixp)])));
    descLine(detail.querySelector(".descline-host"), a.description_status, { kind: "automation", id: a.id }, { onChange: () => showDetail() });
    detail.querySelectorAll("[data-addhost]").forEach((b) => (b.onclick = async () => {
      if (await applyGrant(a.id, { kind: "host", value: b.dataset.addhost, warning: `Every program a run may start can then reach ${b.dataset.addhost}.` })) { await post(`/automations/${a.id}/health`).catch(() => {}); showDetail(); }
    }));
    const spendFact = detail.querySelector("#spend-fact");
    if (spendFact) {
      api(`/automations/${a.id}/spend`).then((sp) => {
        const t = sp.spent;
        const caps = [sp.monthly_usd, sp.home_monthly_usd].filter((c) => c != null);
        const cap = caps.length ? Math.min(...caps) : null;
        const amount = t.usd > 0 || !t.tokens ? `$${t.usd.toFixed(2)}` : `${t.tokens} tokens`;
        spendFact.className = cap != null && t.usd >= cap ? "bad" : "";
        spendFact.title = sp.enforced;
        spendFact.textContent = (cap != null ? `${amount} of $${cap.toFixed(2)} this month` : `${amount} this month`) + (t.held > 0 ? ` · $${t.held.toFixed(2)} held for runs in flight` : "");
      }).catch(() => {});
    }
    showWhy(detail.querySelector(".why-host"), a.id, () => showDetail());
    // #44: "auto since <date>" on an action whose autopilot is on.
    api("/autopilots").then((all) => all.filter((n) => n.automation === a.id).forEach((n) => {
      const el = detail.querySelector(`.auto-since[data-action="${CSS.escape(n.action)}"]`);
      if (!el) return;
      el.textContent = `auto since ${n.since ? new Date(n.since).toLocaleDateString(undefined, { day: "numeric", month: "short" }) : "you wrote it"} · undo window ${n.window} · ${n.rules.join(" · ")} `;
      if (n.suggestion_id) { const link = document.createElement("a"); link.href = `#/inbox/${n.suggestion_id}`; link.textContent = "Undo…"; el.append(link); }
    })).catch(() => {});
    // #75: "send unless you stop it" on an action that has it.
    showSendAfter(detail.querySelector("#send-after-slot"), (n) => n.automation === a.id, () => showDetail());
    api("/send-afters").then((all) => all.filter((n) => n.automation === a.id).forEach((n) => {
      const el = detail.querySelector(`.auto-since[data-action="${CSS.escape(n.action)}"]`);
      if (!el) return;
      el.textContent = `send unless you stop it · ${n.delay} · last 30 days: ${n.sent} sent, ${n.stopped} stopped · ${n.rules.join(" · ")} `;
      if (n.suggestion_id) { const link = document.createElement("a"); link.href = `#/inbox/${n.suggestion_id}`; link.textContent = "Undo…"; el.append(link); }
    })).catch(() => {});
    showScope(detail.querySelector("#scope-slot"), a, () => showDetail());
    showLimits(detail.querySelector("#limits-slot"), a, () => showDetail());
    showHistory(detail.querySelector("#history-slot"), `/automations/${a.id}/history`);
    const learnSlot = detail.querySelector("#learning-slot");
    if (learnSlot) {
      api(`/automations/${a.id}/learning`).then(async (l) => {
        const scheduled = a.trigger.kind === "schedule";
        const decided = l.as_written + l.edited + l.rejected > 0 || l.proposals.length > 0;
        const m = await api(`/automations/${a.id}/model`).catch(() => null);
        const gv = await api(`/automations/${a.id}/gaps`).catch(() => null);
        const notes = await api(`/automations/${a.id}/grants`).catch(() => []);
        const hints = await api(`/automations/${a.id}/steps`).catch(() => []);
        const drops = await api(`/automations/${a.id}/drops`).catch(() => null);
        const offers = await loadOffers(`automation:${a.id}`);
        const grants = l.suggestions.filter(isGrant);
        // Soft limits (#25) are on the Limits card.
        const settings = { ...l, suggestions: l.suggestions.filter((x) => !isGrant(x) && !isLimit(x) && !isAutopilot(x) && !isShare(x)) };
        const shares = l.suggestions.filter((x) => isShare(x) && x.status === "pending");
        const inCard = !scheduled || decided;
        learnSlot.innerHTML = v(html`${offers.length && !inCard ? html`<div id="skip-offers">${offersBlock(offers)}</div>` : ""}${inCard ? learningCard(l, offers) : ""}${m ? modelCard(m) : ""}${shares.length ? card({ icon: "sparkle", title: "Learning", aside: "a rule shared with others", id: "share-learn", body: shares.map((x) => html`${shareRow(x)}${settingQuestion(x)}`), note: "Nothing is written until you click. The preview names every automation and file." }) : ""}${scheduled || settings.suggestions.length ? settingsCard(settings) : ""}${l.skip?.length ? skipCard(a, l.skip) : ""}${hints.length ? stepsCard(hints) : ""}${drops && (drops.drops || drops.proposal) ? dropsCard(drops, l.proposals) : ""}${grants.length || notes.length ? grantsCard(grants, notes) : ""}${gv?.lookup ? gapsCard(gv) : ""}`);
        wireOffers(learnSlot, offers, () => showDetail());
        learnSlot.querySelectorAll("[data-proposestep]").forEach((b) => (b.onclick = async () => {
          b.disabled = true;
          try {
            const p = await post(`/automations/${a.id}/steps/propose`, { title: b.dataset.proposestep });
            if (p) toast("A rule for the step is proposed", "ok", { href: `#/inbox/${p.id}`, label: "Open" });
            else toast("Your notes show no single rule for this step", "info");
            showDetail();
          } catch (e) { toast(e.message, "bad"); b.disabled = false; }
        }));
        learnSlot.querySelector("[data-proposedrops]")?.addEventListener("click", async (ev) => {
          ev.currentTarget.disabled = true;
          try {
            const p = await post(`/automations/${a.id}/drops/propose`);
            if (p) toast("A rule for the findings you drop is proposed", "ok", { href: `#/inbox/${p.id}`, label: "Open" });
            else toast("Your drops show no single kind of finding", "info");
            showDetail();
          } catch (e) { toast(e.message, "bad"); showDetail(); }
        });
        const check = learnSlot.querySelector("[data-checkgaps]");
        if (check) check.onclick = async () => {
          check.disabled = true;
          try {
            await post(`/automations/${a.id}/gaps/check`);
            showDetail();
          } catch (err) { toast(err.message, "bad"); check.disabled = false; }
        };
        learnSlot.querySelectorAll("[data-dismissgap]").forEach((b) => (b.onclick = async () => {
          try {
            await post(`/automations/${a.id}/gaps/${b.dataset.dismissgap}/dismiss`, { cases: Number(b.dataset.cases) });
            toast("Dismissed: it shows again if it misses in two more cases", "ok");
            showDetail();
          } catch (err) { toast(`Not dismissed: ${err.message}`, "bad"); showDetail(); }
        }));
        learnSlot.querySelector("[data-modelcheck]")?.addEventListener("click", async () => { if (await checkModel(a, m.offer)) showDetail(); });
        learnSlot.querySelector("[data-trialstart]")?.addEventListener("click", async () => { if (await startTrial(a, m.trial_offer)) showDetail(); });
        learnSlot.querySelector("[data-trialstop]")?.addEventListener("click", async () => {
          try { await post(`/automations/${a.id}/model/trial/stop`); toast("Trial stopped", "info"); showDetail(); } catch (e) { toast(e.message, "bad"); }
        });
        const byId = (id) => l.suggestions.find((x) => x.id === id);
        for (const [attr, act] of [["undo", undoSetting]]) {
          learnSlot.querySelectorAll(`[data-${attr}]`).forEach((b) => (b.onclick = async () => { if (await act(byId(b.dataset[attr]))) showDetail(); }));
        }
        bindSettings(learnSlot, byId, () => showDetail());
        learnSlot.querySelector("[data-learn]")?.addEventListener("click", async () => {
          try {
            const p = await post(`/automations/${a.id}/learn`);
            if (p) toast("A rule is proposed", "ok", { href: `#/inbox/${p.id}`, label: "Open" });
            else toast("Nothing to propose from your decisions yet", "info");
            showDetail();
          } catch (e) { toast(e.message, "bad"); }
        });
        learnSlot.querySelectorAll("[data-revert]").forEach((b) => (b.onclick = async () => {
          try {
            await post(`/proposals/${b.dataset.revert}/revert`, undefined, l.proposals.find((r) => r.id === b.dataset.revert)?.seen);
            toast(`Rule removed from ${l.file}`, "ok");
            showDetail();
          } catch (e) { toast(e.message, "bad"); }
        }));
      }).catch(() => {});
    }
    const evalSlot = detail.querySelector("#evals-slot");
    if (evalSlot) {
      api(`/automations/${a.id}/evals`).then((ev) => {
        const open = evalSlot.querySelector("details[open]");
        evalSlot.innerHTML = v(evalsCard(a, ev));
        if (open) evalSlot.querySelector("details")?.setAttribute("open", "");
        evalSlot.querySelector("[data-runevals]")?.addEventListener("click", () => runEvals(a, ev));
        evalSlot.querySelector("[data-acceptevals]")?.addEventListener("click", async (e) => {
          try {
            await post(`/eval-sets/${e.currentTarget.dataset.acceptevals}/accept`);
            toast("This set is now the baseline", "ok");
            showDetail();
          } catch (err) { toast(err.message, "bad"); }
        });
      }).catch(() => {});
    }
    const evSlot = detail.querySelector("#events-slot");
    if (evSlot) {
      api(`/automations/${a.id}/events`).then((events) => {
        evSlot.innerHTML = v(eventsCard(events));
        evSlot.querySelectorAll("[data-runevent]").forEach((b) => (b.onclick = async () => {
          b.disabled = true;
          try {
            const run = await post(`/automations/${a.id}/events/${encodeURIComponent(b.dataset.runevent)}/run`);
            toast("Run started on that event", "ok", { href: `#/runs/${run.id}`, label: "Watch it" });
          } catch (e) { toast(e.message, "bad"); b.disabled = false; }
        }));
      }).catch(() => {});
    }
    tagEditor = tagLine(detail.querySelector(".tagline-host"), {
      tags: a.tags,
      endpoint: `/automations/${a.id}/tags`,
      filterHref: tagHref("#/automations"),
      file: `automations/${a.id}/automation.yaml`,
      onSaved: (tags) => { a.tags = tags; refresh(); },
    });
    detail.querySelector("[data-poll]")?.addEventListener("click", async () => {
      try { const runs = await post(`/automations/${a.id}/poll`); toast(runs.length ? `${runs.length} new run(s)` : "No new events", "info"); } catch (e) { toast(e.message, "bad"); }
    });
    detail.querySelector("[data-pause]")?.addEventListener("click", async () => {
      await post(`/automations/${a.id}/pause`, { paused: !a.state.paused });
      toast(a.state.paused ? "Resumed" : "Paused", a.state.paused ? "ok" : "warn");
      showDetail();
    });
  }

  let current = null;
  async function showDetail() {
    selectPane(!!p.id);
    if (!p.id) {
      current = null;
      tagEditor = null;
      detail.innerHTML = v(autos.length
        ? empty("Select an automation", "You will see its trigger, steps, linked skills, knowledge and guidelines, what it may do, its health and its runs.", { icon: "bot" })
        : empty("Nothing here yet.", "An automation is a folder: automations/<id>/automation.yaml, with an optional runbook, skills/ and guidelines/. Run hangar init to start from two examples.", { icon: "bot" }));
      return;
    }
    const broken = autos.find((x) => x.id === p.id && x.broken);
    if (broken) {
      setCrumbs(["Build", { label: "Automations", href: "#/automations" }, p.id]);
      const h = await post(`/automations/${p.id}/health`).catch(() => null);
      const probs = ((await api("/definitions/problems").catch(() => [])) || []).filter((x) => x.file.startsWith(`automations/${p.id}/`) && x.fixable);
      detail.innerHTML = v(html`${head(p.id, ["cannot load"])}${alert("This automation's definition cannot be loaded.", html`${h ? h.checks.map((c) => html`<div>${ticks(c.detail)}${c.remedy ? html` <span class="muted">${ticks(c.remedy)}</span>` : ""}</div>`) : ""}${probs.map((x, i) => html`<div>${x.fix ? html`<span class="sub2 ok">Hangar can fix this: ${x.fix}.</span> ` : ""}${btn("Fix…", { cls: "sm", icon: x.fix ? "check" : "", data: { fixb: String(i) } })}</div>`)}<div class="muted">It does not run while its file does not load.</div>`, "bad")}`);
      detail.querySelectorAll("[data-fixb]").forEach((b) => { b.onclick = () => fixProblem(probs[Number(b.dataset.fixb)], () => showDetail()); });
      return;
    }
    const a = await load(detail, () => api(`/automations/${p.id}`), { skel: skelDetail(4), what: "this automation" });
    if (a) { current = a; renderDetail(a); }
  }

  const target = () => {
    const id = document.querySelector("#view .list .row.kb")?.dataset.id;
    return id && id !== current?.id ? autos.find((x) => x.id === id) : current;
  };
  const stopKeys = pageKeys({
    "#": () => tagEditor?.edit(),
    r: async () => {
      const t = target();
      if (!t) return;
      try {
        await startRun(t.spec ? t : await api(`/automations/${t.id}`));
      } catch (e) { toast(e.message, "bad"); } // a row that cannot load (#40 WEB-F12)
    },
    h: () => { const t = target(); if (t) checkHealth(t.id); },
  });

  rowsEl.innerHTML = v(skelRows(4));
  await load(rowsEl, refresh, { what: "automations" });
  await showDetail();
  const stop = onChange(["run", "registry", "health", "trigger", "case", "description", "proposal", "eval"], async (c) => {
    await refresh();
    const isBroken = autos.some((x) => x.id === p.id && x.broken);
    if (p.id && !isBroken && !(document.activeElement && detail.contains(document.activeElement))) {
      const open = [...detail.querySelectorAll("details[open]")].map((d) => d.querySelector("b")?.textContent);
      const a = await api(`/automations/${p.id}`).catch(() => null);
      if (a) {
        current = a;
        renderDetail(a);
        detail.querySelectorAll("details").forEach((d) => { if (open.includes(d.querySelector("b")?.textContent)) d.open = true; });
      }
    }
  }, 600);
  return {
    async update(next) {
      p = next;
      await refresh();
      await showDetail();
    },
    teardown() { stop(); stopKeys(); },
  };
}

