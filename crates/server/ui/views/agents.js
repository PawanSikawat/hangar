// AI tools: the agents Hangar can run (Claude Code, Codex, Antigravity), what
// Hangar can enforce with each, "Verify safety" on this machine, the default
// tool and each tool's default model and effort.

import { api, post, put } from "../api.js";
import { reconcile, serialized } from "../verify-toast.js";
import { html, v, head, card, kv, grid, btn, pill, lnk, select, alert, code, checkRing, skelCards } from "../components.js";
import { layout, load, toast, ago } from "../page.js";
import { onChange } from "../live.js";
import { setCrumbs } from "../shell.js";

const STATUS = {
  ready: ["ready", "ok"],
  unverified: ["not verified", "warn"],
  blocked: ["blocked", "bad"],
  missing: ["not installed", ""],
  signed_out: ["not signed in", "warn"],
};
const INSTALL = { claude: "npm install -g @anthropic-ai/claude-code", codex: "brew install codex", antigravity: "curl -fsSL https://antigravity.google/install.sh | sh" };
const LOGIN = { claude: "claude auth login", codex: "codex login", antigravity: "agy" };

const checkRow = (status, label, detail) => html`<div class="check-row">${checkRing(status)}<span class="lab">${label}</span><span class="det">${detail}</span></div>`;

function lastVerified(a) {
  const ver = a.verification;
  if (!ver) return "never";
  const enforced = a.enforce.filter((r) => r.status === "pass").length;
  const when = html`${ago(ver.at, " ago")}${a.verified_current ? "" : ` · for ${ver.version}, not the installed version`}`;
  const by = ver.started_by === "hangar" ? html` · <span class="muted">started by Hangar</span>` : "";
  // Current-probe records count only when trusted (the hard-link line passed): `passed` alone is not enough.
  const ok = ver.passed && (!a.verified_current || a.verification_trusted);
  return ok ? html`${when}${by} · ${enforced} of ${a.enforce.length} enforced` : html`<span class="bad">failed</span> ${when}${by}`;
}

function agentCard(a) {
  const [word, tone] = STATUS[a.status] || [a.status, ""];
  const missing = a.status === "missing";
  const signedOut = a.status === "signed_out";
  const verifyBtn = btn(a.verifying ? "Verifying…" : "Verify safety", { icon: "shield", cls: "sm", disabled: a.verifying, data: { verify: a.id } });
  const right = missing || signedOut
    ? btn("Check again", { icon: "refresh", cls: "sm", data: { fresh: "1" } })
    : html`${a.default ? "" : btn("Make default", { cls: "sm", data: { mkdefault: a.id } })}${verifyBtn}`;
  const models = [["", "the tool's own default"], ...[...new Set([...(a.model ? [a.model] : []), ...a.models])].map((m) => [m, m])];
  const efforts = [["", "the tool's own default"], ...a.efforts.map((e) => [e, e])];
  const rows = a.verifying
    ? a.enforce.map((r) => (["writes", "network"].includes(r.id) ? checkRow("skip", r.label, html`<span class="muted">checking…</span>`) : checkRow(r.status, r.label, r.how)))
    : a.enforce.map((r) => checkRow(r.status, r.label, r.how));
  const account = a.signed_in === false ? html`<span class="warn">not signed in</span>` : a.account || (a.signed_in ? "signed in" : "unknown");
  return card({
    icon: "sparkle",
    title: a.name,
    tag: a.default ? "default" : "",
    aside: pill(word, tone),
    right,
    id: `agent-${a.id}`,
    body: missing
      ? html`<div class="pad stack">${alert(`${a.name} is not installed.`, html`${a.unrunnable ? html`${a.problem.replaceAll("`", "")}. Install the build for this machine, then press Check again: ` : "Install it, then press Check again: "}${code(INSTALL[a.id], { lang: "text" })}<span class="muted">Hangar looks for <span class="mono">${a.binary}</span>; set <span class="mono">agents.${a.id}.binary</span> in hangar.yaml if it lives elsewhere.</span>`)}</div>`
      : html`
        ${signedOut ? html`<div class="pad">${alert("Not signed in.", html`Sign in once in a terminal, then press Check again: <code>${LOGIN[a.id]}</code>`, "warn")}</div>` : ""}
        ${a.unchecked?.length ? html`<div class="pad">${alert(`Verify safety has ${a.unchecked.length} ${a.unchecked.length === 1 ? "check" : "checks"} this version has not run.`, html`Added since it was last verified: ${a.unchecked.join("; ")}. Its runs are not blocked; press Verify safety to run them.`, "warn")}</div>` : ""}
        ${a.could_not_check ? html`<div class="pad">${alert("The last re-check could not run.", html`${ago(a.could_not_check.at, " ago")}: ${a.could_not_check.reason}. The earlier pass of ${a.could_not_check.version} still stands, and its runs are not blocked; press Verify safety again when it can.`, "warn")}</div>` : ""}
        ${a.status === "blocked" && a.user_settings_problem ? html`<div class="pad">${alert(`Hangar will not run ${a.name} automations.`, a.user_settings_problem, "bad")}</div>` : ""}
        ${a.status === "blocked" && !a.user_settings_problem && a.problem ? html`<div class="pad">${alert(`Hangar will not run ${a.name} until its safety check passes.`, a.problem.replace(/^failed its safety check: /, ""), "bad")}</div>` : ""}
        ${a.status === "unverified" && a.auto_verify && !a.verifying ? html`<div class="pad">${alert("Not verified on this machine yet.", "Hangar checks a new version by itself when a run needs it, or press Verify safety now.", "warn")}</div>` : ""}
        ${a.status === "unverified" && !a.auto_verify ? html`<div class="pad">${alert("Not verified on this machine yet.", html`Automatic checking is off for it (<span class="mono">agents.${a.id}.auto_verify: false</span> in hangar.yaml), so its runs are blocked until you press Verify safety.`, "warn")}</div>` : ""}
        ${a.verifying && a.auto_checking ? html`<div class="pad">${alert(`Hangar is running Verify safety on ${a.name} itself.`, `Started by Hangar after the version changed, with the tool's own login: one short check, a few cents.${a.runs_waiting ? ` ${a.runs_waiting} ${a.runs_waiting === 1 ? "run waits" : "runs wait"} for it and start when it passes.` : ""} If it fails, those runs are blocked and one row appears in your Inbox.`, "info")}</div>` : ""}
        ${a.verification && !a.verification_trusted && a.verification.started_by === "hangar" && a.verified_current ? html`<div class="pad">${alert(`Hangar checked ${a.name} ${a.verification.version} itself, and it failed.`, html`One row waits in your ${lnk("Inbox", "#/inbox")}. Press Verify safety to check again once it is fixed.`, "bad")}</div>` : ""}
        ${grid(3, [
          kv("Binary", html`<span class="mono">${a.path || a.binary}</span>`, a.version ? `version ${a.version}` : ""),
          kv("Account", account, a.quota || ""),
          kv("Used by", a.used_by.length ? html`${a.used_by.map((u, i) => html`${i ? ", " : ""}${lnk(u, `#/automations/${u}`)}`)}` : "no automation yet"),
          kv("Default model", select(models, a.model || "", { name: `model-${a.id}`, a: { "data-defaults": a.id } })),
          kv("Default effort", select(efforts, a.effort || "", { name: `effort-${a.id}`, a: { "data-defaults": a.id } })),
          kv("Last verified", lastVerified(a)),
          kv("Automatic check", a.auto_verify ? "on" : html`<span class="warn">off</span>`, a.auto_verify ? "when its version changes" : `agents.${a.id}.auto_verify: false in hangar.yaml`),
        ])}
        <div class="checks">${rows}</div>`,
    note: missing ? "" : "Verify safety runs one short, cheap run in a scratch folder (state/verify): a write outside it, a write into a read-only folder, a listed host and an unlisted one. Hangar checks the files itself; the rows above then show what this machine really enforces.",
  });
}

export async function renderAgents(host) {
  setCrumbs(["App", "AI tools"]);
  const { detail } = layout(host, "canvas");
  let busy = false;

  const draw = async (fresh = false) => {
    const agents = await api(`/agents${fresh ? "?fresh=true" : ""}`);
    const ready = agents.filter((a) => a.status === "ready").length;
    const def = agents.find((a) => a.default);
    detail.innerHTML = v(html`
      ${head("AI tools", [`${ready} of ${agents.length} ready`, html`default: <b>${def ? def.name : "none"}</b>`], "Each automation runs on one AI tool; a single run can use another. Hangar only starts a run where the tool can enforce what the automation is allowed to do, and says what it cannot.")}
      ${agents.map(agentCard)}`);
    wire();
  };

  function wire() {
    detail.querySelectorAll("[data-verify]").forEach((b) => (b.onclick = async () => {
      try {
        await post(`/agents/${b.dataset.verify}/verify`);
        toast("Verifying… this takes a minute or two", "info");
        draw();
      } catch (e) { toast(e.message, "bad"); }
    }));
    detail.querySelectorAll("[data-mkdefault]").forEach((b) => (b.onclick = async () => {
      try {
        await put("/agents/default", { agent: b.dataset.mkdefault });
        toast(`New automations without an executor, and triage, now use ${b.closest(".card").querySelector(".h b")?.textContent || b.dataset.mkdefault} · saved to hangar.yaml`, "ok");
        draw();
      } catch (e) { toast(`Not changed: ${e.message}`, "bad"); }
    }));
    detail.querySelectorAll("[data-fresh]").forEach((b) => (b.onclick = async () => { b.disabled = true; await draw(true); }));
    detail.querySelectorAll("select[data-defaults]").forEach((s) => (s.onchange = async () => {
      const id = s.dataset.defaults;
      const model = detail.querySelector(`select[name="model-${id}"]`).value || null;
      const effort = detail.querySelector(`select[name="effort-${id}"]`).value || null;
      busy = true;
      try {
        await put(`/agents/${id}`, { model, effort });
        toast("Saved to hangar.yaml", "ok");
      } catch (e) { toast(`Not saved: ${e.message}`, "bad"); }
      busy = false;
      draw();
    }));
  }

  await load(detail, () => draw(), { skel: skelCards(3), what: "AI tools" });
  // The record time the page last saw per tool: a toast only for a check that finished since
  // (verify-toast.js). No baseline (the fetch failed) seeds silently on the next list.
  let known = (await api("/agents").then((l) => reconcile(null, l).known, () => null));
  // One run at a time (verify-toast.js `serialized`), so out-of-order fetches cannot move `known` back.
  const handle = serialized(async (c) => {
    // An agents change or a reconnect/resync ("*"): a check may have ended in it, for any tool. The
    // toast never waits on the screen: only the redraw is skipped while you are typing or choosing.
    const list = c?.kind === "agents" || c?.kind === "*" ? await api("/agents").catch(() => null) : null;
    const editing = busy || (document.activeElement && detail.contains(document.activeElement) && document.activeElement.tagName === "SELECT");
    if (!editing) await draw();
    if (!list) return;
    const r = reconcile(known, list);
    known = r.known;
    for (const t of r.toasts) toast(t.text, t.kind);
  });
  const stop = onChange(["agents", "registry"], handle, 300);
  return { teardown() { stop(); } };
}
