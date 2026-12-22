// Overview: what needs me now, what is running, and what is unhealthy.

import { api } from "../api.js";
import { html, v, head, card, tbl, empty, skelCards, lnk, pri, runPill, label, alert, btn } from "../components.js";
import { layout, load, ago } from "../page.js";
import { onChange } from "../live.js";
import { fmtDue } from "../utils.js";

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
      <div><b class="${tone}">${usd(t.usd)}</b> <span class="muted">${cap != null ? `of ${usd(cap)} · ${pct}%` : "no monthly cap (budget.monthly_usd in hangar.yaml)"}</span>${cap != null ? html`<div class="meter"><i style="width:${pct}%;background:${fill}"></i></div>` : ""}<span class="muted">${mtokens(t.tokens)} tokens · ${t.unknown} call(s) with unknown cost${t.skipped ? ` · ${t.skipped} skipped by a cap` : ""}</span></div>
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

/** The Inbox at a glance (#28): what else needs you first, then drafts. */
function waitingCard(o, needs, drafts) {
  const shown = [
    ...needs.map((n) => ({ cells: [html`<span class="${n.critical ? "bad" : "warn"}">${n.title}</span>`, n.automation || html`<span class="muted">—</span>`], href: `#/inbox/${n.key}` })),
    ...drafts.map((d) => ({ cells: [d.subject || d.action_name || d.action, d.automation_id], href: `#/inbox/${d.id}` })),
  ].slice(0, 6);
  const more = o.inbox - shown.length;
  return card({ icon: "inbox", title: "Waiting on you", right: lnk("open the inbox", "#/inbox"),
    body: shown.length ? html`${tbl(["What", "Automation"], shown)}${more > 0 ? html`<div class="pad muted">and ${more} more in the inbox</div>` : ""}`
      : o.inbox ? html`<div class="pad muted">${o.inbox} in the inbox · ${lnk("open it", "#/inbox")}</div>` : html`<div class="empty-line">Nothing waits on you.</div>` });
}

export async function renderOverview(host) {
  const { detail } = layout(host, "canvas");
  const draw = async () => {
    const [o, needs, drafts, mine, runs, meta, ledger, automations] = await Promise.all([
      api("/overview"),
      api("/needs"),
      api("/drafts?status=pending&limit=5"),
      api("/items?owner=me&status=open,in_progress,blocked&limit=8"),
      api("/runs?limit=8"),
      api("/meta"),
      api("/costs?months=3"),
      api("/automations"),
    ]);
    const setup = await api("/setup").catch(() => null);
    const home = meta.home.replace(/^\/Users\/[^/]+/, "~");
    const greeting = o.inbox || o.items_required ? "Some things need you." : "Nothing urgent.";
    detail.innerHTML = v(html`
      ${head("Overview", [greeting])}
      ${setup?.offer ? alert("Set up Hangar in about two minutes.", "Hangar finds your AI tool and GitHub login, checks them, and tries a few starters on your real data before anything is switched on.", "", btn("Set up", { cls: "sm", icon: "play", href: "#/start" })) : ""}
      ${!o.automations ? alert("Welcome to Hangar.", html`Your home is <span class="mono">${home}</span>. Add a folder under <span class="mono">automations/</span> with an <span class="mono">automation.yaml</span>, or run <span class="mono">hangar init</span> for two examples.`, "", btn("Open Settings", { cls: "sm", icon: "settings", href: "#/settings" })) : ""}
      ${o.problems ? alert(`${o.problems} problem(s) in your definitions.`, html`${lnk("See them on the Health page", "#/health")}`, "warn") : ""}
      <div class="tiles">
        ${tile("Waiting on you", o.inbox, "#/inbox", waitingParts(o), o.waiting_critical ? "bad" : o.inbox ? "warn" : "")}
        ${tile("My action items", o.items_mine, "#/items?tab=mine", `${o.items_required} required · ${o.items_overdue} overdue`, o.items_overdue ? "bad" : "")}
        ${tile("Waiting on others", o.items_waiting, "#/items?tab=waiting", "owned by someone or blocked")}
        ${tile("Runs needing attention", o.runs_open, "#/runs?show=open", `${o.runs_active} running now`, o.runs_open ? "warn" : "")}
      </div>
      <div class="pair">
        ${waitingCard(o, needs, drafts)}
        ${card({ icon: "todo", title: "My next items", right: lnk("all", "#/items?tab=mine"), body: mine.length ? tbl([["Priority", "nw"], "Item", ["Due", "nw"]], mine.map((i) => ({ cells: [pri(i.priority), i.title, i.due ? html`<span class="${fmtDue(i.due).includes("late") ? "bad" : ""}">${fmtDue(i.due)}</span>` : ""], href: `#/items/${i.id}` }))) : html`<div class="empty-line">Nothing on your plate.</div>` })}
      </div>
      ${o.automations ? spendCard(ledger, automations) : ""}
      ${card({ icon: "runs", title: "Recent runs", right: lnk("all", "#/runs"), body: runs.length ? tbl(["Status", "Run", "Automation", "Trigger", ["Started", "nw"]], runs.map((r) => ({ cells: [runPill(r.status), r.title, r.automation_id, label(r.trigger), ago(r.created_at, " ago")], href: `#/runs/${r.id}` }))) : empty("No runs yet.", "Open an automation and press Run.", { icon: "runs" }) })}
      ${card({ icon: "bot", title: "Automations", body: html`<div class="pad">${o.automations} automation(s)${o.automations_unhealthy ? html` · <span class="bad">${o.automations_unhealthy} failing health checks</span>` : ""} · ${lnk("open", "#/automations")}</div>` })}`);
  };
  await load(detail, draw, { skel: skelCards(3), what: "the overview" });
  return onChange(["run", "item", "draft", "health", "registry", "trigger", "spend", "proposal", "suggestion", "alert", "automation"], draw, 800);
}

