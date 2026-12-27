// A secret typed into a dialog is masked, with its own Show / Hide toggle (T03-F006, #88): `node --test scripts/`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { secret, toggleSecret, installSecretToggle } from "../crates/server/ui/secret.js";
import { v } from "../crates/server/ui/components.js";

test("a secret field is a password input with autocomplete off and a Show button", () => {
  const out = v(secret("", { name: "bot_token", ph: "xoxb-…", label: "Bot token" }));
  assert.match(out, /<input type="password" name="bot_token" placeholder="xoxb-…"/);
  assert.match(out, /autocomplete="off"/);
  assert.match(out, /spellcheck="false"/);
  assert.match(out, /aria-label="Bot token"/);
  assert.match(out, /<button type="button" class="secret-toggle" aria-label="Show Bot token">Show<\/button>/);
  assert.ok(!out.includes("aria-pressed"), "a label that changes, not a pressed state beside it");
});

test("a stored value is escaped, and the field can be drawn revealed", () => {
  const out = v(secret('x"><script>', { name: "url", shown: true }));
  assert.ok(!out.includes("<script>"), out);
  assert.match(out, /<input type="text"/);
  assert.match(out, /aria-label="Hide url">Hide<\/button>/);
});

/** The two elements the toggle touches, as far as it touches them. */
function field() {
  const attrs = {};
  const input = { type: "password", getAttribute: (k) => (k === "aria-label" ? "Bot token" : null) };
  const button = { textContent: "Show", setAttribute: (k, val) => { attrs[k] = val; }, parentElement: { querySelector: (sel) => (sel === "input" ? input : null) } };
  return { input, button, attrs };
}

test("Show reveals the input and says Hide; Hide masks it again", () => {
  const { input, button, attrs } = field();
  toggleSecret(button);
  assert.deepEqual([input.type, button.textContent, attrs["aria-label"]], ["text", "Hide", "Hide Bot token"]);
  toggleSecret(button);
  assert.deepEqual([input.type, button.textContent, attrs["aria-label"]], ["password", "Show", "Show Bot token"]);
  assert.equal(attrs["aria-pressed"], undefined);
});

test("one listener serves every toggle, and a click elsewhere does nothing", () => {
  const { input, button } = field();
  let on;
  installSecretToggle({ addEventListener: (_, fn) => { on = fn; } });
  on({ target: { closest: () => null } });
  assert.equal(input.type, "password");
  on({ target: { closest: (sel) => (sel === ".secret-toggle" ? button : null) } });
  assert.equal(input.type, "text");
});
