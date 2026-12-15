import { view, layout, top, html, head, card, tbl, empty, lnk, pri, runPill, alert, skelCards, btn, ic } from "../mock.js";
import { DRAFTS, ITEMS, RUNS } from "../data.js";

const tile = (label, value, sub = "", tone = "") => html`<a class="tile" href="#"><small>${label}</small><b class="${tone}">${value}</b><span>${sub}</span></a>`;

function overview({ calm = false, problems = 0, first = false } = {}) {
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
      ${tile("Waiting for approval", drafts.length, "drafts in the inbox", drafts.length ? "warn" : "")}
      ${tile("My action items", mine.length, calm || first ? "0 required · 0 overdue" : "3 required · 1 overdue", calm || first ? "" : "bad")}
      ${tile("Waiting on others", calm || first ? 0 : 1, "owned by someone or blocked")}
      ${tile("Runs needing attention", calm || first ? 0 : 4, calm || first ? "0 running now" : "1 running now", calm || first ? "" : "warn")}
    </div>
    <div class="pair">
      ${card({ icon: "inbox", title: "Inbox", right: lnk("open", "#"), body: drafts.length ? tbl(["Draft", "From"], drafts.map((d) => [d.subject, d.auto])) : html`<div class="empty-line">Nothing waiting for approval.</div>` })}
      ${card({ icon: "todo", title: "My next items", right: lnk("all", "#"), body: mine.length ? tbl([["Priority", "nw"], "Item", ["Due", "nw"]], mine.slice(0, 6).map((i) => [pri(i.priority), i.title, i.due ? html`<span class="${i.due.includes("late") ? "bad" : ""}">${i.due}</span>` : ""])) : html`<div class="empty-line">Nothing on your plate.</div>` })}
    </div>
    ${card({ icon: "runs", title: "Recent runs", right: lnk("all", "#"), body: runs.length ? tbl(["Status", "Run", "Automation", "Trigger", ["Started", "nw"]], runs.map((r) => [runPill(r.status), r.title, r.auto, r.trigger.replace("_", " "), `${r.age} ago`])) : html`<div class="empty-line">No runs yet.</div>` })}
    ${card({ icon: "bot", title: "Automations", body: first ? html`<div class="pad">No automations yet · ${lnk("how to add one", "#")}</div>` : html`<div class="pad">4 automations · <span class="bad">1 failing health checks</span> · ${lnk("see them", "#")}</div>` })}`);
}

view("overview", {
  label: "Overview", icon: "home", shape: "canvas", summary: "What needs me now, what is running, what is unhealthy.",
  states: {
    default: { label: "Things need you", covers: ["GET /overview", "drafts", "my items", "recent runs"], render: () => overview() },
    calm: { label: "Nothing urgent", badges: { inbox: 0, items: 0, runs: 0, health: 0 }, render: () => overview({ calm: true }) },
    problems: { label: "Definition problems", covers: ["problems alert"], render: () => overview({ problems: 2 }) },
    paused: { label: "Everything paused", paused: true, covers: ["paused banner", "Resume"], render: () => overview() },
    first: { label: "First run, empty home", badges: { inbox: 0, items: 0, runs: 0, automations: 0, health: 0 }, render: () => overview({ first: true }) },
    loading: { label: "Loading", render: () => { top(["Work", "Overview"]); layout("canvas").detail(skelCards(3)); } },
    error: {
      label: "Server unreachable", offline: true, covers: ["load failure", "Retry", "reconnecting"],
      render: () => { top(["Work", "Overview"]); layout("canvas").detail(alert("Couldn’t load the overview.", "Failed to fetch. Is hangar serve still running?", "bad", btn("Retry", { icon: "refresh", cls: "sm" }))); },
    },
  },
});
