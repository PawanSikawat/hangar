// Self-test for drawing an item again under an edited pane (ui/rebase.js, #62): `node --test scripts/`.

import test from "node:test";
import assert from "node:assert/strict";
import { mergeEdits, putBack, caret, changedNotice } from "../crates/server/ui/rebase.js";
import { createGuard } from "../crates/server/ui/key-guard.js";

const field = (name, drawn, value = drawn) => ({ name, drawn, value });

test("the owner edits the body while Hangar changes the subject: only the body is put back", () => {
  const before = [field("body", "Looks good.", "Looks good, thanks!"), field("subject", "Re: plan"), field("target", "dev@example.org")];
  const fresh = { body: "Looks good.", subject: "Re: plan (updated)", target: "dev@example.org" };
  const { values, changed } = mergeEdits(before, fresh);
  assert.deepEqual(values, { body: "Looks good, thanks!" }, "the untouched subject takes the new value, never a stale copy");
  assert.deepEqual(changed, ["subject"]);
  assert.equal(
    changedNotice(changed, true),
    "While you were looking, the subject changed. Nothing was decided; your edits are kept: read it again, then decide.",
  );
});

test("a field the owner edited and Hangar also changed keeps the owner's text and says it changed", () => {
  const { values, changed } = mergeEdits([field("subject", "Re: plan", "Re: my plan")], { subject: "Re: other plan" });
  assert.deepEqual(values, { subject: "Re: my plan" });
  assert.deepEqual(changed, ["subject"]);
});

test("nothing typed puts nothing back, and a change outside the fields is still told", () => {
  const { values, changed } = mergeEdits([field("body", "a"), field("subject", "b")], { body: "a", subject: "b" });
  assert.deepEqual([values, changed], [{}, []]);
  assert.match(changedNotice(changed, false), /^While you were looking, it changed\. Nothing was decided: read it again/);
  assert.match(changedNotice(["body", "target"], false), /the text and the target changed/);
});

test("an edit that could not be put back is reported, and its text stays in the notice", () => {
  const gone = new Set(["body"]);
  const { restored, lost } = putBack({ body: "my reply", subject: "Re: mine" }, (name) => !gone.has(name));
  assert.deepEqual(restored, ["subject"]);
  assert.deepEqual(lost, { body: "my reply" });
  const notice = changedNotice(["body"], restored.length > 0, lost);
  assert.match(notice, /no longer waiting for a decision/);
  assert.match(notice, /your edit was not used/);
  assert.ok(notice.includes("“my reply”"), "the typed text is recoverable");
  assert.ok(!notice.includes("your edits are kept"), "never says kept when it was not");
  assert.ok(changedNotice([], false, { body: "x".repeat(1000) }).length < 500, "a long text is cut");
  assert.deepEqual(putBack({}, () => false), { restored: [], lost: {} });
});

test("the caret goes back where it was, within the new length", () => {
  assert.deepEqual(caret({ start: 5, end: 9 }, 20), [5, 9]);
  assert.deepEqual(caret({ start: 50, end: 60 }, 20), [20, 20], "clamped");
  assert.deepEqual(caret({ start: null, end: null }, 7), [7, 7], "no caret: the end");
  assert.equal(caret(null, 7), null);
});

test("decision keys are quiet for a moment after a redraw for a change, then not", () => {
  let t = 1000;
  const g = createGuard(() => t, 3000);
  assert.equal(g.quiet(), false, "not quiet until a change");
  g.arm();
  assert.equal(g.quiet(), true);
  t += 2999;
  assert.equal(g.quiet(), true, "a keystroke right after the redraw decides nothing");
  t += 2;
  assert.equal(g.quiet(), false, "a deliberate press later works");
  g.arm();
  t += 100;
  g.arm();
  t += 2950;
  assert.equal(g.quiet(), true, "a second change extends it");
});
