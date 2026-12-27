// Paths only one run named: shown apart from what can be granted, never with an Add button (#88): `node --test scripts/`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { ONCE_NOTE, hasOnce, onceList, onceSwitch } from "../crates/server/ui/reads-once.js";
import { v } from "../crates/server/ui/components.js";

const once = [{ path: "~/Downloads/call-notes.md", folder: false, runs: 1 }, { path: "~/scratch/exports", folder: true, runs: 1 }];

test("an automation's paths are listed apart, muted, with file or folder and no per-row label", () => {
  const out = v(onceList(once));
  assert.match(out, /^<div class="rd-once"><div class="muted">Named in one run only<\/div>/);
  assert.match(out, /<span class="mono">~\/Downloads\/call-notes\.md<\/span> <span class="muted">file<\/span>/);
  assert.match(out, /<span class="mono">~\/scratch\/exports<\/span> <span class="muted">folder<\/span>/);
  assert.equal((out.match(/Named in one run only/g) || []).length, 1, "the label is not repeated on each row");
  assert.ok(!/button|data-read-grants|Add/.test(out), "it cannot be granted from here");
});

test("a path is escaped", () => {
  assert.ok(!v(onceList([{ path: "<img src=x>", folder: false }])).includes("<img"));
});

test("the report says whether any automation has such a path", () => {
  assert.equal(hasOnce([{ named_once: [] }, {}]), false);
  assert.equal(hasOnce([{ named_once: [] }, { named_once: once }]), true);
});

test("the switch dialog lists them apart, per automation, with the reason", () => {
  assert.equal(onceSwitch([]), "");
  assert.equal(onceSwitch(undefined), "");
  const out = v(onceSwitch([{ id: "issue-triage", named_once: [once[0]] }, { id: "pr-digest", named_once: once }]));
  assert.match(out, /Also named in one run only, not counted above:/);
  assert.match(out, /<b>issue-triage<\/b>: <span class="mono">~\/Downloads\/call-notes\.md<\/span>/);
  assert.match(out, /<b>pr-digest<\/b>: <span class="mono">~\/Downloads\/call-notes\.md<\/span>, <span class="mono">~\/scratch\/exports<\/span>/);
  assert.ok(out.includes("may have been steered by text it read"));
  assert.ok(ONCE_NOTE.includes("so Hangar does not offer them as grants"));
});
