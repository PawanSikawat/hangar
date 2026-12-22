// The desktop notification target's words (#51): the platform decides what is shown, never what is stored.
import test from "node:test";
import assert from "node:assert/strict";
import { desktopWords, sentWord } from "../crates/server/ui/desktop.js";

test("macOS says This Mac, every other platform says This computer", () => {
  const mac = desktopWords("macos");
  assert.deepEqual([mac.name, mac.lower, mac.card, mac.sent], ["This Mac", "this Mac", "macOS notifications", "macOS"]);
  for (const os of ["linux", "windows", undefined]) {
    const w = desktopWords(os);
    assert.deepEqual([w.name, w.lower, w.card, w.sent], ["This computer", "this computer", "Desktop notifications", "desktop"]);
  }
});

test("history entries keep their suffix and only the stored macos key changes word", () => {
  const w = desktopWords("linux");
  assert.equal(sentWord("macos", w), "desktop");
  assert.equal(sentWord("macos (summary)", w), "desktop (summary)");
  assert.equal(sentWord("slack", w), "slack");
  assert.equal(sentWord("macosx", w), "macosx");
  assert.equal(sentWord("macos (quiet)", desktopWords("macos")), "macOS (quiet)");
});
