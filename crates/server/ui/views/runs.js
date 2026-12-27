// Runs: every execution of an automation, its result, what it produced, and
// the full transcript. Cases (threads of related runs) open from here too.

import { api, post } from "../api.js";
import {
  html, raw, v, row, tabs, dhead, head, card, btn, empty, alert, skelRows, skelDetail, tbl, code, pill, lnk, label, meta,
  runRing, runPill, closurePill, pri, own, itemStatus, ticks, checkRing, field, input, grid, kv, check, diff,
} from "../components.js";
import { layout, load, patch, hashFor, ago, at, toast, dialog, heldWhileEditing } from "../page.js";
import { onChange } from "../live.js";
import { serialDraw, stamp, latestAsk } from "../redraw.js";
import { setCrumbs } from "../shell.js";
import { fmtDuration, usd } from "../utils.js";
import { md } from "../md.js";
import { applyGrant } from "../grants.js";
import { overSoftAlert } from "../limits.js";
import { questionOf } from "../question.js";
import { bindQuestion } from "../question-bind.js";

const FILTERS = [
  ["All", "all", ""],
  ["Active", "active", "status=queued,running"],
  ["Needs attention", "open", "closure=open&status=succeeded,failed,blocked,cancelled"],
  ["Failed", "failed", "status=failed,blocked"],
];

/** #14 self-healing: a run that one of its own limits stopped, and which setting it was. */
const hours = (secs) => (secs < 60 ? `${secs} s` : secs % 3600 === 0 ? `${secs / 3600} h` : `${Math.round(secs / 60)} min`);
function stopAlert(r) {
  const s = r.stop;
  const file = html`<span class="mono">automations/${r.automation_id}/automation.yaml</span>`;
  const can = !r.eval && !r.trip;
  if (s.kind === "timeout") {
    return alert(`Timed out after ${hours(s.limit_secs)}.`, html`It ran into its time limit (<span class="mono">timeout_secs</span>${s.limit_secs === 7200 ? ", the 2-hour default" : ""}). If the work is slow rather than stuck, give it more time.`, "bad",
      can && s.limit_secs < 4 * 3600 ? btn("Raise its timeout…", { cls: "sm", icon: "plus", data: { raise: "1" } }) : "");
  }
  const cap = `$${s.cap_usd.toFixed(2)}`;
  if (s.source === "own") {
    return alert(`Stopped at its run cap: ${cap}.`, html`Claude Code stopped when this run had spent its own cap (<span class="mono">executor.max_budget_usd</span> in ${file}).`, "bad",
      can ? btn("Raise its run cap…", { cls: "sm", icon: "plus", data: { raise: "1" } }) : "");
  }
  if (s.source === "per_run") {
    return alert(`Stopped at the home's per-run cap: ${cap}.`, html`Every Claude Code run stops there. To allow more, raise <span class="mono">budget.per_run_usd</span> in hangar.yaml; it applies to every automation, so Hangar does not change it for you.`, "bad");
  }
  if (s.source === "month") {
    return alert(`Stopped at what this month left: ${cap}.`, html`A monthly budget (<span class="mono">budget.monthly_usd</span>) was nearly spent. It runs again next month, or when you raise that budget.`, "bad");
  }
  return alert(`Stopped at this run's own cap: ${cap}.`, "The cap was set when this run was started (a re-run's cost cap, or an eval's).", "bad");
}

async function raiseLimit(r) {
  let x;
  try {
    x = await post(`/runs/${r.id}/raise`, { dry_run: true });
  } catch (e) { toast(e.message, "bad"); return; }
  const what = x.field === "timeout_secs" ? "timeout" : "run cap";
  const to = x.field === "timeout_secs" ? hours(Number(x.to)) : `$${Number(x.to).toFixed(2)}`;
  const lines = x.diff.split("\n").filter(Boolean).map((l) => [l[0] === "+" || l[0] === "-" ? l[0] : "", l.replace(/^[+-] ?/, "")]);
  const d = await dialog(`Raise ${r.automation_id}'s ${what}?`, html`<div>Hangar changes one line in <span class="mono">${x.file}</span>:</div>${diff(lines)}${x.note ? html`<div class="muted">${x.note}</div>` : ""}${x.field === "timeout_secs" ? html`<div class="muted">If runs keep timing out, the work may be stuck rather than slow.</div>` : ""}`,
    html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn(`Raise to ${to}`, { kind: "primary", icon: "plus", data: { act: "yes" } })}`, { icon: "plus", wide: true });
  if (d?.act !== "yes") return;
  try {
    const done = await post(`/runs/${r.id}/raise`, { dry_run: false });
    toast(`${what === "timeout" ? "Timeout" : "Run cap"} raised to ${to} · saved to ${done.file}`, "ok");
  } catch (e) { toast(`Not changed: ${e.message}`, "bad"); }
}

/** #73: where a run stands in a chain of automatic retries, as the list says it. */
const hhmm = (iso) => new Date(iso).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
function retryTag(r) {
  const a = r.context?.auto_retry;
  if (!a) return "";
  if (a.attempt > 0) return html`<span class="info">retried automatically (${a.attempt} of ${a.of})</span>`;
  if (r.retrying_at) return html`<span class="info">retrying at ${hhmm(r.retrying_at)}</span>`;
  return a.not_retried ? html`<span class="muted">not retried</span>` : a.cause ? html`<span class="muted">retried automatically</span>` : "";
}
const PASSING = {
  rate_limited: "The provider rate-limited it",
  unavailable: "The provider was down or overloaded",
  network: "The tool could not reach the provider",
  timeout: "It timed out before it made a single tool call",
};
const tryName = (n, max) => (n === 0 ? "First try" : `Retry ${n} of ${max}`);
/** The attempts of a chain, each linked, and the retry that waits. */
function attemptsCard(x, r) {
  const rows = x.attempts.map((a) => [tryName(a.attempt, x.max), a.id === r.id ? html`<b>this run</b>` : lnk("open", `#/runs/${a.id}`), runPill(a.status), hhmm(a.at)]);
  if (x.next) rows.push([tryName(x.next.attempt, x.max), html`<span class="muted">waits until ${hhmm(x.next.due_at)}</span>`, pill("waiting", "info"), ""]);
  return card({
    icon: "refresh", title: "Automatic retries", tag: `${rows.length} of ${x.max + 1} tries`, id: "retries-card",
    body: tbl(["Try", "Run", "Result", ["When", "nw"]], rows),
    note: "A run that failed because of a rate limit, a provider that is down or a lost connection is tried again by itself, up to twice, only when it cannot have acted yet. Hangar decides that from what the tool reports, never from what the run said.",
  });
}
/** What the run page says about automatic retries; `failure` is true when it also stands for the failure alert. */
function retryBlock(r) {
  const x = r.auto_retry;
  if (!x) return { html: "", failure: false };
  const failed = r.status === "failed";
  const cause = x.cause ? `${PASSING[x.cause] || "It failed for a passing reason"}, a cause that passes on its own.` : "";
  // A run that one of its own limits stopped keeps that alert, with its button: this block never hides or repeats it.
  const stopped = !!r.stop;
  const later = x.attempts.some((a) => a.attempt > x.attempt);
  if (failed && x.next && x.next.after === r.id) {
    return { failure: !stopped, html: html`${alert(`Retrying automatically at ${hhmm(x.next.due_at)} (${x.next.attempt} of ${x.max}).`, html`${cause} Hangar runs it again then and tells you only if the last try fails too: nothing is asked of you now. Retry in the header starts it now and cancels this one.${r.error && !stopped ? html` <span class="muted">${ticks(r.error)}</span>` : ""}`, "info")}${attemptsCard(x, r)}` };
  }
  if (!failed && x.attempt > 0) {
    const active = r.status === "queued" || r.status === "running";
    const lead = active ? `Retried automatically (${x.attempt} of ${x.max}).` : r.status === "succeeded" ? `It worked on automatic retry ${x.attempt} of ${x.max}.` : `Automatic retry ${x.attempt} of ${x.max} ended ${r.status}.`;
    return { failure: false, html: html`${alert(lead, active && x.attempt === x.max ? "The last automatic try. If it fails too, you get the usual failed-run alert, naming the retries." : "", "info")}${attemptsCard(x, r)}` };
  }
  if (failed && later) {
    // Not the last try: Hangar retried it, so this run's failure is not the alert you get; the last try's is.
    return { failure: false, html: html`${alert("This try failed, and Hangar retried it automatically.", "Open the later tries below: if the last one fails too, its page is the one alert you get.", "info")}${attemptsCard(x, r)}` };
  }
  if (failed) {
    const n = x.attempt;
    const lead = n > 0 ? `The run failed, after ${n} automatic ${n === 1 ? "retry" : "retries"}.` : "The run failed.";
    // With every retry used the sentence below says it; before that, the reason a retry did not follow is the news.
    const why = x.why_not && n < x.max ? html`It was not retried on its own: ${x.why_not}. ` : "";
    const over = n > 0 ? "The retries are over, so this is the one alert you get. Retry in the header runs it again." : "";
    return { failure: !stopped, html: html`${alert(lead, html`${stopped || !r.error ? "" : html`${ticks(r.error)}. `}${why}${over}`, "bad")}${x.attempts.length > 1 ? attemptsCard(x, r) : ""}` };
  }
  return { failure: false, html: "" };
}

export async function renderRuns(host, params) {
  const { list, detail, select: selectPane } = layout(host, "split");
  let p = params;
  let runs = [];
  let stopTranscript = null;
  const filter = () => FILTERS.find((f) => f[1] === (p.query.get("show") || "all")) || FILTERS[0];

  list.innerHTML = v(html`<div class="list-top"></div><div class="rows"></div>`);
  const top = list.querySelector(".list-top");
  const rowsEl = list.querySelector(".rows");

  const asked = latestAsk();
  async function refresh() {
    const fresh = asked();
    const q = new URLSearchParams(filter()[2]);
    if (p.query.get("automation")) q.set("automation", p.query.get("automation"));
    q.set("limit", "300");
    const answer = await api(`/runs?${q}`);
    if (!fresh()) return;
    runs = answer;
    patch(top, tabs(FILTERS.map(([l, key]) => [l, null, key]), filter()[1], "", { hrefFor: (key) => hashFor("#/runs", { show: key, automation: p.query.get("automation") || "" }) }));
    if (!runs.length) {
      patch(rowsEl, empty("No runs here.", "Start one from an automation's page.", { icon: "runs" }));
      return;
    }
    patch(rowsEl, runs.map((r) => row(runRing(r.status), html`<a href="${hashFor(`#/runs/${r.id}`, p.query)}">${r.title}</a>`, ago(r.created_at),
      meta([r.waiting_for === "verify" ? html`<span class="warn">waiting for Verify safety</span>` : label(r.status), r.automation_id, label(r.trigger), retryTag(r), r.possible_injection ? html`<span class="bad">possible injection</span>` : r.status !== "queued" && r.status !== "running" && r.closure !== "closed" ? label(r.closure) : ""]), { on: r.id === p.id, id: r.id })));
  }

  rowsEl.addEventListener("click", (e) => {
    const r = e.target.closest(".row");
    if (r && !e.target.closest("a")) location.hash = hashFor(`#/runs/${r.dataset.id}`, p.query);
  });

  async function showDetail() {
    if (stopTranscript) { stopTranscript(); stopTranscript = null; }
    selectPane(!!p.id);
    if (!p.id) {
      detail.innerHTML = v(empty("Select a run", "Its summary, findings, action items, drafts and transcript are shown here.", { icon: "runs" }));
      return;
    }
    const want = p.id;
    const r = await load(detail, () => api(`/runs/${want}`), { skel: skelDetail(3), what: "this run" });
    // Another run was opened meanwhile: this answer is stale (#40 WEB-F08).
    if (!r || p.id !== want) return;
    renderRun(detail, r, { back: { href: hashFor("#/runs", p.query), label: "Runs" } });
    stopTranscript = streamTranscript(detail.querySelector("#tx"), r.id);
  }

  rowsEl.innerHTML = v(skelRows(6));
  await load(rowsEl, refresh, { what: "runs" });
  await showDetail();
  const stop = onChange(["run", "item", "draft"], async (c) => {
    await refresh();
    if (p.id && c && (c.id === p.id || c.kind !== "run")) {
      try {
        const want = p.id;
        const r = await api(`/runs/${want}`);
        // The owner opened another run while this one was read: it is not drawn into that page.
        if (p.id !== want) return;
        const open = [...detail.querySelectorAll("details[open]")].map((d) => d.id);
        const tx = detail.querySelector("#tx");
        renderRun(detail, r, { back: { href: hashFor("#/runs", p.query), label: "Runs" }, keepTranscript: tx });
        open.forEach((id) => { const d = detail.querySelector(`#${id}`); if (d) d.open = true; });
      } catch { /* gone */ }
    }
  }, 400);
  return {
    async update(next) {
      p = next;
      await refresh();
      await showDetail();
    },
    teardown() { stop(); if (stopTranscript) stopTranscript(); },
  };
}

const TOOL_NAME = { claude: "Claude Code", codex: "Codex", antigravity: "Antigravity" };
/** 62700 → "62.7k". */
const fmtTokens = (n) => (n >= 1e6 ? `${(n / 1e6).toFixed(1)}M` : n >= 1e3 ? `${(n / 1e3).toFixed(1)}k` : String(n));

const STEP_RING = { done: "pass", partial: "warn", failed: "fail", skipped: "skip" };
const crow = (st, lab, det) => html`<div class="check-row">${checkRing(st)}<span class="lab">${lab}</span><span class="det">${det}</span></div>`;
const when = (iso) => new Date(iso).toLocaleString(undefined, { weekday: "short", day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" });
const hoursLeft = (iso) => Math.round((new Date(iso) - Date.now()) / 36e5);

/** The Overview card: outcome, steps, what it missed, warnings, errors, context. */
function overviewCard(r, o) {
  const done = o.steps.filter((s) => s.status === "done").length;
  const outcome = r.status !== "succeeded" ? pill(label(r.status), r.status === "failed" ? "bad" : "warn") : o.missed.length ? pill("succeeded with gaps", "warn") : pill("succeeded", "ok");
  const counts = o.steps.length ? ["partial", "failed", "skipped"].map((k) => [k, o.steps.filter((s) => s.status === k).length]).filter(([, n]) => n).map(([k, n]) => `${n} ${k}`) : [];
  const deadline = o.deadline || r.case?.deadline;
  const refusedN = o.refused.reduce((n, g) => n + g.count, 0);
  return card({
    icon: "info", title: "Overview", aside: o.rerun_of ? html`re-run of ${lnk("an earlier run", `#/runs/${o.rerun_of}`)}${o.focus.length ? ` · only ${o.focus.join(", ")}` : ""}` : "from the result and the transcript",
    body: html`${grid(4, [
      kv("Outcome", outcome, o.steps.length ? `${done} of ${o.steps.length} steps done${counts.length ? `, ${counts.join(", ")}` : ""}` : "no step report"),
      kv("Cost", r.cost_usd != null ? usd(r.cost_usd) : r.tokens != null ? `${fmtTokens(r.tokens)} tokens` : "—", `${o.tool_calls} tool call(s)`),
      kv("Knowledge read", o.knowledge.length ? html`${o.knowledge.map((k, i) => html`${i ? html`<br>` : ""}<span class="mono">${k.id} @ ${k.version ? k.version.slice(0, 12) : "no version"}</span>`)}` : "none"),
      kv("Deadline", deadline ? when(deadline.at) : "none reported", deadline ? `${deadline.what || "deadline"}${hoursLeft(deadline.at) > 0 ? ` · in ${hoursLeft(deadline.at)} h` : " · passed"}` : ""),
    ])}
    <div class="checks">
      ${o.steps.map((s) => crow(STEP_RING[s.status] || "skip", s.title, s.note || label(s.status)))}
      ${o.missed.length ? crow("warn", "Missed", o.missed.join(" · ")) : ""}
      ${refusedN ? crow("warn", "Warnings", `${o.warnings.join(" · ")} · see Refused commands below`) : o.warnings.length ? crow("warn", "Warnings", o.warnings.join(" · ")) : ""}
      ${o.errors.length ? crow("fail", "Errors", html`${o.errors.map((e, i) => html`${i ? html`<br>` : ""}${ticks(e)}`)}`) : ""}
      ${!o.missed.length && !o.warnings.length && !o.errors.length && r.status === "succeeded" ? crow("pass", "Clean", "every step done, nothing refused, no errors") : ""}
    </div>`,
  });
}

/** The choices a refused group's question can carry out (the handlers are bound where the run is known). */
const GRANT_HANDLERS = { grant: null, leave: null };

/** Refused commands grouped by cause, with a one-click fix where one exists. */
function refusedCard(o) {
  if (!o.refused.length) return "";
  return card({
    icon: "shield", title: "Refused commands", tag: o.refused.reduce((n, g) => n + g.count, 0), id: "refused-card",
    body: html`<div class="checks">${o.refused.map((g, i) => html`<div class="check-row">${checkRing(g.fix ? "warn" : "skip")}<span class="lab">${g.label}<small>${g.count} command(s)</small></span><span class="det">${g.examples.map((x, j) => html`${j ? html`<br>` : ""}<span class="mono">${x}</span>`)}<br>${g.question ? questionOf(g.question, GRANT_HANDLERS) : g.fix ? btn(g.fix.kind === "tool" ? `Add ${g.fix.value} to tools` : `Add host ${g.fix.value}`, { cls: "sm", icon: "plus", data: { fix: String(i) } }) : html`<span class="muted">${g.advice}</span>`}</span></div>`)}</div>`,
    note: "A grant is written to automation.yaml only after you see the change. Each one widens what this automation may do, so Hangar recommends one only when the same refusal repeated and nothing is held.",
  });
}

/** "Re-run…": choose steps (failed, partial and skipped ones preselected), a note and a cost cap. */
async function rerunDialog(r, o, typed = {}) {
  const a = await api(`/automations/${r.automation_id}`).catch(() => null);
  const titles = (a?.spec?.steps || []).map((s) => s.title);
  const state = Object.fromEntries(o.steps.map((s) => [s.title, s.status]));
  const claude = (a?.agent || r.agent) === "claude";
  const body = html`<div class="form one" style="padding:0">
    ${titles.length ? html`<div class="field"><label>Steps to run</label><div class="stack">${titles.map((t, i) => check(html`${t}${state[t] ? html` <span class="muted">(${state[t]})</span>` : ""}`, !state[t] || state[t] !== "done", { name: `step${i}` }))}</div></div>` : html`<span class="muted">This automation has no steps; the whole job runs again.</span>`}
    ${field("Note for this run", input(typed.note || "", { name: "note", ph: "What to do differently" }))}
    ${claude ? field("Cost cap for this run", input(typed.cap || "", { name: "cap", ph: "dollars, e.g. 1.00" }), { help: "Claude Code only; empty keeps the automation's own cap." }) : ""}
    <span class="muted">It continues the same case, can read the previous run's workspace, and records which steps it re-ran.</span></div>`;
  const res = await dialog(`Re-run ${a?.name || r.automation_id}`, body, html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Re-run", { kind: "primary", icon: "refresh", data: { act: "yes" } })}`, { icon: "refresh" });
  if (!res || res.act !== "yes") return;
  const steps = titles.filter((_, i) => res.values[`step${i}`]);
  // An empty list means "every step" to the server: never send it for none ticked (#40 WEB-F07).
  // The dialog opens again with the note and cap as typed (#40 WEB-F07).
  if (titles.length && !steps.length) { toast("Tick at least one step to re-run.", "bad"); return rerunDialog(r, o, res.values); }
  const cap = parseFloat(res.values.cap || "");
  try {
    const n = await post(`/runs/${r.id}/rerun`, { steps: steps.length === titles.length ? [] : steps, note: res.values.note || null, max_budget_usd: Number.isFinite(cap) ? cap : null });
    toast("Re-run started", "ok", { href: `#/runs/${n.id}`, label: "Open" });
  } catch (e) { toast(e.message, "bad"); }
}

/** Signs of prompt injection Hangar judged from the run's own tool calls (#2).
 * Evidence is outside text: shown as plain text, never rendered. */
function tripCard(r) {
  const t = r.trip;
  const row = (s) => html`<div class="check-row">${checkRing(s.kind === "reported" || s.kind === "refusal_burst" ? "warn" : "fail")}<span class="lab">${s.label}<small>${s.kind === "reported" || s.kind === "refusal_burst" ? "flag only" : label(s.kind)}</small></span><span class="det"><span class="mono">${s.call}</span><br><span class="muted">${s.source}${s.line ? ` · transcript line ${s.line}` : ""}</span>${s.evidence ? html`<pre class="evidence">${s.evidence}</pre>` : ""}</span></div>`;
  return card({
    icon: "shield", title: "Possible prompt injection", tag: t.signals.length,
    right: t.waiting ? "" : pill("not an attack · released", "ok"),
    body: html`<div class="checks">${t.signals.map(row)}</div>`,
    note: t.waiting
      ? html`Hangar judged these from the run's own tool calls, not from what the agent said. Not an attack lifts the hold once no other run of this automation is waiting for a look; its drafts stay in the Inbox for you to approve. A repeat trips again.`
      : "You marked this run as not an attack. The hold is lifted; its drafts still wait in the Inbox for you.",
  });
}

const HOLD_HANDLERS = { review: null, release: null };
const BLOCKED_HANDLERS = { retry: null, checks: null, recheck: null };

/** The run detail, shared by the runs page and deep links. */
function renderRun(el, r, { back, keepTranscript = null }) {
  // Answers that come back later (the overview, a re-check) belong to this drawing of this run only: they are
  // dropped when the pane has been drawn again, for another run or this one.
  const current = stamp(el);
  setCrumbs(["Work", { label: "Runs", href: "#/runs" }, r.title]);
  const active = r.active;
  const facts = [
    lnk(r.automation_id, `#/automations/${r.automation_id}`),
    `${label(r.trigger)} run`,
    r.agent ? `${TOOL_NAME[r.agent] || r.agent}${r.model ? ` · ${r.model}` : ""}` : "",
    html`started ${ago(r.created_at, " ago")}`,
    r.status === "blocked" || !r.started_at ? (r.status === "queued" ? (r.waiting_for === "verify" ? "waiting for Verify safety" : "waiting for a slot") : r.status === "blocked" ? "did not start" : "") : active ? `running for ${fmtDuration(r.started_at, null)}` : `took ${fmtDuration(r.started_at, r.finished_at)}`,
    r.cost_usd != null ? usd(r.cost_usd) : r.tokens != null ? `${fmtTokens(r.tokens)} tokens` : "",
  ];
  const items = r.items.map((i) => ({ cells: [pri(i.priority), lnk(i.title, `#/items/${i.id}`), own(i.owner), itemStatus(i.status)], href: `#/items/${i.id}` }));
  const drafts = r.drafts.map((d) => ({ cells: [d.subject || d.action, d.action, pill(label(d.status), d.status === "pending" ? "warn" : d.status === "sent" ? "ok" : d.status === "failed" ? "bad" : ""), d.outcome || ""], href: `#/inbox/${d.id}` }));
  const size = (b) => (b < 1024 ? `${b} B` : `${(b / 1024).toFixed(1)} KB`);
  const toolCalls = (r.tool_calls || []).map((c) => [
    html`<span class="mono">${c.tool}</span>`,
    c.phase === "refused" ? html`<span class="muted">refused: ${c.reason || ""}</span>` : html`<span class="mono">${c.argv.join(" ")}</span>`,
    c.phase === "refused" ? pill("refused", "warn") : pill(c.exit === 0 ? `exit 0${c.bytes ? ` · ${size(c.bytes)}` : ""}` : `exit ${c.exit}`, c.exit === 0 ? "ok" : "bad"),
    new Date(c.at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" }),
  ]);
  const tm = (iso) => new Date(iso).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  const looked = (r.lookups || []).map((l) => [
    html`<span class="mono">${l.tool.replace(/^knowledge_/, "")}</span>`,
    l.query ? html`<span class="muted">${l.tool === "knowledge_entity" ? "a name" : "a query"} of ${l.query[0]} characters</span>` : l.key ? (l.pack ? lnk(html`<span class="mono">${l.key.replace(/^\d+\//, "")}</span>`, `#/knowledge/${l.pack}?node=${encodeURIComponent(l.key)}`) : html`<span class="mono">${l.key}</span>`) : l.after != null ? `generation ${l.after}` : l.pack || "",
    l.refused ? pill("refused", "warn") : `${l.results} result${l.results === 1 ? "" : "s"} · ${size(l.bytes)}`,
    tm(l.at),
  ]);
  const gens = (r.context?.knowledge || []).filter((k) => k.generation != null).map((k) => `${k.id} at generation ${k.generation}`).join(", ");
  const held = !!r.trip?.held;
  const retries = retryBlock(r);
  const findings = r.findings.map((f) => [pill(f.severity, f.severity === "blocker" ? "bad" : f.severity === "issue" ? "warn" : ""), f.title, f.detail || ""]);
  el.innerHTML = v(html`
    ${dhead(html`${runPill(r.status)}${r.status !== "queued" && r.status !== "running" && !r.eval ? closurePill(r.closure) : ""}${r.eval ? pill("eval", "info") : ""}${held ? pill("held", "bad") : ""}`,
      html`${active ? btn("Cancel", { icon: "x", data: { cancel: "1" } }) : html`${btn("Re-run…", { icon: "refresh", data: { rerun: "1" }, disabled: held || !!r.eval })}${btn("Retry", { icon: "refresh", data: { retry: "1" }, disabled: held || !!r.eval })}`}`, back)}
    ${head(r.title, facts)}
    ${r.eval && r.context?.candidate_rule ? alert("An eval run with a proposed rule.", html`It checked “${r.context.candidate_rule}” for ${r.automation_id}: the rule was in this run's guidelines only, as an accept would add it; nothing was written and nothing it proposed was acted on.`, "info") : ""}
    ${r.eval?.startsWith("trial:") ? alert(`A twin on ${r.model}: nothing it proposed was acted on.`, html`Hangar ran a real run's input again on ${r.model}, as an eval run, to compare models for ${lnk(r.automation_id, `#/automations/${r.automation_id}`)}. Its drafts and items are kept only in the comparison: none reached the Inbox or your action items, and it is not in the Runs list.`, "info") : ""}
    ${r.eval && !r.eval.startsWith("trial:") && !r.context?.candidate_rule ? alert("An eval run: nothing it proposed was acted on.", html`Run by ${lnk(`${r.automation_id}'s evals`, `#/automations/${r.automation_id}`)} with the event or inputs in its eval file, and connectors read-only. Its drafts and items are kept only in the eval's result: none reached the Inbox or your action items, and it is not in the Runs list.`, "info") : ""}
    ${r.waiting_for === "verify" ? alert("Waiting for Verify safety.", html`${TOOL_NAME[r.agent] || "The AI tool"} changed version and the new one has not passed Verify safety. Hangar is running the check itself; this run starts as soon as it passes, and is blocked if it fails or has not finished within 45 minutes. ${lnk("Open AI tools", "#/agents")}`, "info") : ""}
    ${held ? alert(`Possible prompt injection: ${r.automation_id} is held.`, `This run did something only a steered run would, after reading outside text. Until you decide, nothing from ${r.automation_id} runs or is carried out on its own: its auto drafts wait in the Inbox instead of being sent, and new events wait.`, "bad") : ""}
    ${r.question?.kind === "held" ? questionOf(r.question, HOLD_HANDLERS) : ""}
    ${r.trip ? tripCard(r) : ""}
    <div id="deadline-slot"></div>
    <div id="ov-slot"></div>
    ${overSoftAlert(r)}
    ${retries.html}
    ${retries.failure ? "" : r.stop ? stopAlert(r) : r.error ? alert(r.status === "blocked" ? "Blocked before it started." : "The run failed.", ticks(r.error), r.status === "blocked" ? "warn" : "bad") : ""}
    ${r.question?.kind === "blocked" ? questionOf(r.question, BLOCKED_HANDLERS) : ""}
    ${r.summary ? card({ icon: "info", title: "Summary", body: html`<div class="md">${md(r.summary)}</div>` }) : active ? card({ title: "Summary", body: html`<div class="empty-line">Running… the transcript below updates live.</div>` }) : ""}
    ${r.case ? card({ icon: "case", title: "Case", aside: r.case.title, right: html`${r.case.flag ? pill("flagged", "bad") : ""}${pill(r.case.status, r.case.status === "active" ? "info" : "")}${lnk("open the case", `#/cases/${r.case.id}`)}` }) : ""}
    ${findings.length ? card({ icon: "alert", title: "Findings", tag: findings.length, body: tbl(["Severity", "Finding", "Detail"], findings) }) : ""}
    ${card({ icon: "todo", title: "Action items", tag: items.length || "", body: items.length ? tbl(["Priority", "Item", "Owner", "Status"], items) : html`<div class="empty-line">No action items.</div>`, note: r.closure === "open" && !active ? "The run stays open until every required item is done or dropped." : "" })}
    ${looked.length ? card({ icon: "layers", title: "Knowledge it looked up", tag: looked.length, aside: gens, id: "lookups-card", body: tbl(["Call", "Looked at", "Result", ["When", "nw"]], looked), note: "Hangar logs what each call looked at and how much came back, never the text or the query itself. The run read a snapshot of the packs it links, as they were when it started." }) : ""}
    ${toolCalls.length ? card({ icon: "terminal", title: "Tools Hangar ran", tag: toolCalls.length, body: tbl(["Command", "Ran", "Result", ["When", "nw"]], toolCalls), note: "Hangar ran these for the run, outside its sandbox, with the program's own credentials; the run only saw the output." }) : ""}
    ${drafts.length ? card({ icon: "send", title: "Drafts", tag: drafts.length, body: tbl(["Draft", "Action", "Status", "Outcome"], drafts) }) : ""}
    ${(Object.keys(r.inputs || {}).length || r.event) ? card({ title: "Inputs and event", body: html`<div class="pad">${code(JSON.stringify({ inputs: r.inputs, event: r.event ?? undefined }, null, 2), { lang: "json" })}</div>` }) : ""}
    <details class="card fold" id="prompt-fold"><summary class="h">${raw('<svg class="i" viewBox="0 0 24 24"><path d="M6 9l6 6 6-6"/></svg>')}<b>Prompt sent</b><span class="muted">the task and the appended system prompt</span></summary><div class="pad" id="prompt-body"><span class="muted">Loading…</span></div></details>
    ${card({ icon: "terminal", title: "Transcript", aside: active ? "live" : "", body: r.status === "blocked" ? html`<div class="empty-line">The run never started, so there is no transcript.</div>` : html`<div class="tx" id="tx-slot"></div>` })}`);
  const slot = el.querySelector("#tx-slot");
  if (slot && keepTranscript) slot.replaceWith(keepTranscript);
  else if (slot) slot.id = "tx";
  el.querySelector("#prompt-fold").addEventListener("toggle", async (e) => {
    if (!e.target.open) return;
    const pr = await api(`/runs/${r.id}/prompt`).catch(() => null);
    el.querySelector("#prompt-body").innerHTML = v(pr && pr.prompt ? html`<div class="stack">${code(pr.prompt, { lang: "text" })}${code(pr.system_prompt || "", { lang: "text" })}<span class="muted">Workspace: <span class="mono">${pr.workspace}</span></span></div>` : html`<span class="muted">No prompt was recorded (the run never reached its executor).</span>`);
  });
  el.querySelector("[data-cancel]")?.addEventListener("click", async () => {
    try { await post(`/runs/${r.id}/cancel`); toast("Cancelling", "info"); } catch (e) { toast(e.message, "bad"); }
  });
  el.querySelector("[data-raise]")?.addEventListener("click", () => raiseLimit(r));
  const retry = async () => {
    try { const n = await post(`/runs/${r.id}/retry`, undefined, r.seen); toast("Retrying", "info", { href: `#/runs/${n.id}`, label: "Open" }); return undefined; } catch (e) { toast(e.message, "bad"); return false; }
  };
  el.querySelector("[data-retry]")?.addEventListener("click", retry);
  // The hold and a blocked run ask their question (#46): the handlers are the old buttons' own.
  if (r.question?.kind === "held") {
    bindQuestion(el.querySelector('.q[data-q-kind="held"]'), r.question, {
      review: () => { toast(`${r.automation_id} stays held until you decide.`, "info"); return undefined; },
      release: async () => {
        try {
          await post(`/runs/${r.id}/not-an-attack`, undefined, r.seen);
          const pending = r.drafts.filter((d) => d.status === "pending").length;
          toast(`Hold lifted on ${r.automation_id}${pending ? ` · ${pending === 1 ? "its draft waits" : `${pending} drafts wait`} in the Inbox` : ""}`, "ok", pending ? { href: "#/inbox", label: "Open" } : undefined);
          return undefined;
        } catch (e) { toast(e.message, "bad"); return false; }
      },
    }, { id: `${r.id}:held` });
  } else if (r.question?.kind === "blocked") {
    bindQuestion(el.querySelector('.q[data-q-kind="blocked"]'), r.question, {
      retry,
      checks: () => { location.hash = `#/automations/${r.automation_id}`; return undefined; },
      // The same check the automation's page runs; the run is read again so the question follows the new report.
      recheck: async () => {
        try {
          await post(`/automations/${r.automation_id}/health`);
          toast("Checked again", "ok");
          const fresh = await api(`/runs/${r.id}`);
          if (!current()) return undefined;
          renderRun(el, fresh, { back, keepTranscript: el.querySelector("#tx") });
          return undefined;
        } catch (e) { toast(e.message, "bad"); return false; }
      },
    }, { id: `${r.id}:blocked` });
  }
  // The overview reads the transcript, so it arrives after the page.
  if (active || r.status === "queued") return;
  api(`/runs/${r.id}/overview`).then((o) => {
    if (!current()) return;
    const slot = el.querySelector("#ov-slot");
    if (!slot) return;
    slot.innerHTML = v(html`${overviewCard(r, o)}${refusedCard(o)}`);
    slot.querySelectorAll("[data-fix]").forEach((b) => (b.onclick = () => applyGrant(r.automation_id, o.refused[Number(b.dataset.fix)].fix)));
    // The same grant dialog the button opened, now behind the question's Add button; the first group takes Enter.
    const asked = o.refused.filter((g) => g.question);
    slot.querySelectorAll("#refused-card .q").forEach((block, k) => {
      const g = asked[k];
      bindQuestion(block, g.question, {
        grant: () => applyGrant(r.automation_id, g.fix),
        leave: () => { toast("Left as is: its next run is refused the same way", "info"); return undefined; },
      }, { id: `${r.id}:${g.label}`, primary: k === 0 && !r.question });
    });
    const rerun = el.querySelector("[data-rerun]");
    if (rerun) rerun.onclick = () => rerunDialog(r, o);
    const deadline = o.deadline || r.case?.deadline;
    const pendingDrafts = r.drafts.filter((d) => d.status === "pending").length;
    const left = deadline ? hoursLeft(deadline.at) : null;
    if (deadline && left > 0 && left <= 24 && (pendingDrafts || r.items.some((i) => i.priority === "required" && !["done", "dropped"].includes(i.status)))) {
      el.querySelector("#deadline-slot").innerHTML = v(alert(`Deadline in ${left} h: ${deadline.what || "the deadline"}, ${when(deadline.at)}.`, pendingDrafts ? html`${pendingDrafts} draft(s) still waiting. ${lnk("Open the inbox", "#/inbox")}` : "Required items are still open.", "warn"));
    }
  }).catch(() => {});
}

// ---- transcript -------------------------------------------------------------------

const NOISE = new Set(["hook_started", "hook_response", "commands_changed", "status"]);
const clip = (s, n = 600) => (s.length > n ? html`${s.slice(0, n)}<span class="clip">… (${s.length - n} more characters)</span>` : s);

function toolSummary(name, input = {}) {
  const pick = input.command || input.file_path || input.path || input.pattern || input.url || input.skill || input.query || input.description;
  return pick ? `${name}: ${pick}` : name;
}

/** A message's content as a list of parts: a string is one text part, and
 *  anything that is not an object is dropped (#40 WEB-F06). */
const contentParts = (content) => (typeof content === "string" ? [{ type: "text", text: content }] : Array.isArray(content) ? content : []).filter((c) => c && typeof c === "object");

/** One transcript line as `[kind, class, text, mono]`, or null to skip it. */
export function describe(line) {
  if (typeof line === "string") return ["output", "", line, true];
  if (!line || typeof line !== "object") return ["event", "", JSON.stringify(line) ?? String(line), true];
  const t = line.type;
  if (t === "system") {
    if (NOISE.has(line.subtype)) return null;
    if (line.subtype === "init") return ["start", "", line.agent ? `${line.agent}${line.model ? ` · ${line.model}` : ""}` : `${line.model || "Claude"} · ${(line.tools || []).length} tools available`, false];
    return null;
  }
  if (t === "assistant") {
    const parts = contentParts(line.message?.content).map((c) => {
      if (c.type === "text") return [line.agent || "Claude", "", c.text, false];
      if (c.type === "tool_use") return ["tool", "tool", toolSummary(c.name, c.input), true];
      if (c.type === "thinking") return null;
      return null;
    }).filter(Boolean);
    return parts.length ? parts : null;
  }
  if (t === "user") {
    const parts = contentParts(line.message?.content).filter((c) => c.type === "tool_result").map((c) => {
      const text = typeof c.content === "string" ? c.content : contentParts(c.content).map((x) => x.text || "").join("\n");
      return [c.is_error ? "error" : "result", c.is_error ? "err" : "res", text, true];
    });
    return parts.length ? parts : null;
  }
  if (t === "result") return ["done", line.is_error ? "err" : "res", `${label(line.subtype || "")}${line.num_turns ? ` · ${line.num_turns} turns` : ""}${line.total_cost_usd != null ? ` · ${usd(line.total_cost_usd)}` : ""}${line.tokens != null ? ` · ${fmtTokens(line.tokens)} tokens` : ""}${(line.permission_denials || []).length ? ` · ${line.permission_denials.length} tool call(s) denied` : ""}`, false];
  if (t === "rate_limit_event") return null;
  return ["event", "", JSON.stringify(line).slice(0, 300), true];
}

/** One line's markup. A line that cannot be read is a plain `event` row, so
 *  one odd line never stops the lines after it (#40 WEB-F06). */
export function lineHtml(line) {
  let d;
  try { d = describe(line); } catch { d = ["event", "", String(JSON.stringify(line) ?? line).slice(0, 300), true]; }
  if (!d) return "";
  const rows = Array.isArray(d[0]) ? d : [d];
  return rows.map(([k, c, text, mono]) => v(html`<div class="ln"><span class="k ${c}">${k}</span><span class="v${mono ? " mono" : ""}">${clip(String(text))}</span></div>`)).join("");
}

/** The server sends a transcript in pages of this many lines. */
const TRANSCRIPT_PAGE = 2000;
/** The most lines the page draws; past it the view says it was cut. */
const TRANSCRIPT_CAP = 20000;

const noteLine = (id, kind, cls, text) => v(html`<div class="ln" id="${id}"><span class="k ${cls}">${kind}</span><span class="v">${text}</span></div>`);

/** Load the transcript, page after page until it is all here, and keep
 *  appending as the run writes it (#40 WEB-F05: a finished run's lines past
 *  the first page were never asked for). */
function streamTranscript(el, runId) {
  if (!el) return () => {};
  let next = 0;
  let busy = false;
  let capped = false;
  const pull = async () => {
    if (busy || capped) return;
    busy = true;
    try {
      for (;;) {
        const t = await api(`/runs/${runId}/transcript?from=${next}`);
        el.querySelector("#tx-more")?.remove();
        if (next === 0 && !t.lines.length) el.innerHTML = v(html`<div class="empty-line">Nothing yet.</div>`);
        if (t.lines.length) {
          if (next === 0) el.innerHTML = "";
          el.insertAdjacentHTML("beforeend", t.lines.map(lineHtml).join(""));
        }
        next = t.next;
        if (t.lines.length < TRANSCRIPT_PAGE) break;
        if (next >= TRANSCRIPT_CAP) {
          capped = true;
          el.insertAdjacentHTML("beforeend", noteLine("tx-cut", "cut", "err", `Showing the first ${TRANSCRIPT_CAP.toLocaleString("en-US")} lines. The rest is in transcript.jsonl in this run's folder.`));
          break;
        }
        el.insertAdjacentHTML("beforeend", noteLine("tx-more", "…", "", "Loading more lines…"));
      }
    } catch { /* try again on the next change */ }
    el.querySelector("#tx-more")?.remove();
    busy = false;
  };
  pull();
  return onChange(["transcript", "run"], (c) => { if (!c || !c.id || c.id === runId) pull(); }, 300);
}

// ---- cases --------------------------------------------------------------------------

const CLOSED_BY = { event: "a matching message", run: "a run that found it done", me: "you" };

/** Where a case stands in its automation's lifecycle. */
function caseLifecycle(c) {
  const l = c.lifecycle;
  const row = (st, lab, det) => html`<div class="check-row">${checkRing(st)}<span class="lab">${lab}</span><span class="det">${det}</span></div>`;
  const first = c.runs[c.runs.length - 1] || c.runs[0];
  const follow = c.runs.filter((r) => r.trigger === "follow_up").length;
  const closed = c.status === "closed";
  const stale = c.items.find((i) => i.tags.includes("hangar") && i.title.startsWith("Check on a case open") && !["done", "dropped"].includes(i.status));
  const rows = [
    row("pass", "Opened", html`${first ? html`by ${lnk(first.title, `#/runs/${first.id}`)} · ` : ""}${ago(c.created_at, " ago")}`),
    row(follow ? "pass" : "skip", "Follow-ups", follow ? `${follow} follow-up run(s), each with what earlier runs did` : l === "single" ? "none: each run is its own case" : "none yet"),
  ];
  if (l && l !== "single") rows.push(row(closed ? "pass" : stale ? "warn" : "skip", "Done when", html`${l.done_when}${stale && !closed ? html` · <span class="warn">open longer than its ${l.stale_after_days} days</span>` : ""}`));
  if (!l) rows.push(row("warn", "Done when", html`not described: ${lnk(`${c.automation_id} has no lifecycle`, `#/automations/${c.automation_id}`)}`));
  if (closed && c.closed) {
    const by = CLOSED_BY[c.closed.by] || c.closed.by;
    const run = c.closed.run_id ? html` · ${lnk("the run", `#/runs/${c.closed.run_id}`)}` : "";
    rows.push(row("pass", "Closed", html`${ago(c.closed.at, " ago")} by ${by}: “${c.closed.reason}”${run}`));
  } else if (closed) {
    rows.push(row("pass", "Closed", "closed"));
  }
  return { card: card({ icon: "case", title: "Lifecycle", aside: lnk(`${c.automation_id}'s lifecycle`, `#/automations/${c.automation_id}`), body: html`<div class="checks">${rows}</div>` }), stale };
}

export async function renderCase(host, params) {
  const { detail } = layout(host, "canvas");
  // The skeleton is for the first draw only, so the Close / Reopen button stays put under the pointer while a run of
  // the case works; later draws replace the page in place, one at a time, and a live one waits during an edit.
  const draw = () => d.run();
  const d = serialDraw(async (first) => {
    const c = await load(detail, () => api(`/cases/${params.id}`), { skel: first ? skelDetail(2) : "", what: "this case" });
    if (!c) return;
    setCrumbs(["Work", { label: "Runs", href: "#/runs" }, c.title]);
    const runs = c.runs.map((r) => ({ cells: [runPill(r.status), lnk(r.title, `#/runs/${r.id}`), label(r.trigger), at(r.created_at), r.summary || r.error || ""], href: `#/runs/${r.id}` }));
    const items = c.items.map((i) => ({ cells: [pri(i.priority), lnk(i.title, `#/items/${i.id}`), own(i.owner), itemStatus(i.status)], href: `#/items/${i.id}` }));
    const life = caseLifecycle(c);
    const tripRun = c.items.find((i) => (i.tags || []).includes("tripwire") && !["done", "dropped"].includes(i.status))?.run_id;
    const closed = c.status === "closed";
    const action = closed ? btn("Reopen", { icon: "refresh", cls: "sm", data: { reopen: "1" } }) : btn("Close case", { icon: "check", cls: "sm", data: { close: "1" } });
    detail.innerHTML = v(html`
      ${head(c.title, [c.flag ? pill("flagged", "bad") : "", pill(c.status, c.status === "active" ? "info" : ""), lnk(c.automation_id, `#/automations/${c.automation_id}`), c.url ? lnk("source", c.url) : "", html`opened ${ago(c.created_at, " ago")}`, action], "A case follows one piece of work (a thread, a PR) across runs, from the message that opens it until its lifecycle says it is done.")}
      ${c.flag ? alert("Flagged: possible prompt injection.", html`${tripRun ? lnk("Its run", `#/runs/${tripRun}`) : "A run"} showed signs of injection after reading this thread. Drafts from this case never go out on their own while the flag is up, and the Inbox marks them. Decide on the run page.`, "bad") : ""}
      ${closed ? alert("This case is closed.", "Later messages on its thread are ignored. Reopen it to follow them again.", "ok") : ""}
      ${life.stale && !closed ? alert("Open longer than its lifecycle expects.", "An action item asks you to check on it: close it, or let it run.", "warn") : ""}
      ${life.card}
      ${card({ icon: "runs", title: "Runs", tag: runs.length, body: tbl(["Status", "Run", "Trigger", ["Started", "nw"], "Summary"], runs) })}
      ${card({ icon: "todo", title: "Action items", tag: items.length || "", body: items.length ? tbl(["Priority", "Item", "Owner", "Status"], items) : html`<div class="empty-line">None.</div>` })}`);
    detail.querySelector("[data-close]")?.addEventListener("click", async () => {
      const r = await dialog("Close this case?", html`<div class="form one" style="padding:0">${field("Why is it done?", input("", { name: "reason", ph: "One line, kept with the case" }), { req: true, help: "Later messages on the thread are ignored until you reopen it." })}</div>`,
        html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Close case", { kind: "primary", icon: "check", data: { act: "yes" } })}`, { icon: "case" });
      if (!r || r.act !== "yes") return;
      try {
        await post(`/cases/${c.id}/close`, { reason: r.values.reason || "" });
        toast("Case closed", "ok");
      } catch (e) { toast(`Not closed: ${e.message}`, "bad"); }
      draw();
    });
    detail.querySelector("[data-reopen]")?.addEventListener("click", async () => {
      try {
        await post(`/cases/${c.id}/reopen`);
        toast("Case reopened: later messages are followed again", "ok");
      } catch (e) { toast(e.message, "bad"); }
      draw();
    });
  }, heldWhileEditing(detail));
  await d.run();
  return onChange(["case", "run", "item"], d.live, 500);
}

