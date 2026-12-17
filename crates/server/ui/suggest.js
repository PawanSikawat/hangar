// Suggested settings (#14 slice 5): Change (the exact line first, then the
// file's hash back), Keep as is and Undo, shared by the Inbox and the
// automation page's Learning card.

import { post } from "./api.js";
import { html, btn, diff } from "./components.js";
import { dialog, toast } from "./page.js";

const lines = (text) => text.split("\n").filter(Boolean).map((l) => [l[0] === "+" || l[0] === "-" ? l[0] : "", l.replace(/^[+-] ?/, "")]);

/** Show the one-line change, and write it only on Change. Resolves true when written. */
export async function changeSetting(x) {
  let dry;
  try {
    dry = await post(`/suggestions/${x.id}/apply`, { dry_run: true });
  } catch (e) { toast(`Not changed: ${e.message}`, "bad"); return false; }
  const d = await dialog(`Run ${x.name} ${x.to_words}?`, html`<div>Hangar changes one line in <span class="mono">${dry.file}</span>:</div>${diff(lines(dry.diff))}<div class="muted">About ${x.per_day[1]} runs a day instead of ${x.per_day[0]}. Undo it from the automation's Learning card.</div>`,
    html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Change", { kind: "primary", icon: "check", data: { act: "yes" } })}`, { icon: "clock", wide: true });
  if (d?.act !== "yes") return false;
  try {
    const done = await post(`/suggestions/${x.id}/apply`, { hash: dry.hash });
    toast(`Schedule changed to ${x.to_words} · saved to ${done.file}`, "ok");
    return true;
  } catch (e) { toast(`Not changed: ${e.message}`, "bad"); return false; }
}

/** Keep the setting: that value is never suggested again. */
export async function keepSetting(x) {
  try {
    await post(`/suggestions/${x.id}/dismiss`);
    toast(`Kept as is. Hangar will not suggest ${x.to_words} for ${x.automation_id} again.`, "ok");
    return true;
  } catch (e) { toast(e.message, "bad"); return false; }
}

/** Put the old schedule back, if the file still holds the one Hangar wrote. */
export async function undoSetting(x) {
  try {
    await post(`/suggestions/${x.id}/undo`);
    toast(`Undone: ${x.name} runs ${x.from_words} again`, "ok");
    return true;
  } catch (e) { toast(`Not undone: ${e.message}`, "bad"); return false; }
}
