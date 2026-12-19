// "AI tools": connect the agents Hangar can run (Claude Code, Codex,
// Antigravity), see what Hangar can enforce with each, verify it on this
// machine, and pick the default.
import { view, layout, top, html, head, card, kv, grid, btn, pill, tag, lnk, select, alert, code, checkRing, toasts, skelCards } from "../mock.js";
import { AGENTS } from "../data.js";

const STATUS = { ready: ["ready", "ok"], blocked: ["blocked", "bad"], missing: ["not installed", ""], signedout: ["not signed in", "warn"] };

const checkRow = (status, label, detail) =>
  html`<div class="check-row">${checkRing(status)}<span class="lab">${label}</span><span class="det">${detail}</span></div>`;

function agentCard(a, { verifying = false, failed = false } = {}) {
  const [word, tone] = STATUS[a.status];
  const rows = a.enforce.map(([st, label, how], i) => {
    if (verifying && i < 3) return checkRow("skip", label, html`<span class="muted">checking…</span>`);
    if (failed && i === 0) return checkRow("fail", label, html`<b class="bad">A write outside the run folder succeeded.</b> Hangar will not run ${a.name} until this check passes.`);
    return checkRow(st, label, how);
  });
  const missing = a.status === "missing";
  const signedOut = a.status === "signedout";
  const right = missing || signedOut
    ? btn("Check again", { icon: "refresh", cls: "sm" })
    : html`${a.default ? "" : btn("Make default", { cls: "sm" })}${btn(verifying ? "Verifying…" : "Verify safety", { icon: "shield", cls: "sm", kind: verifying ? "" : "", disabled: verifying })}`;
  return card({
    icon: "sparkle",
    title: a.name,
    tag: a.default ? "default" : "",
    aside: html`${pill(word, tone)}`,
    right,
    body: missing
      ? html`<div class="pad stack">${alert(`${a.name} is not installed.`, html`Install it, then press Check again: ${code(a.install || `brew install ${a.id}`, { lang: "text" })}`)}</div>`
      : html`
        ${signedOut ? html`<div class="pad">${alert("Not signed in.", html`Sign in once in a terminal, then press Check again: <code>${a.login || `${a.id} login`}</code>`, "warn")}</div>` : ""}
        ${a.unchecked?.length ? html`<div class="pad">${alert(`Verify safety has ${a.unchecked.length} ${a.unchecked.length === 1 ? "check" : "checks"} this version has not run.`, html`Added since it was last verified: ${a.unchecked.join("; ")}. Its runs are not blocked; press Verify safety to run them.`, "warn")}</div>` : ""}
        ${a.status === "blocked" ? html`<div class="pad">${alert("Hangar will not run Antigravity automations.", "Your Antigravity settings hold allow rules, which Antigravity adds to every run. Remove the allow rules from ~/.gemini/antigravity-cli/settings.json, or keep them and use another tool.", "bad")}</div>` : ""}
        ${grid(3, [
          kv("Binary", html`<span class="mono">${a.binary}</span>`, `version ${a.version}`),
          kv("Account", a.signedIn),
          kv("Used by", a.used.length ? html`${a.used.map((u, i) => html`${i ? ", " : ""}${lnk(u, "#")}`)}` : "no automation yet"),
          kv("Default model", select(a.models, a.model)),
          kv("Default effort", select(["low", "medium", "high", "max"], a.effort)),
          kv("Last verified", a.verified ? `${a.verified} · ${a.enforce.filter(([s]) => s === "pass").length} of ${a.enforce.length} enforced` : "never"),
        ])}
        <div class="checks">${rows}</div>`,
    note: missing ? "" : "Verify safety runs a one-cent check in a scratch folder: a write outside it, a listed host, an unlisted host. The rows above then show what this machine really enforces.",
  });
}

function page({ agents = AGENTS, verifying = "", failed = "", toast = null, loading = false } = {}) {
  top(["App", "AI tools"]);
  const { detail } = layout("canvas");
  if (loading) { detail(skelCards(3)); return; }
  const ready = agents.filter((a) => a.status === "ready").length;
  detail(html`
    ${head("AI tools", [`${ready} of ${agents.length} ready`, html`default: <b>${agents.find((a) => a.default)?.name || "none"}</b>`], "Each automation runs on one AI tool; a single run can use another. Hangar only starts a run where the tool can enforce what the automation is allowed to do, and says what it cannot.")}
    ${agents.map((a) => agentCard(a, { verifying: verifying === a.id, failed: failed === a.id }))}`);
  if (toast) toasts([toast]);
}

const withStatus = (id, status, extra = {}) => AGENTS.map((a) => (a.id === id ? { ...a, status, ...extra } : a));

view("agents", {
  label: "AI tools", icon: "sparkle", shape: "canvas", summary: "Connect Claude Code, Codex and Antigravity; see what Hangar enforces with each.",
  states: {
    default: { label: "Three tools, one blocked by its settings", covers: ["GET /agents", "status, account, models", "what Hangar enforces"], render: () => page() },
    verifying: { label: "Verify safety running", covers: ["POST /agents/:id/verify"], render: () => page({ verifying: "codex" }) },
    verified: { label: "Verified", render: () => page({ toast: [html`Codex verified: 3 of 5 enforced, as expected · <b>62.7k tokens</b>`, "ok"] }) },
    "verify-failed": { label: "A check failed", covers: ["tool blocked until it passes"], render: () => page({ failed: "codex", toast: ["Codex failed a safety check; Hangar will not run it until it passes", "bad"] }) },
    "not-installed": { label: "A tool not installed", render: () => page({ agents: withStatus("codex", "missing", { install: "brew install codex" }) }) },
    "signed-out": { label: "A tool not signed in", render: () => page({ agents: withStatus("codex", "signedout", { signedIn: "not signed in", login: "codex login" }) }) },
    default_changed: { label: "Default changed", render: () => page({ agents: AGENTS.map((a) => ({ ...a, default: a.id === "codex" })), toast: ["New automations and triage now use Codex", "ok"] }) },
    loading: { label: "Loading", render: () => page({ loading: true }) },
    unchecked: { label: "Newer checks this version has not run: named, never blocking (#39)", tall: true, covers: ["AgentStatus.unchecked", "probe::LATER_CHECKS"], render: () => page({ agents: AGENTS.map((a) => (a.id === "codex" ? { ...a, unchecked: ["A call with no tools reads nothing", "AI-tool config cannot be planted for a later session"] } : a)) }) },
    "antigravity-own-config": { label: "Antigravity: your MCP servers denied in every run, your hooks named (#36)", tall: true, covers: ["mcp(*) denied", "mcp(…) allow rules block it", "hooks from ~/.gemini/config"], render: () => page() },
  },
});
