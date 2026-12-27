// A waiting draft whose action is now Never (#88): the Inbox says so and offers no Approve: `node --test scripts/`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { NEVER_TIP, isNever, neverActions, neverNote, neverPolicy, neverTag } from "../crates/server/ui/never.js";
import { v } from "../crates/server/ui/components.js";

const draft = (over = {}) => ({ status: "pending", never: true, action_kind: "agent", action_name: "Reply by email", action: "reply", automation_id: "list-reply", via: "Gmail", can_send: true, can_draft: true, ...over });

test("only a pending draft with the server's never flag is marked", () => {
  assert.equal(isNever(draft()), true);
  assert.equal(isNever(draft({ never: false })), false);
  assert.equal(isNever(draft({ never: undefined })), false, "an older server says nothing");
  assert.equal(isNever(draft({ status: "sent" })), false, "a decided draft has nothing to approve");
  assert.equal(v(neverTag(draft({ status: "rejected" }))), "");
  assert.match(v(neverTag(draft())), /action now never/);
});

test("Approve and Create draft are drawn unavailable with the reason; Reject stays live", () => {
  const out = v(neverActions(draft()));
  assert.match(out, /data-reject="1"/);
  const buttons = out.match(/<button[^>]*>.*?<\/button>/g);
  assert.equal(buttons.length, 3, "Reject, Create draft, Send");
  const [reject, create, send] = buttons;
  assert.ok(!/disabled/.test(reject), reject);
  for (const b of [create, send]) {
    assert.match(b, /disabled/);
    assert.ok(b.includes(`title="${NEVER_TIP}"`), b);
    assert.ok(!/data-approve|data-mkdraft/.test(b), "nothing in it can be clicked into an approval");
  }
  assert.match(create, /Create draft in Gmail/);
  assert.match(send, />.*Send/);
});

test("each kind of draft keeps its own button, unavailable", () => {
  const manual = v(neverActions(draft({ action_kind: "manual" })));
  assert.match(manual, /Copy &amp; approve/);
  const [, copy] = manual.match(/<button[^>]*>.*?<\/button>/g);
  assert.match(copy, /Copy &amp; approve/);
  assert.match(copy, /disabled/);
  assert.ok(!/data-approve/.test(manual));
  const draftOnly = v(neverActions(draft({ can_send: false })));
  assert.equal((draftOnly.match(/Create draft in Gmail/g) || []).length, 1, "one button, not two");
  assert.ok(!/Send/.test(draftOnly));
  const command = v(neverActions(draft({ action_kind: "command" })));
  assert.match(command, /Send/);
  assert.ok(!/Create draft/.test(command));
});

test("the note and the policy say what changed", () => {
  const note = v(neverNote(draft()));
  assert.match(note, /Its action is now set to Never: approving it will be refused\./);
  assert.match(note, /Reply by email was changed to Never after list-reply proposed this draft\./);
  assert.match(note, /href="#\/actions"/);
  assert.match(note, /discard it with Reject/);
  assert.match(v(neverPolicy()), /never <span class="warn">· changed since this draft was proposed<\/span>/);
});
