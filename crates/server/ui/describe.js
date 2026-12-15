// The line under a definition's title that says who wrote its description and
// whether it still matches the file, with the actions that fit:
// "Describe again", "Describe it for me", "Keep mine".

import { api, post } from "./api.js";
import { html, v, ic, btn, lnk, ticks } from "./components.js";
import { toast, ago } from "./page.js";

const TOOLS = { claude: "Claude Code", codex: "Codex", antigravity: "Antigravity" };
let toolName = null;
async function defaultTool() {
  if (!toolName) {
    const meta = await api("/meta").catch(() => null);
    toolName = TOOLS[meta?.settings?.default_agent] || "the default AI tool";
  }
  return toolName;
}

function line(st, tool) {
  const s = st.state;
  if (s === "generated") return html`<div class="descline">${ic("sparkle")}<span>Described by ${tool} from this file${st.written_at ? html` · ${ago(st.written_at, " ago")}` : ""} · rewritten only when the file changes</span>${btn("Describe again", { cls: "sm quiet", icon: "refresh", data: { describe: "1" } })}</div>`;
  if (s === "updating") return html`<div class="descline">${ic("sparkle")}<span>The file changed; ${tool} is updating the description…</span></div>`;
  if (s === "yours") return html`<div class="descline">${ic("user")}<span>Written by you; Hangar never changes it.</span></div>`;
  if (s === "yours_stale") return html`<div class="descline warn">${ic("alert")}<span>The file changed since you wrote this description; it may no longer say what this is for.</span>${btn("Describe it for me", { cls: "sm", icon: "sparkle", data: { describe: "1" } })}${btn("Keep mine", { cls: "sm quiet", data: { keep: "1" } })}</div>`;
  if (s === "missing") return html`<div class="descline">${ic("sparkle")}<span>No description yet; ${tool} is writing one from the file…</span></div>`;
  if (s === "no_tool") return html`<div class="descline warn">${ic("alert")}<span>No description, and no AI tool is ready to write one (or <span class="mono">describe: off</span>).</span>${lnk("AI tools", "#/agents")}</div>`;
  if (s === "failed") return html`<div class="descline warn">${ic("alert")}<span>Couldn’t write a description: ${ticks(st.error || "unknown error")}</span>${btn("Try again", { cls: "sm", icon: "refresh", data: { describe: "1" } })}</div>`;
  return "";
}

/** Render the line into `host` for `target` = {kind, id, automation?}. */
export async function descLine(host, status, target, { onChange = () => {} } = {}) {
  if (!host) return;
  if (!status) { host.innerHTML = ""; return; }
  const tool = await defaultTool();
  host.innerHTML = v(line(status, tool));
  host.querySelector("[data-describe]")?.addEventListener("click", async (e) => {
    e.currentTarget.disabled = true;
    host.innerHTML = v(html`<div class="descline">${ic("sparkle")}<span>${tool} is writing the description…</span></div>`);
    try {
      await post("/describe", target);
      toast("Description written into the file", "ok");
    } catch (err) {
      toast(`Couldn’t write it: ${err.message}`, "bad");
    }
    onChange();
  });
  host.querySelector("[data-keep]")?.addEventListener("click", async () => {
    try {
      await post("/describe/keep", target);
      toast("Kept your description", "ok");
    } catch (err) {
      toast(err.message, "bad");
    }
    onChange();
  });
}
