// Today (#49): what needs me now, what happened since I was last here, what comes next; then the numbers:
// what is running and what is unhealthy. The route is still #/overview.

import { api, post } from "../api.js";
import { html, v, head, card, tbl, empty, skelCards, lnk, runPill, label, alert, btn } from "../components.js";
import { layout, load, ago, toast } from "../page.js";
import { onChange } from "../live.js";
import { todayBlock } from "../today.js";
import { recapCard } from "../recap.js";
import { changeSetting } from "../suggest.js";
import { wireAway } from "../away-actions.js";
import { questionOf } from "../question.js";
import { bindQuestion } from "../question-bind.js";
import { needHandlers } from "../need-handlers.js";
import { seenTracker } from "../seen.js";
import { firstNeed } from "../first-need.js";

const tile = (label, value, href, sub = "", tone = "") =>
  html`<a class="tile" href="${href}"><small>${label}</small><b class="${tone}">${value}</b><span>${sub}</span></a>`;

const usd = (n) => `$${n.toFixed(2)}`;
const mtokens = (n) => (n >= 1e6 ? `${(n / 1e6).toFixed(1)}M` : n >= 1e3 ? `${Math.round(n / 1e3)}k` : String(n));
const MONTH = (p) => new Date(`${p}-01T12:00:00`).toLocaleString([], { month: "long" });

/** Spend this month against the home's cap (#5), from the ledger. */
function spendCard(l, automations) {
  const m = l.months[0];
  const t = m.total;
  const cap = l.monthly_usd;
  const pct = cap ? Math.min(100, Math.round((t.usd / cap) * 100)) : null;
  const reached = cap != null && t.usd >= cap;
  const near = !reached && cap != null && t.usd >= 0.8 * cap;
  const tone = reached ? "bad" : near ? "warn" : "";
  const fill = reached ? "var(--bad)" : near ? "var(--warn)" : "var(--text-2)";
  const caps = Object.fromEntries(automations.map((a) => [a.id, a.budget_usd]));
  const amount = (x) => (x.usd > 0 || !x.tokens ? usd(x.usd) : html`<span class="muted">${mtokens(x.tokens)} tokens · cost unknown</span>`);
  const rows = m.by_automation.map(([id, x]) => [
    id ? lnk(id, `#/automations/${id}`) : html`<span class="muted">Hangar itself (triage, descriptions, analyses, Verify safety)</span>`,
    amount(x),
    id && caps[id] != null ? usd(caps[id]) : "—",
  ]);
  const kindName = { run: "runs", deliver: "deliveries (never capped)", resolve: "delivery checks", verify: "Verify safety", triage: "triage", describe: "descriptions", analyse: "analyses" };
  const toolName = { claude: "Claude Code", codex: "Codex", antigravity: "Antigravity" };
  const byTool = m.by_tool.map(([k, x]) => `${toolName[k] || k || "a command"} ${x.usd > 0 || !x.tokens ? usd(x.usd) : `${mtokens(x.tokens)} tokens`}`).join(" · ");
  const byKind = m.by_kind.map(([k, x]) => `${kindName[k] || k} ${usd(x.usd)}`).join(" · ");
  return card({
    icon: "pulse", title: "Spend this month", aside: `${MONTH(m.period)} · every AI-tool call Hangar made`, right: lnk("Settings", "#/settings"),
    body: html`<div class="pad stack">
      ${reached ? alert(`Budget reached: this home spent ${usd(t.usd)} of ${usd(cap)} this month.`, "New runs, triage, descriptions and analyses wait until next month or until you raise budget.monthly_usd in hangar.yaml. Verify safety and approved deliveries still run.", "bad") : ""}
      <div><b class="${tone}">${usd(t.usd)}</b> <span class="muted">${cap != null ? `of ${usd(cap)} · ${pct}%` : "no monthly cap (budget.monthly_usd in hangar.yaml)"}</span>${cap != null ? html`<div class="meter"><i style="width:${pct}%;background:${fill}"></i></div>` : ""}<span class="muted">${mtokens(t.tokens)} tokens · ${t.unknown} call(s) with unknown cost${t.skipped ? ` · ${t.skipped} skipped by a cap` : ""}${t.held > 0 ? ` · ${usd(t.held)} held for runs in flight` : ""}</span></div>
    </div>
    ${rows.length ? tbl(["Automation", ["This month", "nw"], ["Its cap", "nw"]], rows) : html`<div class="empty-line">No AI-tool calls this month.</div>`}
    ${m.by_tool.length ? html`<div class="pad muted">By tool: ${byTool}. By kind: ${byKind}.</div>` : ""}`,
    note: `Caps are in USD per calendar month; a run already going finishes. ${l.months.slice(1).map((p) => `${MONTH(p.period)}: ${usd(p.total.usd)}`).join(" · ")}`,
  });
}

/** The tile's line: what the count is made of (#28). */
function waitingParts(o) {
  if (!o.inbox) return "nothing in the inbox";
  const n = (k, one, many) => (k ? `${k} ${k === 1 ? one : many}` : "");
  return [n(o.waiting_critical, "critical", "critical"), n(o.waiting_drafts, "draft", "drafts"), n(o.waiting_suggestions, "suggestion", "suggestions"), n(o.waiting_needs - o.waiting_critical, "problem", "problems")].filter(Boolean).join(" · ");
}

export async function renderOverview(host) {
  const { detail } = layout(host, "canvas");
  // Where "since" starts for this visit: the first draw's, kept across refreshes so news does not vanish
  // from under the owner once it counts as seen.
  let since = null;
  let known = null; // whether the first draw's starting point was this browser's stored last-seen
  let disposed = false;
  const seen = seenTracker({
    send: (through) => post("/today/seen", { through }).catch(() => {}),
    visible: () => document.visibilityState === "visible",
    now: () => Date.now(),
    setTimer: (fn, ms) => setTimeout(fn, ms),
    clearTimer: (id) => clearTimeout(id),
  });
  // Enter acts only on a need the owner has had in front of them, unchanged, for a moment: a live redraw that
  // puts another need first must not let Enter press an answer nobody saw (first-need.js).
  let first = null; // the first need as last drawn
  const bindFirst = () => {
    const row = detail.querySelector('.tl-line[data-kind="need"]');
    if (row && first) bindQuestion(row, first.question, needHandlers(first, draw), { id: first.key, primary: true });
  };
  const trust = firstNeed({
    visible: () => document.visibilityState === "visible",
    setTimer: (fn, ms) => setTimeout(fn, ms),
    clearTimer: (id) => clearTimeout(id),
    onTrust: () => bindFirst(),
  });
  const draw = async () => {
    const [o, today, runs, meta, ledger, automations, recap] = await Promise.all([
      api("/overview"),
      api(since ? `/today?since=${encodeURIComponent(since)}&known=${known ? "true" : "false"}` : "/today"),
      api("/runs?limit=8"),
      api("/meta"),
      api("/costs?months=3"),
      api("/automations"),
      // The weekly recap (#79) is a card of its own: a read that fails leaves it out, never the page.
      api("/recap").catch(() => null),
    ]);
    const setup = await api("/setup").catch(() => null);
    // The page left while this was loading: nothing is drawn, bound or timed.
    if (disposed) return;
    if (!since) {
      since = today.since;
      known = today.since_known;
    }
    const home = meta.home.replace(/^\/Users\/[^/]+/, "~");
    detail.innerHTML = v(html`
      ${head("Today", [today.quiet ? "Nothing needs you." : "Some things need you."])}
      ${setup?.offer ? alert("Set up Hangar in about two minutes.", "Hangar finds your AI tool and GitHub login, checks them, and tries a few starters on your real data before anything is switched on.", "", btn("Set up", { cls: "sm", icon: "play", href: "#/start" })) : ""}
      ${!o.automations ? alert("Welcome to Hangar.", html`Your home is <span class="mono">${home}</span>. Add a folder under <span class="mono">automations/</span> with an <span class="mono">automation.yaml</span>, or run <span class="mono">hangar init</span> for two examples.`, "", btn("Open Settings", { cls: "sm", icon: "settings", href: "#/settings" })) : ""}
      ${o.problems ? alert(`${o.problems} problem(s) in your definitions.`, html`${lnk("See them on the Health page", "#/health")}`, "warn") : ""}
      ${todayBlock(today, { question: (n) => questionOf(n.question, needHandlers(n), { compact: true }) })}
      ${recapCard(recap)}
      <div class="tiles">
        ${tile("Waiting on you", o.inbox, "#/inbox", waitingParts(o), o.waiting_critical ? "bad" : o.inbox ? "warn" : "")}
        ${tile("My action items", o.items_mine, "#/items?tab=mine", `${o.items_required} required · ${o.items_overdue} overdue`, o.items_overdue ? "bad" : "")}
        ${tile("Waiting on others", o.items_waiting, "#/items?tab=waiting", "owned by someone or blocked")}
        ${tile("Runs needing attention", o.runs_open, "#/runs?show=open", `${o.runs_active} running now`, o.runs_open ? "warn" : "")}
      </div>
      ${o.automations ? spendCard(ledger, automations) : ""}
      ${card({ icon: "runs", title: "Recent runs", right: lnk("all", "#/runs"), body: runs.length ? tbl(["Status", "Run", "Automation", "Trigger", ["Started", "nw"]], runs.map((r) => ({ cells: [runPill(r.status), r.title, r.automation_id, label(r.trigger), ago(r.created_at, " ago")], href: `#/runs/${r.id}` }))) : empty("No runs yet.", "Open an automation and press Run.", { icon: "runs" }) })}
      ${card({ icon: "bot", title: "Automations", body: html`<div class="pad">${o.automations} automation(s)${o.automations_unhealthy ? html` · <span class="bad">${o.automations_unhealthy} failing health checks</span>` : ""} · ${lnk("open", "#/automations")}</div>` })}`);
    // A need's question is answered with the Inbox's own handlers; Enter acts on the first one.
    const needs = today.now.lines.filter((l) => l.kind === "need" && l.need);
    first = needs[0]?.need || null;
    const trusted = trust.drawn(first ? `${first.key}|${first.question?.recommended ?? ""}` : null);
    detail.querySelectorAll('.tl-line[data-kind="need"]').forEach((row, i) => {
      const n = needs[i]?.need;
      if (n) bindQuestion(row, n.question, needHandlers(n, draw), { id: n.key, primary: i === 0 && trusted });
    });
    // Accept (#79) is the suggestion's own flow: its exact change first, written only on Change there.
    detail.querySelector("[data-recap-accept]")?.addEventListener("click", async (e) => {
      const b = e.currentTarget;
      if (b.disabled || !recap?.next) return;
      b.disabled = true;
      if (await changeSetting(recap.next.suggestion)) draw(); else b.disabled = false;
    });
    detail.querySelectorAll("[data-retry]").forEach((b) => { b.onclick = () => draw(); });
    // Stop (#75): a waiting draft's countdown, from Today. It only keeps the draft waiting, so it names nothing.
    detail.querySelectorAll("[data-stop]").forEach((b) => {
      b.onclick = async () => {
        try { await post(`/drafts/${b.dataset.stop}/stop-countdown`); toast("Stopped: the draft waits for you in the Inbox", "ok"); draw(); } catch (e) { toast(e.message, "bad"); }
      };
    });
    // Counts as looked at only when the page is on screen, never because it refreshed in the background.
    // Never when a "since" source could not be read: what was shown may be missing news (the server refuses too).
    seen.drawn(today.news.unreadable.length ? null : today.generated_at);
  };
  await load(detail, draw, { skel: skelCards(3), what: "today" });
  wireAway(detail, draw);
  const off = onChange(["away", "run", "item", "draft", "health", "registry", "trigger", "spend", "proposal", "suggestion", "alert", "automation", "case", "snooze"], draw, 800);
  const visibility = () => { seen.visibility(); trust.visibility(); };
  document.addEventListener("visibilitychange", visibility);
  return () => {
    disposed = true;
    document.removeEventListener("visibilitychange", visibility);
    seen.leave();
    trust.leave();
    if (typeof off === "function") off();
  };
}
