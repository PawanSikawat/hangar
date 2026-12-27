// A secret typed into a dialog (T03-F006, #88): masked like a password, with its own Show / Hide toggle, so a bot token or
// a webhook address is not on screen for whoever looks over the owner's shoulder. An id (an owner, a chat, a channel) is not
// a secret and stays a plain input. It imports only components.js, so the tests and the mockups share it.
import { html } from "./components.js";

/** A masked field for a secret: a password-style input with autocomplete off and a toggle at its end.
 *  `label` names the input for a screen reader; `shown` draws it revealed, as it looks after Show was pressed. The toggle's
 *  own name says what it does to which field ("Show Bot token"), since a dialog can hold two (#88 review): no
 *  `aria-pressed` beside a label that already changes, which a screen reader would read as "Hide, pressed". */
export function secret(value = "", { name = "", ph = "", label = "", shown = false } = {}) {
  const what = label || name;
  const verb = shown ? "Hide" : "Show";
  return html`<div class="input mono secret"><input type="${shown ? "text" : "password"}" name="${name}" placeholder="${ph}" value="${value}" autocomplete="off" spellcheck="false" aria-label="${what}"><button type="button" class="secret-toggle" aria-label="${verb} ${what}">${verb}</button></div>`;
}

/** Press of a Show / Hide button: flip its input between masked and plain, and say which it is now. */
export function toggleSecret(button) {
  const input = button.parentElement?.querySelector("input");
  if (!input) return;
  const reveal = input.type === "password";
  input.type = reveal ? "text" : "password";
  const verb = reveal ? "Hide" : "Show";
  button.textContent = verb;
  button.setAttribute("aria-label", `${verb} ${input.getAttribute?.("aria-label") || input.name || ""}`.trim());
}

/** One listener for every secret field, whenever it was drawn. */
export function installSecretToggle(doc = document) {
  doc.addEventListener("click", (e) => {
    const b = e.target.closest?.(".secret-toggle");
    if (b) toggleSecret(b);
  });
}
