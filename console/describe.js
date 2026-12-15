// Static drawing of the description line under a definition's title: who
// wrote the description, and whether it still matches the file.
import { html, ic, btn, lnk } from "./mock.js";

export function descLine(state, { tool = "Claude Code", age = "2h" } = {}) {
  switch (state) {
    case "generated":
      return html`<div class="descline">${ic("sparkle")}<span>Described by ${tool} from this file · ${age} ago · rewritten only when the file changes</span>${btn("Describe again", { cls: "sm quiet", icon: "refresh" })}</div>`;
    case "updating":
      return html`<div class="descline">${ic("sparkle")}<span>The file changed 1m ago; ${tool} is updating the description…</span></div>`;
    case "yours":
      return html`<div class="descline">${ic("user")}<span>Written by you; Hangar never changes it.</span></div>`;
    case "yours-stale":
      return html`<div class="descline warn">${ic("alert")}<span>The file changed since you wrote this description; it may no longer say what this is for.</span>${btn("Describe it for me", { cls: "sm", icon: "sparkle" })}${btn("Keep mine", { cls: "sm quiet" })}</div>`;
    case "missing":
      return html`<div class="descline">${ic("sparkle")}<span>No description yet; ${tool} is writing one from the file…</span></div>`;
    case "no-tool":
      return html`<div class="descline warn">${ic("alert")}<span>No description, and no AI tool is ready to write one (or <span class="mono">describe: off</span>).</span>${lnk("AI tools", "#")}</div>`;
    case "failed":
      return html`<div class="descline warn">${ic("alert")}<span>Couldn’t write a description: Codex stopped: you've hit your usage limit.</span>${btn("Try again", { cls: "sm", icon: "refresh" })}</div>`;
    default:
      return "";
  }
}
