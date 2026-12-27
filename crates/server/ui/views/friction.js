// Settings → Friction (#41): how much effort Hangar asks of its owner, measured on this
// machine only: time, clicks, keys and waits. Counts and durations, never content.

import { tallyCells } from "../countdown.js";
import { api, post, put, del } from "../api.js";
import { html, v, head, card, kv, grid, btn, toggle, skelDetail, tbl, lnk, select, empty, alert, spark } from "../components.js";
import { layout, load, toast, dialog, confirmAction } from "../page.js";
import { setCrumbs } from "../shell.js";
import { resumeFriction } from "../friction.js";
import { findKey, loadOs, withFindKey } from "../oswords.js";

/** A duration in milliseconds as `38 s`, `4m 10s`, `1h 12m` or `2d 3h`. */
export function fmtMs(ms) {
  if (ms == null) return "–";
  const s = Math.round(ms / 1000);
  if (s < 60) return `${s} s`;
  const m = Math.floor(s / 60);
  if (m < 60) return s % 60 ? `${m}m ${String(s % 60).padStart(2, "0")}s` : `${m}m`;
  const h = Math.floor(m / 60);
  if (h < 24) return m % 60 ? `${h}h ${String(m % 60).padStart(2, "0")}m` : `${h}h`;
  const d = Math.floor(h / 24);
  return h % 24 ? `${d}d ${h % 24}h` : `${d}d`;
}

const value = (m, x) => (x == null ? "–" : m.unit === "ms" ? fmtMs(x) : String(x));
const pct = (n, of) => `${Math.round((n / of) * 100)}%`;
const day = (iso) => new Date(iso).toLocaleDateString(undefined, { day: "numeric", month: "short" });

function measureRows(measures, os) {
  return measures.map((m) => [
    html`${withFindKey(m.label, os)}<div class="sub2">${m.area}</div>`, html`<b>${value(m, m.p50)}</b>`, value(m, m.p90), String(m.n),
    spark(m.weekly.filter((x) => x != null), "var(--text-2)", 96, 24),
  ]);
}

function tallyRows(tallies) {
  return tallies.map((t) => {
    const { value, detail } = tallyCells(t, pct);
    return [html`${t.label}<div class="sub2">${t.area}</div>`, html`<b>${value}</b>`, detail];
  });
}

/** The Change… card (#83): how much effort changing an automation with a sentence takes, counts and times only. */
export function changeCard(s, days) {
  const t = (k) => s.tallies.find((x) => x.key === k);
  const m = s.measures.find((x) => x.key === "change.opened_to_applied");
  const [opened, applied, unchanged, widening, stale, noLoad, refused] = ["change.opened", "change.applied", "change.unchanged", "change.widening_ticked", "change.refused_stale", "change.refused_no_load", "change.refused"].map(t);
  if (!opened || (opened.n === 0 && (refused?.n || 0) === 0)) return "";
  const rows = [
    ["Time to an applied change", html`<b>${value(m, m.p50)}</b>`, `p50, from opening the box · p90 ${value(m, m.p90)}`],
    ["Applied unchanged", html`<b>${unchanged.of ? pct(unchanged.n, unchanged.of) : "–"}</b>`, `${unchanged.n} of ${unchanged.of} proposals applied with every box as proposed`],
    ["Widening offered, ticked", html`<b>${widening.n} of ${widening.of ?? 0}</b>`, "each one its own tick"],
    ["Refused", html`<b>${refused?.n || 0}</b>`, `stale ${stale?.n || 0} · did not load ${noLoad?.n || 0} · other ${Math.max(0, (refused?.n || 0) - (stale?.n || 0) - (noLoad?.n || 0))}`],
  ];
  return card({ icon: "clock", title: "Change…", aside: `last ${days} days`, body: tbl(["Measure", ["Value", "num"], "Detail"], rows), note: "Counts only: kinds, ids and numbers, never your sentence or any text." });
}

/** The Fix all safe card (#74): how often the batch is opened, applied, and goes in whole, counts only. */
export function fixAllCard(s, days) {
  const t = (k) => s.tallies.find((x) => x.key === k);
  // A tally that is zero is left out of the summary, so every one may be missing.
  const [opened, applied, whole, fixes, refused, stale, noLoad] = ["fixall.opened", "fixall.applied", "fixall.whole", "fixall.fixes", "fixall.refused", "fixall.refused_stale", "fixall.refused_no_load"].map((k) => t(k) || { n: 0, of: null });
  if (opened.n === 0) return "";
  const rows = [
    ["Opened", html`<b>${opened.n}</b>`, "previews of Fix all safe"],
    ["Applied", html`<b>${applied.of ? pct(applied.n, applied.of) : "–"}</b>`, `${applied.n} of ${applied.of ?? 0} previews were confirmed`],
    ["Applied whole", html`<b>${whole.of ? pct(whole.n, whole.of) : "–"}</b>`, `${whole.n} of ${whole.of ?? 0} batches had every fix go in`],
    ["Fixes applied together", html`<b>${fixes.n}</b>`, "each one a separate fix, edit and Undo"],
    ["Refused", html`<b>${refused.n}</b>`, `stale ${stale.n} · would not load ${noLoad.n} · other ${Math.max(0, refused.n - stale.n - noLoad.n)}`],
  ];
  return card({ icon: "clock", title: "Fix all safe", aside: `last ${days} days`, body: tbl(["Measure", ["Value", "num"], "Detail"], rows), note: "Counts only: kinds, ids and numbers, never a file name or text." });
}

function numbers(f, os) {
  const s = f.summary;
  const by = Object.fromEntries(s.measures.map((m) => [m.key, m]));
  const dead = s.tallies.find((t) => t.key === "nav.dead_ends");
  const headline = grid(4, [
    kv("Time to decide", value(by["decide.seen_to_decided"], by["decide.seen_to_decided"].p50), `p50 · p90 ${value(by["decide.seen_to_decided"], by["decide.seen_to_decided"].p90)}`),
    kv("Clicks and keys per decision", value(by["decide.inputs"], by["decide.inputs"].p50), `p50 · p90 ${value(by["decide.inputs"], by["decide.inputs"].p90)}`),
    kv("Waiting in the Inbox", value(by["wait.inbox_length"], by["wait.inbox_length"].p50), `oldest ${value(by["wait.inbox_oldest"], by["wait.inbox_oldest"].p50)}`),
    kv("Pages left without acting", dead?.of ? pct(dead.n, dead.of) : "–", "dead ends"),
  ]);
  const slow = s.slowest.length
    ? tbl(["Decision", ["p50", "num"], ["p90", "num"], ["Decisions", "num"]], s.slowest.map((x) => [html`<span class="mono">${x.action}</span>`, html`<b>${fmtMs(x.p50)}</b>`, fmtMs(x.p90), String(x.n)]))
    : html`<div class="empty-line">No decision has been timed yet.</div>`;
  const per = s.automations.length
    ? tbl(["Automation", ["p50", "num"], ["p90", "num"], ["Decisions", "num"], "Approved · edited · rejected"], s.automations.map((a) => [html`${a.automation ? lnk(a.automation, `#/automations/${a.automation}`) : "–"}<div class="sub2 mono">${a.action || "–"}</div>`, html`<b>${fmtMs(a.p50)}</b>`, fmtMs(a.p90), String(a.n), a.n ? `${pct(a.approved, a.n)} · ${pct(a.edited, a.n)} · ${pct(a.rejected, a.n)}` : ""]))
    : html`<div class="empty-line">No decisions yet.</div>`;
  return html`${headline}
    ${card({ icon: "pulse", title: "Measures", aside: `p50 and p90, last ${f.retention_days} days; the line is each week's p50`, body: tbl(["Measure", ["p50", "num"], ["p90", "num"], ["Samples", "num"], "Weekly trend"], measureRows(s.measures, os)),
      note: "Durations are measured with a monotonic clock in your browser or in Hangar; the wall clock only groups them by week. A draft's age from ready to seen spans restarts, so it uses the saved times." })}
    ${card({ icon: "layers", title: "Rates and counts", body: tbl(["What", ["Value", "num"], "Detail"], tallyRows(s.tallies)) })}
    ${changeCard(s, f.retention_days)}
    ${fixAllCard(s, f.retention_days)}
    ${card({ icon: "clock", title: "The five slowest decision kinds", aside: "by p50 time from seen to decided", body: slow })}
    ${card({ icon: "bot", title: "By automation", aside: "and the action its drafts use", body: per })}`;
}

function recorded() {
  return card({ icon: "shield", title: "What is recorded", id: "friction-recorded",
    body: html`<div class="pad">Kinds of event, ids of buttons and pages (<span class="mono">inbox.approve</span>), ids of drafts and automations, counts, durations, size buckets (an edit is <span class="mono">0, &lt;10%, &lt;50%, &gt;=50%</span> changed), this tab's random session id, and two clocks. <b>Never</b> the text of a draft, prompt, item, search or file path. It never leaves this machine: nothing is sent to an alert channel, an AI tool or anywhere else.</div>`,
    note: html`Kept ${180} days, at most 200,000 events (the oldest go first). Every field is listed in <span class="mono">docs/definitions.md</span>.` });
}

export function page(f, os) {
  const none = f.events === 0;
  const controls = card({ icon: "settings", title: "Recording", id: "friction-controls",
    aside: f.enabled ? `${f.events.toLocaleString("en")} events${f.since ? ` since ${day(f.since)}` : ""}` : "off: nothing new is recorded",
    right: html`${btn("Export…", { icon: "download", cls: "sm", data: { fexport: "1" } })}${btn("Delete all", { icon: "trash", cls: "sm", kind: "danger", data: { fdelete: "1" } })}`,
    body: html`<div class="pad stack">${toggle("Record friction on this machine (friction_log in hangar.yaml)", f.enabled, { name: "friction" })}</div>` });
  return html`
    ${head("Friction log", ["this machine only", none ? "nothing recorded yet" : `${f.events.toLocaleString("en")} events`, `kept ${f.retention_days} days`], "How much effort Hangar asks of you: time, clicks, keys and waits behind every decision, interruption and setup step. Numbers to improve it by, never content.")}
    ${f.enabled ? "" : alert("Recording is off.", `Nothing new is recorded. What was recorded stays until you delete it or it is ${f.retention_days} days old.`, "warn")}
    ${controls}
    ${none ? card({ icon: "pulse", title: "Measures", body: empty("Nothing recorded yet.", `Use Hangar as usual: decide a draft, open a page, press ${findKey(os)}. The numbers appear here as they come in. Nothing is guessed.`, { icon: "pulse" }) }) : numbers(f, os)}
    ${recorded()}`;
}

export async function renderFriction(host) {
  const { detail } = layout(host, "canvas");
  setCrumbs(["App", { label: "Settings", href: "#/settings" }, "Friction"]);
  const draw = async () => {
    const [f, os] = await Promise.all([api("/friction"), loadOs()]);
    detail.innerHTML = v(page(f, os));
    detail.querySelector('input[name="friction"]').onchange = async (e) => {
      try {
        await put("/friction/setting", { on: e.target.checked });
        if (e.target.checked) resumeFriction();
        toast(e.target.checked ? "Recording friction" : "Friction is no longer recorded", e.target.checked ? "ok" : "warn");
      } catch (err) { toast(`Not changed: ${err.message}`, "bad"); }
      draw();
    };
    detail.querySelector("[data-fexport]").onclick = async () => {
      const r = await dialog("Export the friction log", html`<div class="form one" style="padding:0"><div>Hangar writes one new file on this machine, under <span class="mono">exports/</span> in your home folder. Nothing is sent anywhere.</div>
        <div class="field"><label>Format</label>${select([["csv", "CSV (one row per event, for a spreadsheet)"], ["json", "JSON (one list of events)"]], "csv", { name: "format" })}<span class="help">${f.events.toLocaleString("en")} events, only the fields listed under What is recorded. Readable only by you.</span></div></div>`,
        html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Export", { kind: "primary", icon: "download", data: { act: "yes" } })}`, { icon: "download" });
      if (r?.act !== "yes") return;
      try {
        const done = await post("/friction/export", { format: r.values.format });
        toast(html`Exported <b>${done.events.toLocaleString("en")}</b> events to <span class="mono">${done.path}</span>`, "ok");
      } catch (err) { toast(`Not exported: ${err.message}`, "bad"); }
    };
    detail.querySelector("[data-fdelete]").onclick = async () => {
      if (!(await confirmAction("Delete the whole friction log?", `This removes all ${f.events.toLocaleString("en")} events from the log for good. Files you exported earlier stay in exports/ in your home folder; delete them there if you want them gone. Hangar keeps recording afterwards unless you turn it off. Your drafts, runs and settings are not touched.`, { label: "Delete all", danger: true, icon: "trash" }))) return;
      try {
        const done = await del("/friction");
        toast(`Deleted ${done.deleted.toLocaleString("en")} events`, "ok");
      } catch (err) { toast(`Not deleted: ${err.message}`, "bad"); }
      draw();
    };
  };
  await load(detail, draw, { skel: skelDetail(3), what: "the friction log" });
}
