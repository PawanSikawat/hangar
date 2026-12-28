// A draft for a page action (#90): what the Inbox offers and says: `node --test scripts/`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { isPage, sendLabel, status, bodyCard, whereCard, actionCard, whereLine } from "../crates/server/ui/pagedraft.js";
import { v } from "../crates/server/ui/components.js";

const page = (over = {}) => ({ mode: "replace", provider: "notion", page: "p", own: false, title: "Release plan", checking: false, unchecked: null, approvable: true,
  no_undo_on_publish: false, as_draft: false, diff: null, appended: null, new_text: "new", current_text: "old", read_at: "2026-12-28T14:05:00Z", written: null, undo: null, ...over });
const draft = (p = {}, over = {}) => ({ action_kind: "page", status: "pending", subject: "Release plan", body: "new", outcome: null, changed: [], undo_secs: 60, page: page(p), ...over });
const text = (x) => v(x).replace(/<[^>]+>/g, " ").replace(/\s+/g, " ");

test("only a draft with page details is a page draft", () => {
  assert.equal(isPage(draft()), true);
  assert.equal(isPage({ action_kind: "agent", page: page() }), false);
  assert.equal(isPage({ action_kind: "page" }), false);
});

test("the button says what will happen, and is off when there is nothing to approve", () => {
  assert.deepEqual(sendLabel(draft({ mode: "create" })), { text: "Create page" });
  assert.equal(sendLabel(draft({ mode: "replace" })).text, "Replace page");
  assert.equal(sendLabel(draft({ mode: "append" })).text, "Add to page");
  assert.equal(sendLabel(draft({ mode: "create", provider: "confluence" })).text, "Publish");
  assert.equal(sendLabel(draft({ mode: "create", provider: "confluence", as_draft: true })).text, "Create draft in Confluence");
  assert.deepEqual(sendLabel(draft({ checking: true })), { text: "Checking…", disabled: true });
  const unread = sendLabel(draft({ approvable: false, unchecked: "503" }));
  assert.equal(unread.disabled, true);
  assert.match(unread.title, /no diff to approve/);
});

test("a change shows its diff with the tabs, an append the end of the page, a new page its whole text", () => {
  const diff = { added: 1, removed: 1, replaced_whole: false, sections: [{ heading: "Plan", added: 1, removed: 1, folded: 2, lines: [{ kind: "removed", text: "old line" }, { kind: "added", text: "new line" }] }] };
  const out = text(bodyCard(draft({ diff })));
  assert.match(out, /Changes to the page/);
  assert.match(out, /\+1 −1 lines/);
  assert.match(out, /old line/);
  assert.match(out, /Whole new page/);
  assert.match(out, /Page as it is now/);
  const now = text(bodyCard(draft({ diff }), "now"));
  assert.match(now, /old/);
  assert.match(text(bodyCard(draft({ mode: "append", appended: { context: ["last"], added: ["added"] } }))), /Added to the end.*last.*added/);
  const created = text(bodyCard(draft({ mode: "create" }, { body: "## Hello", subject: "Notes" })));
  assert.match(created, /New page.*Notes/);
  assert.match(text(bodyCard(draft({ diff: { ...diff, replaced_whole: true } }))), /replaced whole/);
  assert.match(text(bodyCard(draft({ current_text: null }))), /new/, "a draft whose page text is gone still shows its text");
});

test("each state of a page draft says what happened, and offers Undo only while it can", () => {
  const left = () => 42;
  assert.match(text(status(draft({ unchecked: "503", approvable: false }), left)), /The page could not be read/);
  assert.match(text(status(draft({ mode: "create", unchecked: "503" }), left)), /parent could not be read/);
  assert.match(text(status(draft({}, { outcome: "The page changed since Hangar read it: look at the new diff. Nothing was written." }), left)), /changed since Hangar read it/);
  assert.match(text(status(draft({}, { status: "sending" }), left)), /Sending in 42 s/);
  assert.match(text(status(draft({}, { status: "failed", nothing_sent: true, outcome: "Nothing was written." }), left)), /nothing was written/);
  assert.match(text(status(draft({}, { status: "failed", nothing_sent: false, outcome: "Check the page." }), left)), /may or may not have happened/);
  const sent = { status: "sent", outcome: "Created it." };
  const written = { page_id: "p", at: "2026-12-28T14:05:00Z", url: "https://wiki.example.org/p" };
  assert.match(text(status(draft({ written, undo: { available: true, done: false, until: "2027-01-04T00:00:00Z" } }, sent), left)), /Undo is available until/);
  assert.match(v(status(draft({ written, undo: { available: true, done: false, until: "2027-01-04T00:00:00Z" } }, sent), left)), /data-pageundo/);
  assert.match(text(status(draft({ written, undo: { available: false, done: true, until: "x" } }, sent), left)), /Undone/);
  assert.match(text(status(draft({ written, undo: { available: false, done: false, until: "x", reason: "the connector has no way to delete a page" } }, sent), left)), /Undo is not available. The connector has no way/);
  assert.match(text(status(draft({ written }, { ...sent, changed: [{ approved: "a", sent: "b" }] }), left)), /changed the text/);
  assert.match(text(status(draft({ written }, sent), left)), /Open page/);
});

test("where it goes names the place Hangar read, and says no Undo for a publish", () => {
  assert.match(text(whereCard(draft({}))), /Release plan.*read at/);
  assert.match(text(whereCard(draft({ checking: true }))), /Checking the page/);
  assert.match(text(whereCard(draft({ unchecked: "x", approvable: false }))), /Could not read the page.*no diff to approve/);
  assert.match(text(whereCard(draft({ mode: "create", unchecked: "x" }))), /not checked, so an automatic write would wait/);
  assert.match(text(whereCard(draft({ mode: "create", provider: "confluence" }))), /current: published at once.*no Undo/);
  assert.match(text(whereCard(draft({ mode: "create", provider: "confluence", as_draft: true }))), /draft: you publish it/);
  assert.match(text(whereLine(draft({ mode: "create", title: "Team notes" }))), /a new page under Team notes/);
  assert.match(text(whereLine(draft({ mode: "append" }))), /adds to “Release plan”/);
});

test("the Actions page shows a page action's tools, its pages and the grants that would skip the draft", () => {
  const a = { name: "Notes", contract: ["new pages only directly under p"], page: { provider: "notion", site: null, space: null, workspace: null, publish: "current", problem: null,
    tools: [{ name: "mcp__w__read", used_for: "reads the page first" }], made: [{ title: "Week", url: "https://x.example/p", at: "2026-12-21T00:00:00Z", undo: "Undo until 28 Dec" }, { title: "Old", url: null, at: "2026-12-01T00:00:00Z", undo: "no Undo: published" }], wide_grants: ["digest"] } };
  const out = text(actionCard(a));
  assert.match(out, /Notes.*a page action · Notion/);
  assert.match(out, /mcp__w__read.*found/);
  assert.match(out, /Week.*Undo until 28 Dec/);
  assert.match(out, /digest can write pages without a draft/);
  assert.match(text(actionCard({ ...a, page: { ...a.page, tools: [], made: [], wide_grants: [], problem: "this Hangar cannot keep pages in notion yet" } })), /cannot write pages now.*cannot keep pages in notion yet.*None yet/);
  assert.match(text(actionCard({ ...a, page: { ...a.page, provider: "confluence", site: "x.atlassian.net", space: "1" } })), /x.atlassian.net.*space 1/);
});
