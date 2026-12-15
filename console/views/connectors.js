import { view, layout, top, html, join, head, card, tbl, pill, chip, lnk, empty, skelDetail } from "../mock.js";

const TONE = { read: "", draft: "warn", write: "warn", destructive: "bad" };
const CONNECTORS = [
  { id: "github", name: "GitHub", desc: "Pull requests, issues and the API through the gh CLI.", check: "gh auth status", levels: { read: ["Bash(gh pr view *)", "Bash(gh pr diff *)", "Bash(gh api repos/*)", "Bash(gh search prs *)"], write: ["Bash(gh pr comment *)", "Bash(gh pr review *)"] }, used: ["release-vote", "pr-digest"] },
  { id: "gmail", name: "Gmail", desc: "Your mailbox, through the claude.ai Gmail connector.", check: null, levels: { read: ["mcp__claude_ai_Gmail__search_threads", "mcp__claude_ai_Gmail__get_thread"], draft: ["mcp__claude_ai_Gmail__create_draft"], write: ["mcp__claude_ai_Gmail__send_message"] }, used: ["release-vote"] },
  { id: "slack", name: "Slack", desc: "Channels and threads through the claude.ai Slack connector.", check: null, levels: { read: ["mcp__claude_ai_Slack__slack_read_thread"] }, used: [] },
];

function page({ list = CONNECTORS, loading = false } = {}) {
  top(["Govern", "Connectors"]);
  const { detail } = layout("canvas");
  if (loading) { detail(skelDetail(2)); return; }
  detail(html`
    ${head("Connectors", [html`defined in <span class="mono">connectors.yaml</span>`], "Services automations may use. An automation asks for one at a level (read, draft, write, destructive); levels are cumulative, and only the tools of the granted levels are allowed.")}
    ${list.length ? list.map((c) => card({ icon: "plug", title: c.name, tag: c.id, aside: c.desc,
      right: c.check ? html`<span class="muted">checked by</span> <span class="mono">${c.check}</span>` : html`<span class="muted">not verifiable from outside Claude</span>`,
      body: tbl(["Level", "Grants"], Object.entries(c.levels).map(([lvl, tools]) => [pill(lvl, TONE[lvl]), html`<span class="chipset">${tools.map((t) => chip(t, "mono"))}</span>`])),
      note: c.used.length ? html`Used by ${join(c.used.map((a) => lnk(a, "#")), ", ")}` : "Not used by any automation." })) : empty("No connectors.", "Define services in connectors.yaml.", { icon: "plug" })}`);
}

view("connectors", {
  label: "Connectors", icon: "plug", shape: "canvas", summary: "Services, and the tools each access level grants.",
  states: {
    default: { label: "Connectors", covers: ["GET /connectors", "levels", "used by"], render: () => page() },
    empty: { label: "Empty", render: () => page({ list: [] }) },
    loading: { label: "Loading", render: () => page({ loading: true }) },
  },
});
