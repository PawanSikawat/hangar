// Self-test for drawing an item again under an edited pane (ui/rebase.js, #62): `node --test scripts/`.

import test from "node:test";
import assert from "node:assert/strict";
import { mergeEdits, changedNotice } from "../crates/server/ui/rebase.js";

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
