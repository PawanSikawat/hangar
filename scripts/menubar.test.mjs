// Self-test for the menu bar app's console side (#91): `node --test scripts/`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { hotkeyText } from "../crates/server/ui/hotkey.js";

test("a hotkey reads as the menu shows it", () => {
  assert.equal(hotkeyText("ctrl+option+h"), "⌃⌥H");
  assert.equal(hotkeyText("cmd+shift+space"), "⌘⇧Space");
  assert.equal(hotkeyText("cmd+f12"), "⌘F12");
  assert.equal(hotkeyText("off"), "off");
  assert.equal(hotkeyText("alt+h"), "alt+h", "what is not a hotkey is shown as written");
  assert.equal(hotkeyText("ctrl+"), "ctrl+");
});

test("the sign-in link may name a page, and only a known one", async () => {
  const stored = {};
  const replaced = [];
  globalThis.localStorage = { getItem: (k) => stored[k] ?? null, setItem: (k, v) => { stored[k] = v; }, removeItem: (k) => { delete stored[k]; } };
  globalThis.location = { hash: "", pathname: "/", search: "" };
  globalThis.window = globalThis;
  globalThis.history = { replaceState: (_s, _t, url) => replaced.push(url) };
  globalThis.document = { addEventListener() {}, getElementById: () => null };
  globalThis.fetch = async (url) => new Response(JSON.stringify(String(url).endsWith("/session") ? { token: "t".repeat(64), authed: true } : {}), { status: 200, headers: { "content-type": "application/json" } });
  const { signIn } = await import("../crates/server/ui/api.js");
  const code = "ab".repeat(32);
  for (const [hash, to] of [[`#auth=${code}`, "/#/overview"], [`#auth=${code}&to=inbox`, "/#/inbox"], [`#auth=${code}&to=settings`, "/#/settings"], [`#auth=${code}&to=items`, "/#/items"]]) {
    globalThis.location = { hash, pathname: "/", search: "" };
    replaced.length = 0;
    await signIn();
    assert.equal(replaced[0], to, hash);
  }
  // Another page name is not a sign-in link at all: the address is left alone and no code is spent.
  for (const hash of [`#auth=${code}&to=runs`, `#auth=${code}&to=inbox&x=1`, `#auth=${code}&to=`, `#auth=${code}&to=INBOX`]) {
    globalThis.location = { hash, pathname: "/", search: "" };
    replaced.length = 0;
    await signIn();
    assert.equal(replaced.length, 0, hash);
  }
});
