// Soft and hard limits for a run's cost and time (#25): the automation page's
// Limits card. A run stops at its hard limit; past its soft limit it is only
// marked. A new soft limit Hangar suggests is shown here with Change, Keep as
// is and Undo (the shared actions in suggest.js).

import { api } from "./api.js";
import { html, v, card, tbl, alert, btn, pill, lnk, diff, checkPill } from "./components.js";
import { ago } from "./page.js";
import { changeSetting, keepSetting, undoSetting, isLimit } from "./suggest.js";

/** Cents or seconds in words, as Hangar writes them. */
export function limitWords(kind, n) {
  if (n == null) return "—";
  if (kind === "cost") return `$${(n / 100).toFixed(2)}`;
  const h = Math.floor(n / 3600), m = Math.floor((n % 3600) / 60), s = n % 60;
  return [[h, "h"], [m, "min"], [s, "s"]].filter(([x]) => x > 0).map(([x, u]) => `${x} ${u}`).join(" ") || "0 s";
}

const HARD_KEY = { cost: "max_budget_usd or per_run_usd, the tighter", time: "timeout_secs" };

function row(s) {
  const j = s.judgement;
  const recent = !s.applies
    ? html`<span class="muted">not reported by its AI tool</span>`
    : j.over >= 3 && j.days >= 3 && !s.never_first
      ? html`<span class="warn">${j.over} of ${j.measured} over · median ${limitWords(s.kind, j.median_over)}</span>`
      : `${j.over} of ${j.measured} over`;
  return [
    html`<b>${s.kind === "cost" ? "Cost" : "Time"}</b> <span class="muted">per run</span>`,
    s.applies ? limitWords(s.kind, s.soft) : html`<span class="muted">${limitWords(s.kind, s.soft)} · not applied</span>`,
    s.hard == null ? html`<span class="muted">none</span>` : html`${limitWords(s.kind, s.hard)}<div class="sub2 mono">${HARD_KEY[s.kind]}</div>`,
    recent,
  ];
}

function notes(s, sug) {
  const j = s.judgement;
  const word = s.kind === "cost" ? "cost" : "time";
  if (!s.applies) return [alert("Its AI tool does not report a run's cost.", html`Only the time limit applies to this automation; <span class="mono">limits.cost</span> is ignored while it runs on this tool.`, "info")];
  if (s.never_first) return [alert(`Its soft ${word} limit is not below the hard limit.`, `A run stops at ${limitWords(s.kind, s.hard)} before ${limitWords(s.kind, s.soft)} could warn. Lower limits.${s.kind}.soft.`, "warn")];
  const pending = sug.find((x) => x.status === "pending");
  const applied = sug.find((x) => x.status === "applied");
  const out = [];
  const repeated = j.over >= 3 && j.days >= 3;
  if (repeated) {
    out.push(alert(`Its soft ${word} limit is passed again and again.`, `${limitWords(s.kind, s.soft)} was passed in ${j.over} of its last ${j.measured} measured runs, on ${j.days} different days (median of those ${limitWords(s.kind, j.median_over)}, highest ${limitWords(s.kind, j.max_over)}).`, "warn"));
  }
  // A pending suggestion shows whatever the window says now: it is in the Inbox too.
  if (pending || repeated) {
    if (pending) {
      out.push(html`<div class="tune-row"><div>${pill("suggested", "info")} Raise the soft ${word} limit to <b>${pending.to_words}</b> <span class="muted">· the highest of the runs over it, at most 1.5× today's and under the hard limit; it only moves the warning · ${ago(pending.created_at, " ago")}</span>${diff([["-", `${s.kind}: { soft: ${pending.from_words} }`], ["+", `${s.kind}: { soft: ${pending.to_words} }`]])}</div><div class="tune-btns">${btn("Keep as is", { cls: "sm", data: { limitkeep: pending.id } })}${btn("Change…", { cls: "sm", kind: "primary", data: { limitchange: pending.id } })}</div></div>`);
    } else if (!applied) {
      out.push(html`<div class="muted">No new soft limit is suggested: one near the hard limit would warn too late. Check a cheaper model with its evals, or raise the hard limit yourself.</div>`);
    }
  }
  if (applied) {
    out.push(html`<div class="tune-row"><div>${pill("applied", "ok")} Soft ${word} limit ${applied.from_words} → ${applied.to_words} <span class="muted">· ${ago(applied.decided_at || applied.created_at, " ago")}</span></div><div class="tune-btns">${btn("Undo", { cls: "sm", icon: "refresh", data: { limitundo: applied.id } })}</div></div>`);
  }
  return out;
}

/** Fill `slot` with the card, when the automation has soft limits. */
export async function showLimits(slot, automation, refresh) {
  if (!slot) return;
  const states = await api(`/automations/${automation.id}/limits`).catch(() => []);
  if (!states.length) { slot.innerHTML = ""; return; }
  const sugs = (await api("/suggestions?status=pending,applied").catch(() => [])).filter((x) => x.automation_id === automation.id && isLimit(x));
  const forKind = (s) => sugs.filter((x) => x.facet === `limits.${s.kind}.soft`);
  const warn = states.some((s) => !s.applies || s.never_first || (s.judgement.over >= 3 && s.judgement.days >= 3));
  slot.innerHTML = v(card({ icon: "clock", title: "Limits", aside: checkPill(warn ? "warn" : "pass"), id: "limits-card",
    body: html`${tbl(["", "Soft", "Hard", "Last measured runs"], states.map(row))}${states.some((s) => notes(s, forKind(s)).length) ? html`<div class="pad stack">${states.map((s) => notes(s, forKind(s)))}</div>` : ""}`,
    note: html`A run stops at its hard limit. Past its soft limit it is only marked; when that happens in 3 of its last 10 measured runs on 3 different days, Health warns and Hangar may suggest a new soft limit, never a hard one. Time is wall-clock, from start to finish. Soft limits are in <span class="mono">limits:</span>.` }));
  const byId = (id) => sugs.find((x) => x.id === id);
  for (const [attr, act] of [["limitchange", changeSetting], ["limitkeep", keepSetting], ["limitundo", undoSetting]]) {
    slot.querySelectorAll(`[data-${attr}]`).forEach((b) => (b.onclick = async () => { if (await act(byId(b.dataset[attr]))) refresh(); }));
  }
}

/** The run page's line for a run over a soft limit, against today's limit. */
export function overSoftAlert(run) {
  const o = run.over_soft || [];
  if (!o.length) return "";
  const text = o.map((x) => `${x.kind === "cost" ? "cost" : "time"} ${limitWords(x.kind, x.value)}, against today's ${limitWords(x.kind, x.soft)}`).join("; ");
  return alert(`Over its soft ${o.length === 1 ? `${o[0].kind} limit` : "limits"}: ${text}.`, html`Only marked: the run went on, and stops only at its hard limit. ${lnk("See its limits", `#/automations/${run.automation_id}`)}.`, "warn");
}
