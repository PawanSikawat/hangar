// "AI tools": connect the agents Hangar can run (Claude Code, Codex,
// Antigravity), see what Hangar can enforce with each, verify it on this
// machine, and pick the default.
import { view, layout, top, html, head, card, kv, grid, btn, pill, tag, lnk, select, alert, code, checkRing, toasts, skelCards } from "../mock.js";
import { AGENTS } from "../data.js";
import { keychainName, installHint } from "../oswords.js";

// #52: a tool built for another CPU is "not installed", with the reason from AgentStatus.problem.
const STATUS = { ready: ["ready", "ok"], blocked: ["blocked", "bad"], missing: ["not installed", ""], signedout: ["not signed in", "warn"] };

const checkRow = (status, label, detail) =>
  html`<div class="check-row">${checkRing(status)}<span class="lab">${label}</span><span class="det">${detail}</span></div>`;

function agentCard(a, { verifying = false, failed = false, auto = "", os = "macos" } = {}) {
  // auto (#42): "checking" Hangar runs Verify safety itself after an update, "passed" it did and it passed, "failed", "off" auto_verify: false.
  verifying = verifying || auto === "checking";
  failed = failed || auto === "failed";
  const [word, tone] = auto === "off" ? ["not verified", "warn"] : STATUS[a.status];
  const rows = a.enforce.map(([st, label0, how0], i) => {
    let how = how0;
    const label = label0 === "@keychain" ? "The system keychain" : label0;
    if (label0 === "@keychain") how = `${keychainName(os)}: ${how}`;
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
      ? html`<div class="pad stack">${alert(`${a.name} is not installed.`, a.unrunnable ? html`${a.problem.replaceAll("`", "")}. Install the build for this machine, then press Check again: ${code(a.install || installHint(os, a.id), { lang: "text" })}` : html`Install it, then press Check again: ${code(a.install || installHint(os, a.id), { lang: "text" })}`)}</div>`
      : html`
        ${auto === "checking" ? html`<div class="pad">${alert(`${a.name} updated to 0.178.0: Hangar is running Verify safety itself.`, "Started by Hangar, with the tool's own login: one short check, a few cents. 1 run waits for it and starts when it passes; if it fails, that run is blocked and one row appears in your Inbox.", "info")}</div>` : ""}
        ${auto === "failed" ? html`<div class="pad">${alert(`Hangar checked ${a.name} 0.178.0 itself, and it failed.`, html`Started by Hangar after the update. 1 run is blocked, and one row waits in your ${lnk("Inbox", "#")}. Press Verify safety to check again once it is fixed.`, "bad")}</div>` : ""}
        ${auto === "off" ? html`<div class="pad">${alert(`${a.name} 0.178.0 has not passed a safety check.`, html`Automatic checking is off for it (<span class="mono">agents.${a.id}.auto_verify: false</span> in hangar.yaml), so its runs are blocked until you press Verify safety.`, "warn")}</div>` : ""}
        ${signedOut ? html`<div class="pad">${alert("Not signed in.", html`Sign in once in a terminal, then press Check again: <code>${a.login || `${a.id} login`}</code>`, "warn")}</div>` : ""}
        ${a.couldNotCheck ? html`<div class="pad">${alert("The last re-check could not run.", html`2 h ago: ${a.couldNotCheck}. The earlier pass of ${a.version} still stands, and its runs are not blocked; press Verify safety again when it can.`, "warn")}</div>` : ""}
        ${a.unchecked?.length ? html`<div class="pad">${alert(`Verify safety has ${a.unchecked.length} ${a.unchecked.length === 1 ? "check" : "checks"} this version has not run.`, html`Added since it was last verified: ${a.unchecked.join("; ")}. Its runs are not blocked; press Verify safety to run them.`, "warn")}</div>` : ""}
        ${a.status === "blocked" ? html`<div class="pad">${alert("Hangar will not run Antigravity automations.", "Your Antigravity settings hold allow rules, which Antigravity adds to every run. Remove the allow rules from ~/.gemini/antigravity-cli/settings.json, or keep them and use another tool.", "bad")}</div>` : ""}
        ${grid(3, [
          kv("Binary", html`<span class="mono">${a.binary}</span>`, `version ${a.version}`),
          kv("Account", a.signedIn),
          kv("Used by", a.used.length ? html`${a.used.map((u, i) => html`${i ? ", " : ""}${lnk(u, "#")}`)}` : "no automation yet"),
          kv("Default model", select(a.models, a.model)),
          kv("Default effort", select(["low", "medium", "high", "max"], a.effort)),
          kv("Last verified", auto === "passed" ? html`2m ago · <span class="muted">started by Hangar</span> · ${a.enforce.filter(([s]) => s === "pass").length} of ${a.enforce.length} enforced` : auto === "failed" ? html`<span class="bad">failed</span> just now · <span class="muted">started by Hangar</span>` : a.verified ? `${a.verified} · ${a.enforce.filter(([s]) => s === "pass").length} of ${a.enforce.length} enforced` : "never"),
          kv("Automatic check", auto === "off" ? html`<span class="warn">off</span>` : html`on`, auto === "off" ? "auto_verify: false in hangar.yaml" : "when its version changes"),
        ])}
        <div class="checks">${rows}</div>`,
    note: missing ? "" : "Verify safety runs a one-cent check in a scratch folder: a write outside it, a listed host, an unlisted host. The rows above then show what this machine really enforces.",
  });
}

function page({ agents = AGENTS, verifying = "", failed = "", auto = "", toast = null, loading = false, os = "macos" } = {}) {
  top(["App", "AI tools"]);
  if (os === "linux") agents = agents.map((a) => ({ ...a, binary: a.binary.replace("/opt/homebrew/bin", "/usr/local/bin") }));
  const { detail } = layout("canvas");
  if (loading) { detail(skelCards(3)); return; }
  const ready = agents.filter((a) => a.status === "ready").length;
  detail(html`
    ${head("AI tools", [`${ready} of ${agents.length} ready`, html`default: <b>${agents.find((a) => a.default)?.name || "none"}</b>`], "Each automation runs on one AI tool; a single run can use another. Hangar only starts a run where the tool can enforce what the automation is allowed to do, and says what it cannot.")}
    ${agents.map((a) => agentCard(a, { verifying: verifying === a.id, failed: failed === a.id, auto: auto && a.id === "codex" ? auto : "", os }))}`);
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
    "not-installed-linux": { tall: true, os: "linux", label: "A tool not installed, on Linux: the install line is not brew (T13-F009)", covers: ["GET /meta os", "install hint by OS", "the keychain row names the system keychain"], render: () => page({ os: "linux", agents: withStatus("codex", "missing") }) },
    "linux": { tall: true, os: "linux", label: "Three tools on Linux: the keychain row says GNOME Keyring or KWallet (T13-F009)", covers: ["GET /meta os", "AgentStatus.enforce keychain row"], render: () => page({ os: "linux" }) },
    "foreign-cpu": { tall: true, label: "A tool built for another CPU: not installed, with the reason (#52)", covers: ["AgentStatus.unrunnable", "problem: cannot run on this machine"], render: () => page({ agents: withStatus("codex", "missing", { install: "brew install codex", unrunnable: "x", problem: "`codex` cannot run on this machine: it is built for x86_64 and this machine is aarch64 (no build for this machine's CPU)" }) }) },
    "signed-out": { label: "A tool not signed in", render: () => page({ agents: withStatus("codex", "signedout", { signedIn: "not signed in", login: "codex login" }) }) },
    default_changed: { label: "Default changed", render: () => page({ agents: AGENTS.map((a) => ({ ...a, default: a.id === "codex" })), toast: ["New automations and triage now use Codex", "ok"] }) },
    "auto-checking": { label: "A new version: Hangar is running Verify safety itself, runs wait (#42)", tall: true, covers: ["Verification.started_by", "AgentStatus.auto_checking", "runs wait, not fail"], render: () => page({ auto: "checking" }) },
    "auto-passed": { label: "Passed by itself: a quiet line, the tool is ready (#42)", tall: true, covers: ["started by Hangar in the record", "audit agent.verified by hangar", "waiting runs started"], render: () => page({ auto: "passed" }) },
    "auto-failed": { label: "Failed by itself: blocked, one Inbox row (#42)", tall: true, covers: ["verify_failed need", "run blocked with the usual reason"], render: () => page({ auto: "failed", toast: ["Codex failed a safety check Hangar ran itself; its runs are blocked", "bad"] }) },
    "auto-off": { label: "Automatic check off for a tool: today's behaviour, blocked until the button (#42)", tall: true, covers: ["auto_verify: false"], render: () => page({ auto: "off" }) },
    loading: { label: "Loading", render: () => page({ loading: true }) },
    "could-not-check": { label: "A re-check that could not prove a line keeps the earlier pass and says why (#88)", tall: true, covers: ["AgentStatus.could_not_check", "only a real failure replaces a pass"], render: () => page({ agents: AGENTS.map((a) => (a.id === "claude" ? { ...a, couldNotCheck: "the listed host did not answer, so the network lines could not be proven (offline?)" } : a)) }) },
    unchecked: { label: "Newer checks this version has not run: named, never blocking (#39)", tall: true, covers: ["AgentStatus.unchecked", "probe::LATER_CHECKS"], render: () => page({ agents: AGENTS.map((a) => (a.id === "codex" ? { ...a, unchecked: ["A call with no tools reads nothing", "AI-tool config cannot be planted for a later session"] } : a)) }) },
    "antigravity-own-config": { label: "Antigravity: your MCP servers denied in every run, your hooks named (#36)", tall: true, covers: ["mcp(*) denied", "mcp(…) allow rules block it", "hooks from ~/.gemini/config"], render: () => page() },
  },
});
