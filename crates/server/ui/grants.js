// One-click fixes: grant an automation one more program or host. The change is
// shown (a dry run) and made only after the owner confirms it.

import { post } from "./api.js";
import { html, btn, code } from "./components.js";
import { dialog, toast } from "./page.js";

/** `fix` = {kind: "tool" | "host", value, warning?}. Resolves to whether it was applied. */
export async function applyGrant(automationId, fix) {
  let preview;
  try {
    preview = await post(`/automations/${automationId}/grants`, { kind: fix.kind, value: fix.value, dry_run: true });
  } catch (e) {
    toast(`No change made: ${e.message}`, "bad");
    return false;
  }
  const title = fix.kind === "tool" ? `Add ${fix.value} to ${automationId}?` : `Add host ${fix.value} to ${automationId}?`;
  const ok = await dialog(title, html`<div class="stack"><span>This changes <span class="mono">${preview.file}</span>:</span>${code(preview.diff, { lang: "diff" })}${fix.warning ? html`<span class="muted">${fix.warning}</span>` : ""}</div>`,
    html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn(fix.kind === "tool" ? `Add ${fix.value}` : "Add host", { kind: "primary", icon: "plus", data: { act: "yes" } })}`, { icon: "shield" });
  if (!ok || ok.act !== "yes") return false;
  try {
    await post(`/automations/${automationId}/grants`, { kind: fix.kind, value: fix.value }, preview.seen);
    toast(`Saved to ${preview.file}; the next run can use it`, "ok");
    return true;
  } catch (e) {
    toast(`No change made: ${e.message}`, "bad");
    return false;
  }
}
