// Send unless you stop it (#75): the card on an action's page and on an automation's page that lists each entry
// with what it did, and its Change delay… and Turn off. Each is previewed (the exact lines) and written only with
// the file's hash as previewed, whether the entry came from an accepted offer or was written by hand.

import { api, post } from "./api.js";
import { html, v, card, btn, tbl, lnk, diff } from "./components.js";
import { dialog, toast } from "./page.js";

const lines = (text) => text.split("\n").filter(Boolean).map((l) => [l[0] === "+" || l[0] === "-" ? l[0] : "", l.replace(/^[+-] ?/, "")]);
const DELAYS = [[600, "10 min"], [1800, "30 min"], [3600, "1 hour"]];
const day = (iso) => (iso ? new Date(iso).toLocaleDateString(undefined, { day: "numeric", month: "short" }) : "you wrote it");

/** The card for `notes` (the `/send-afters` rows to show), or "" when there are none. */
export function sendAfterCard(notes) {
  if (!notes.length) return "";
  return card({ icon: "clock", title: "Send unless you stop it", aside: "from your file's send_after:",
    body: tbl(["Action in automation", "Delay", "Since", "Sent", "Stopped", ""], notes.map((n) => [
      html`<b>${n.action}</b> in ${lnk(n.automation, `#/automations/${n.automation}`)}`,
      n.delay, day(n.since),
      html`<b>${n.sent}</b> <span class="muted">last 30 days</span>`, html`<b>${n.stopped}</b> <span class="muted">by you</span>`,
      html`<div class="tune-btns">${btn("Change delay…", { cls: "sm", data: { sa: "delay", auto: n.automation, action: n.action } })}${btn("Turn off", { cls: "sm", icon: "x", data: { sa: "off", auto: n.automation, action: n.action } })}</div>`,
    ])),
    note: "The policy stays approve. Turning it off, or an undo of a send, removes the send_after entry; drafts then wait for you as before. Each draft sent this way counts toward earned autopilot as an unchanged approval." });
}

/** Preview one change, then write it with the hash as previewed. Resolves true when written. */
async function change(auto, action, body, title, what) {
  let dry;
  try {
    dry = await post(`/automations/${auto}/send-after`, { action, ...body, dry_run: true });
  } catch (e) { toast(`Not changed: ${e.message}`, "bad"); return false; }
  const d = await dialog(title, html`<div>Hangar changes one part of <span class="mono">${dry.file}</span>; nothing else in the file changes:</div>${diff(lines(dry.diff))}<div class="muted">${what}</div>`,
    html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${btn("Change", { kind: "primary", icon: "check", data: { act: "yes" } })}`, { icon: "clock", wide: true });
  if (d?.act !== "yes") return false;
  try {
    await post(`/automations/${auto}/send-after`, { action, ...body, hash: dry.hash });
    return true;
  } catch (e) { toast(`Not changed: ${e.message}`, "bad"); return false; }
}

/** Wire the buttons inside `root`; `redraw` runs after a change was written. */
export function bindSendAfter(root, redraw) {
  root.querySelectorAll("[data-sa]").forEach((b) => {
    b.onclick = async () => {
      const { auto, action, sa } = b.dataset;
      if (sa === "off") {
        if (await change(auto, action, { off: true }, `Turn off send unless you stop it for ${action}?`, `${action} drafts from ${auto} wait for you again, as before. A countdown that is running ends.`)) { toast("Turned off: its drafts wait for you again", "ok"); redraw(); }
        return;
      }
      const pick = await dialog(`How long should ${action} drafts wait?`, html`<div>After you open the draft, or Telegram or Slack shows it with Stop. You see the exact change before it is written.</div>`,
        html`${btn("Cancel", { kind: "quiet", data: { act: "no" } })}${DELAYS.map(([secs, words]) => btn(words, { data: { act: String(secs) } }))}`, { icon: "clock" });
      const secs = Number(pick?.act);
      if (!secs) return;
      if (await change(auto, action, { delay_secs: secs }, `Change the delay to ${DELAYS.find(([s]) => s === secs)?.[1]}?`, "Countdowns already running keep the delay they started with.")) { toast("Delay changed", "ok"); redraw(); }
    };
  });
}

/** Fetch and draw the card into `slot` for the entries `keep` accepts. */
export async function showSendAfter(slot, keep, redraw) {
  if (!slot) return;
  const notes = (await api("/send-afters").catch(() => [])).filter(keep);
  slot.innerHTML = "";
  if (!notes.length) return;
  const wrap = document.createElement("div");
  wrap.innerHTML = v(sendAfterCard(notes));
  slot.append(wrap);
  bindSendAfter(wrap, redraw);
}
