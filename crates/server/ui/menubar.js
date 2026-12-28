// The Settings card for the macOS menu bar app (#91): whether it is installed, which version, when it last asked for its
// numbers, and the capture hotkey. Shown only on a Mac (`info.supported`).

import { put } from "./api.js";
import { html, card, kv, grid, btn, code, input, alert } from "./components.js";
import { toast } from "./page.js";
import { fmtAge } from "./utils.js";

const SYMBOLS = { ctrl: "⌃", option: "⌥", shift: "⇧", cmd: "⌘" };

/** `ctrl+option+h` as the menu shows it: `⌃⌥H`. Anything else is shown as written. */
export function hotkeyText(spec) {
  const parts = String(spec).split("+");
  if (parts.length < 2 || !parts.slice(0, -1).every((p) => SYMBOLS[p])) return String(spec);
  const key = parts[parts.length - 1];
  return parts.slice(0, -1).map((p) => SYMBOLS[p]).join("") + (key === "space" ? "Space" : key.toUpperCase());
}

/** The card, or nothing off a Mac. */
export function menubarCard(info, os) {
  if (os !== "macos" || !info.supported) return "";
  const hot = info.hotkey === "off" || info.hotkey_problem ? "a hotkey" : hotkeyText(info.hotkey);
  if (!info.installed) {
    const other = info.other_app
      ? html`<div>${alert("Another app is in the way.", html`<span class="mono">~/Applications/Hangar.app</span> is not Hangar's (it says it is <span class="mono">${info.other_app}</span>), so <span class="mono">hangar app install</span> will not replace it. Move it away first.`, "warn")}</div>`
      : "";
    return card({ icon: "terminal", title: "Menu bar app", id: "menubar-card", aside: "not installed",
      body: html`<div class="pad stack">${other}
        <div>A small app in the menu bar. It shows how many drafts wait for you, opens the Inbox, pauses everything, and saves a note from anywhere with ${hot}. It shows no text from your drafts and decides nothing.</div>
        ${code("hangar app install", { lang: "text" })}
        <div class="muted">Needs macOS 13 or later and Apple’s Command Line Tools: it is built on this Mac. If they are missing, the command says: <span class="mono">xcode-select --install</span>, then run it again.</div></div>`,
      note: "Hangar never installs it on its own." });
  }
  const off = info.hotkey === "off";
  const warn = info.outdated
    ? alert("The app is older than Hangar.", html`It is ${info.version} and Hangar is ${info.hangar_version}. It still works, but run <span class="mono">hangar app install</span> again to update it.`, "warn")
    : "";
  const seen = info.last_seen ? html`${fmtAge(info.last_seen)} ago` : "not yet";
  return card({ icon: "terminal", title: "Menu bar app", id: "menubar-card", aside: info.outdated ? "older than Hangar" : "installed",
    body: html`<div class="pad stack">${warn}
      ${grid(3, [kv("Version", info.version, info.outdated ? `Hangar is ${info.hangar_version}` : "same as Hangar"), kv("Last seen", seen, info.last_seen ? "connected" : "since Hangar started"), kv("Capture hotkey", off ? "off" : hotkeyText(info.hotkey), off ? "turned off" : info.hotkey)])}
      <div class="field"><label>Capture hotkey</label><div class="row-actions">${input(info.hotkey, { mono: true, name: "hotkey" })}${btn("Save", { kind: "primary", icon: "check", data: { hotkey: "1" } })}</div>
        <span class="help${info.hotkey_problem ? " bad" : ""}" data-hotkey-help>${info.hotkey_problem || html`Hold ⌘, ⌃ or ⌥, then a letter, a digit, space or F1 to F20. Type <span class="mono">off</span> to turn it off. The app picks the change up within 15 seconds.`}</span></div>
    </div>`,
    note: html`Start Hangar at login is in the app’s own menu: macOS keeps that setting. Remove the app with <span class="mono">hangar app remove</span>.` });
}

/** Save the hotkey; `redraw` draws the page again from what the server says. */
export function wireMenubar(root, redraw) {
  const save = root.querySelector("[data-hotkey]");
  if (!save) return;
  save.onclick = async () => {
    const value = root.querySelector('input[name="hotkey"]').value.trim();
    try {
      await put("/app/hotkey", { hotkey: value });
      toast("Hotkey saved. The app picks it up within 15 seconds.", "ok");
      redraw();
    } catch (e) {
      const help = root.querySelector("[data-hotkey-help]");
      help.textContent = e.message;
      help.classList.add("bad");
    }
  };
}
