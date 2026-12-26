// The first-run limit note names what holds on the proposed tool (#88 R06-F008): `node --test scripts/`.
import test from "node:test";
import assert from "node:assert/strict";
import { capNote } from "../crates/server/ui/cap-note.js";

test("Claude Code reports spend, so the monthly cap holds", () => {
  assert.match(capNote({ id: "claude", name: "Claude Code" }), /capped at \$5 a month/);
  assert.match(capNote(null), /capped at \$5 a month/);
});

test("Codex and Antigravity name the 15-minute run limit instead, never a dollar cap", () => {
  for (const [id, name] of [["codex", "Codex"], ["antigravity", "Antigravity"]]) {
    const note = capNote({ id, name });
    assert.match(note, new RegExp(`stopped after 15 minutes a run \\(${name} does not report what a run spends, so no monthly cap applies\\)`));
    assert.doesNotMatch(note, /\$5/);
    assert.match(note, /The try is a shadow run: nothing it drafts is saved or sent\.$/);
  }
});
