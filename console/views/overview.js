import { view, layout, top, html, head, card, tbl, empty, lnk, pri, runPill, alert, skelCards, btn, ic } from "../mock.js";
import { DRAFTS, ITEMS, RUNS } from "../data.js";

const tile = (label, value, sub = "", tone = "") => html`<a class="tile" href="#"><small>${label}</small><b class="${tone}">${value}</b><span>${sub}</span></a>`;

/** Spend this month against the home's cap (#5); `state`: "ok", "near", "reached". */
function spendCard(state = "ok") {
  const spent = { ok: 18.4, near: 41.2, reached: 50.6 }[state];
  const pct = Math.min(100, Math.round((spent / 50) * 100));
  const tone = state === "reached" ? "bad" : state === "near" ? "warn" : "";
  const fill = state === "reached" ? "var(--bad)" : state === "near" ? "var(--warn)" : "var(--text-2)";
  return card({
    icon: "pulse", title: "Spend this month", aside: "December · every AI-tool call Hangar made", right: lnk("hangar.yaml budget", "#"),
    body: html`<div class="pad stack">
      ${state === "reached" ? alert("Budget reached: this home spent $50.60 of $50.00 this month.", "New runs, triage, descriptions and analyses wait until 1 January or until you raise budget.monthly_usd in hangar.yaml. Verify safety and approved deliveries still run.", "bad") : ""}
      <div><b class="${tone}">$${spent.toFixed(2)}</b> <span class="muted">of $50.00 · ${pct}%</span><div class="meter"><i style="width:${pct}%;background:${fill}"></i></div><span class="muted">3.2M tokens · 4 calls with unknown cost (Codex reports tokens only) · 2 skipped by a cap</span></div>
    </div>
    ${tbl(["Automation", ["This month", "nw"], ["Its cap", "nw"]], [
      ["pr-review", "$12.50", "$30.00"],
      ["issue-triage", html`<span class="muted">2.9M tokens · cost unknown</span>`, "—"],
      [html`<span class="muted">Hangar itself (triage, descriptions, analyses, Verify safety)</span>`, "$1.30", "—"],
    ])}
    <div class="pad muted">By tool: Claude Code $13.80 · Codex 2.9M tokens. By kind: runs $11.90 · deliveries $0.60 (never capped) · Hangar's own calls $1.30.</div>`,
    note: "Caps are in USD per calendar month; a run already going finishes. November: $31.80 · October: $27.15.",
  });
}

function overview({ calm = false, problems = 0, first = false, spend = "ok" } = {}) {
  top(["Work", "Overview"]);
  const { detail } = layout("canvas");
  const drafts = calm || first ? [] : DRAFTS.filter((d) => d.status === "pending");
  const mine = calm || first ? [] : ITEMS.filter((i) => i.owner === "me" && !["done", "dropped"].includes(i.status));
  const runs = first ? [] : calm ? RUNS.filter((r) => r.status === "succeeded" && r.closure === "closed") : RUNS.slice(0, 6);
  detail(html`
    ${head("Overview", [calm || first ? "Nothing urgent." : "Some things need you."])}
    ${problems ? alert(`${problems} problems in your definitions.`, lnk("See them on the Health page", "#"), "warn") : ""}
    ${first ? alert("Welcome to Hangar.", html`Your home is <span class="mono">~/Hangar</span>. Add a folder under <span class="mono">automations/</span> with an <span class="mono">automation.yaml</span>, or run <span class="mono">hangar init</span> for two examples.`, "", btn("Open Settings", { cls: "sm", icon: "settings" })) : ""}
    <div class="tiles">
      ${tile("Waiting on you", calm || first ? 0 : 9, calm || first ? "nothing in the inbox" : "1 held · 3 drafts · 2 suggestions · 3 problems", calm || first ? "" : "bad")}
      ${tile("My action items", mine.length, calm || first ? "0 required · 0 overdue" : "3 required · 1 overdue", calm || first ? "" : "bad")}
      ${tile("Waiting on others", calm || first ? 0 : 1, "owned by someone or blocked")}
      ${tile("Runs needing attention", calm || first ? 0 : 4, calm || first ? "0 running now" : "1 running now", calm || first ? "" : "warn")}
    </div>
    <div class="pair">
      ${card({ icon: "inbox", title: "Waiting on you", right: lnk("open the inbox", "#"), body: calm || first ? html`<div class="empty-line">Nothing waits on you.</div>` : html`${tbl(["What", "Automation"], [
        [html`<span class="bad">Held:</span> a run showed signs of prompt injection`, "issue-triage"],
        [html`<span class="warn">1 health check fails:</span> Program jq`, "pr-review"],
        [html`<span class="warn">Does not load:</span> unknown field <span class="mono">schedul</span>`, "ci-watch"],
        [html`<span class="warn">Alerts to Slack are failing</span>`, html`<span class="muted">—</span>`],
        ...drafts.slice(0, 2).map((d) => [d.subject, d.auto]),
      ])}<div class="pad muted">and ${Math.max(0, drafts.length - 2)} more drafts · 2 suggestions</div>` })}
      ${card({ icon: "todo", title: "My next items", right: lnk("all", "#"), body: mine.length ? tbl([["Priority", "nw"], "Item", ["Due", "nw"]], mine.slice(0, 6).map((i) => [pri(i.priority), i.title, i.due ? html`<span class="${i.due.includes("late") ? "bad" : ""}">${i.due}</span>` : ""])) : html`<div class="empty-line">Nothing on your plate.</div>` })}
    </div>
    ${first ? "" : spendCard(spend)}
    ${card({ icon: "runs", title: "Recent runs", right: lnk("all", "#"), body: runs.length ? tbl(["Status", "Run", "Automation", "Trigger", ["Started", "nw"]], runs.map((r) => [runPill(r.status), r.title, r.auto, r.trigger.replace("_", " "), `${r.age} ago`])) : html`<div class="empty-line">No runs yet.</div>` })}
    ${card({ icon: "bot", title: "Automations", body: first ? html`<div class="pad">No automations yet · ${lnk("how to add one", "#")}</div>` : html`<div class="pad">4 automations · <span class="bad">1 failing health checks</span> · ${lnk("see them", "#")}</div>` })}`);
}

view("overview", {
  label: "Overview", icon: "home", shape: "canvas", summary: "What needs me now, what is running, what is unhealthy.",
  states: {
    default: { label: "Things need you", covers: ["GET /overview", "waiting on you (#28): one count with the sidebar", "my items", "recent runs"], badges: { inbox: 9 }, render: () => overview() },
    calm: { label: "Nothing urgent", badges: { inbox: 0, items: 0, runs: 0, health: 0 }, render: () => overview({ calm: true }) },
    problems: { label: "Definition problems", covers: ["problems alert"], render: () => overview({ problems: 2 }) },
    "spend-near": { label: "Spend at 80% of the home's cap", covers: ["GET /costs", "notified once"], tall: true, render: () => overview({ spend: "near" }) },
    "spend-reached": { label: "The home's budget is reached", covers: ["what waits and what still runs", "where to raise it"], tall: true, render: () => overview({ spend: "reached" }) },
    paused: { label: "Everything paused", paused: true, covers: ["paused banner", "Resume"], render: () => overview() },
    first: { label: "First run, empty home", badges: { inbox: 0, items: 0, runs: 0, automations: 0, health: 0 }, render: () => overview({ first: true }) },
    loading: { label: "Loading", render: () => { top(["Work", "Overview"]); layout("canvas").detail(skelCards(3)); } },
    error: {
      label: "Server unreachable", offline: true, covers: ["load failure", "Retry", "reconnecting"],
      render: () => { top(["Work", "Overview"]); layout("canvas").detail(alert("Couldn’t load the overview.", "Failed to fetch. Is hangar serve still running?", "bad", btn("Retry", { icon: "refresh", cls: "sm" }))); },
    },
  },
});
