// Words that depend on the OS the server reports (T13-F009, #88): `node --test scripts/`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { findKey, installHint, isMac, loadOs, saveKey, withFindKey } from "../crates/server/ui/oswords.js";

test("macOS and an unknown system keep the Mac's words; every other system gets the Linux ones", () => {
  assert.deepEqual([isMac("macos"), isMac(undefined), isMac("linux"), isMac("windows")], [true, true, false, false]);
  for (const os of ["macos", undefined]) assert.deepEqual([findKey(os), saveKey(os)], ["⌘K", "⌘↵"]);
  for (const os of ["linux", "freebsd"]) assert.deepEqual([findKey(os), saveKey(os)], ["Ctrl K", "Ctrl ↵"]);
});

test("the install line for Codex is Homebrew on a Mac and npm elsewhere; the other tools do not change", () => {
  assert.equal(installHint("macos", "codex"), "brew install codex");
  assert.equal(installHint("linux", "codex"), "npm install -g @openai/codex");
  for (const os of ["macos", "linux"]) {
    assert.equal(installHint(os, "claude"), "npm install -g @anthropic-ai/claude-code");
    assert.match(installHint(os, "antigravity"), /^curl -fsSL https:\/\/antigravity\.google\/install\.sh \| sh$/);
    assert.ok(!/brew/.test(installHint(os, "claude") + installHint(os, "antigravity")));
  }
  assert.equal(installHint("linux", "other"), "install other with your package manager");
});

test("a measure the server words with ⌘K is written the way the system writes it", () => {
  const label = "Time to find with Go to… (⌘K)";
  assert.equal(withFindKey(label, "macos"), label);
  assert.equal(withFindKey(label, "linux"), "Time to find with Go to… (Ctrl K)");
  assert.equal(withFindKey("no key here", "linux"), "no key here");
});

test("the server's os is asked once; an answer without it is asked again", async () => {
  let asked = 0;
  const none = async () => { asked++; return { version: "1" }; };
  assert.equal(await loadOs(none), undefined);
  assert.equal(await loadOs(none), undefined);
  assert.equal(asked, 2, "signed out: nothing kept");
  assert.equal(await loadOs(async () => { asked++; return { os: "linux" }; }), "linux");
  assert.equal(await loadOs(async () => { throw new Error("must not ask again"); }), "linux", "kept");
  assert.equal(asked, 3);
});
