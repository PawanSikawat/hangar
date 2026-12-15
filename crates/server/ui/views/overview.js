// Overview: what needs me now, what is running, and what is unhealthy.

import { api } from "../api.js";
import { html, v, head, card, tbl, empty, skelCards, lnk, pri, runPill, label, alert, btn } from "../components.js";
import { layout, load, ago } from "../page.js";
import { onChange } from "../live.js";
import { fmtDue } from "../utils.js";

const tile = (label, value, href, sub = "", tone = "") =>
  html`<a class="tile" href="${href}"><small>${label}</small><b class="${tone}">${value}</b><span>${sub}</span></a>`;

export async function renderOverview(host) {
  const { detail } = layout(host, "canvas");
  const draw = async () => {
    const [o, drafts, mine, runs, meta] = await Promise.all([
      api("/overview"),
      api("/drafts?status=pending&limit=5"),
      api("/items?owner=me&status=open,in_progress,blocked&limit=8"),
      api("/runs?limit=8"),
      api("/meta"),
    ]);
    const home = meta.home.replace(/^\/Users\/[^/]+/, "~");
    const greeting = o.inbox || o.items_required ? "Some things need you." : "Nothing urgent.";
    detail.innerHTML = v(html`
      ${head("Overview", [greeting])}
      ${!o.automations ? alert("Welcome to Hangar.", html`Your home is <span class="mono">${home}</span>. Add a folder under <span class="mono">automations/</span> with an <span class="mono">automation.yaml</span>, or run <span class="mono">hangar init</span> for two examples.`, "", btn("Open Settings", { cls: "sm", icon: "settings", href: "#/settings" })) : ""}
      ${o.problems ? alert(`${o.problems} problem(s) in your definitions.`, html`${lnk("See them on the Health page", "#/health")}`, "warn") : ""}
      <div class="tiles">
        ${tile("Waiting for approval", o.inbox, "#/inbox", "drafts in the inbox", o.inbox ? "warn" : "")}
        ${tile("My action items", o.items_mine, "#/items?tab=mine", `${o.items_required} required · ${o.items_overdue} overdue`, o.items_overdue ? "bad" : "")}
        ${tile("Waiting on others", o.items_waiting, "#/items?tab=waiting", "owned by someone or blocked")}
        ${tile("Runs needing attention", o.runs_open, "#/runs?show=open", `${o.runs_active} running now`, o.runs_open ? "warn" : "")}
      </div>
      <div class="pair">
        ${card({ icon: "inbox", title: "Inbox", right: lnk("open", "#/inbox"), body: drafts.length ? tbl(["Draft", "From"], drafts.map((d) => ({ cells: [d.subject || d.action_name || d.action, d.automation_id], href: `#/inbox/${d.id}` }))) : html`<div class="empty-line">Nothing to approve.</div>` })}
        ${card({ icon: "todo", title: "My next items", right: lnk("all", "#/items?tab=mine"), body: mine.length ? tbl([["Priority", "nw"], "Item", ["Due", "nw"]], mine.map((i) => ({ cells: [pri(i.priority), i.title, i.due ? html`<span class="${fmtDue(i.due).includes("late") ? "bad" : ""}">${fmtDue(i.due)}</span>` : ""], href: `#/items/${i.id}` }))) : html`<div class="empty-line">Nothing on your plate.</div>` })}
      </div>
      ${card({ icon: "runs", title: "Recent runs", right: lnk("all", "#/runs"), body: runs.length ? tbl(["Status", "Run", "Automation", "Trigger", ["Started", "nw"]], runs.map((r) => ({ cells: [runPill(r.status), r.title, r.automation_id, label(r.trigger), ago(r.created_at, " ago")], href: `#/runs/${r.id}` }))) : empty("No runs yet.", "Open an automation and press Run.", { icon: "runs" }) })}
      ${card({ icon: "bot", title: "Automations", body: html`<div class="pad">${o.automations} automation(s)${o.automations_unhealthy ? html` · <span class="bad">${o.automations_unhealthy} failing health checks</span>` : ""} · ${lnk("open", "#/automations")}</div>` })}`);
  };
  await load(detail, draw, { skel: skelCards(3), what: "the overview" });
  return onChange(["run", "item", "draft", "health", "registry", "trigger"], draw, 800);
}

