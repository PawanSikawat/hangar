// A draft for a page action (#90): what the Inbox offers and says: `node --test scripts/`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { isPage, sendLabel, sendOff, status, bodyCard, whereCard, actionCard, whereLine, goesTo, batchBody, bind } from "../crates/server/ui/pagedraft.js";
import { v } from "../crates/server/ui/components.js";

const page = (over = {}) => ({ mode: "replace", provider: "notion", page: "p", own: false, title: "Release plan", checking: false, unchecked: null, approvable: true,
  no_undo_on_publish: false, as_draft: false, diff: null, appended: null, new_text: "new", current_text: "old", read_at: "2026-12-28T14:05:00Z", written: null, undo: null, undo_days: 7, ...over });
const draft = (p = {}, over = {}) => ({ action_kind: "page", status: "pending", subject: "Release plan", body: "new", outcome: null, changed: [], undo_secs: 60, page: page(p), ...over });
const text = (x) => v(x).replace(/<[^>]+>/g, " ").replace(/\s+/g, " ");
const HOSTILE = '<img src=x onerror="alert(1)">';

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

test("the a key is off exactly when the Send button is: a page that was not read, or is being read, is not approved by a key", () => {
  assert.equal(sendOff(draft()), false);
  assert.equal(sendOff(draft({ approvable: false, unchecked: "503" })), true);
  assert.equal(sendOff(draft({ checking: true })), true);
  assert.equal(sendOff({ action_kind: "agent" }), false, "another kind of draft is not this module's to judge");
});

test("a change shows its diff with the tabs, an append the end of the page, a new page its whole text", () => {
  const diff = { added: 1, removed: 1, replaced_whole: false, sections: [{ heading: "Plan", added: 1, removed: 1, folded: 2, lines: [{ kind: "removed", text: "old line" }, { kind: "added", text: "new line" }] }] };
  const out = text(bodyCard(draft({ diff })));
  assert.match(out, /Changes to the page \+1 −1 lines/);
  assert.match(out, /Plan .* old line .* new line .* 2 more unchanged/);
  for (const tab of ["Changes", "Whole new page", "Page as it is now"]) assert.ok(out.includes(tab), tab);
  assert.match(text(bodyCard(draft({ diff }), "now")), /\bold\b/);
  assert.match(text(bodyCard(draft({ diff }), "whole")), /\bnew\b/);
  assert.match(text(bodyCard(draft({ mode: "append", appended: { context: ["last"], added: ["added"] } }))), /Added to the end .*end of the page last \+ added/);
  const created = text(bodyCard(draft({ mode: "create" }, { body: "## Hello", subject: "Notes" })));
  assert.match(created, /New page .*Title Notes .*Hello/);
  assert.match(text(bodyCard(draft({ diff: { ...diff, replaced_whole: true } }))), /replaced whole .*Too long to compare line by line/);
  assert.match(text(bodyCard(draft({ current_text: null }))), /\bnew\b/, "a draft whose page text is gone still shows its text");
  assert.match(text(bodyCard(draft({ diff }))), /only what Hangar can read as text/, "the claim is not that the diff is exact");
});

test("a new page can be read raw, as it will be sent", () => {
  const d = draft({ mode: "create" }, { body: "## Hello **world**", subject: "Notes" });
  assert.match(v(bodyCard(d)), /data-pageraw="1"/);
  const rawView = v(bodyCard(d, "changes", true));
  assert.match(rawView, /<pre[^>]*>## Hello \*\*world\*\*<\/pre>/);
  assert.match(rawView, /data-pageraw="0"/);
  assert.ok(!/<strong>/.test(rawView), "raw is not rendered");
});

test("nothing a run or a page says is drawn as markup: diff lines, title, subject, outcome, reason, read-back and tools are escaped", () => {
  const diff = { added: 1, removed: 1, replaced_whole: false, sections: [{ heading: HOSTILE, added: 1, removed: 1, folded: 0, lines: [{ kind: "removed", text: HOSTILE }, { kind: "added", text: HOSTILE }] }] };
  const parts = [
    bodyCard(draft({ diff, title: HOSTILE, current_text: HOSTILE, new_text: HOSTILE })),
    bodyCard(draft({ diff, current_text: HOSTILE }), "now"),
    bodyCard(draft({ mode: "append", appended: { context: [HOSTILE], added: [HOSTILE] } })),
    bodyCard(draft({ mode: "create" }, { subject: HOSTILE, body: `${HOSTILE}\n\n${HOSTILE}` })),
    bodyCard(draft({ mode: "create" }, { subject: HOSTILE, body: HOSTILE }), "changes", true),
    whereCard(draft({ title: HOSTILE, unchecked: HOSTILE, approvable: false })),
    ...status(draft({ written: { page_id: "p", at: "2026-12-28T14:05:00Z", url: "https://wiki.example.org/p" }, undo: { available: false, done: false, until: "2027-01-04T00:00:00Z", reason: HOSTILE } }, { status: "sent", outcome: HOSTILE, changed: [{ approved: HOSTILE, sent: HOSTILE }] }), () => 1),
    ...status(draft({ unchecked: HOSTILE }), () => 1),
    ...status(draft({}, { status: "failed", outcome: HOSTILE, nothing_sent: true }), () => 1),
    whereLine(draft({ title: HOSTILE })),
    goesTo(draft({ title: HOSTILE })),
    batchBody(draft({ mode: "create" }, { subject: HOSTILE, body: HOSTILE })),
    actionCard({ name: HOSTILE, contract: [HOSTILE], page: { provider: "notion", problem: HOSTILE, workspace: HOSTILE, publish: "current", tools: [{ name: HOSTILE, used_for: HOSTILE }], limits: [HOSTILE], made: [{ title: HOSTILE, url: null, at: "2026-12-21T00:00:00Z", undo: HOSTILE }], wide_grants: [HOSTILE] } }),
  ];
  for (const [i, part] of parts.entries()) {
    const out = v(part);
    assert.ok(!/<img/i.test(out), `part ${i} drew a tag: ${out.slice(0, 300)}`);
  }
  assert.match(v(parts[0]), /&lt;img src=x onerror=/);
});

test("each state of a page draft says what happened, and offers Undo only while it can", () => {
  const left = () => 42;
  assert.match(text(status(draft({ unchecked: "503", approvable: false }), left)), /The page could not be read\. Hangar will not ask you to approve a change it cannot show you\. Send is off/);
  assert.match(v(status(draft({ unchecked: "503", approvable: false }), left)), /data-pagecheck/);
  assert.match(text(status(draft({ mode: "create", unchecked: "503" }), left)), /The parent could not be read, so it was not checked/);
  assert.match(text(status(draft({}, { outcome: "The page changed since Hangar read it: look at the new diff. Nothing was written." }), left)), /The page changed since Hangar read it\. Nothing was written, and your earlier approval no longer counts/);
  assert.match(text(status(draft({}, { outcome: "Waiting for you: a change to a page that exists is always decided by you, on its diff, whatever the policy says." }), left)), /This waits for you, whatever its policy says\. A change to a page that exists is always decided by you/);
  assert.match(text(status(draft({ mode: "create" }, { outcome: "Waiting for you: this page would be published and the connector cannot take it back, so it is always decided by you." }), left)), /This waits for you, whatever its policy says\. This page would be published/);
  assert.match(text(status(draft({}, { status: "sending" }), left)), /Sending in 42 s/);
  assert.match(text(status(draft({}, { status: "failed", nothing_sent: true, outcome: "Nothing was written." }), left)), /The write failed, and nothing was written/);
  assert.match(text(status(draft({}, { status: "failed", nothing_sent: false, outcome: "Check the page." }), left)), /The write may or may not have happened/);
  const sent = { status: "sent", outcome: "Created it." };
  const written = { page_id: "p", at: "2026-12-28T14:05:00Z", url: "https://wiki.example.org/p" };
  const available = { available: true, done: false, until: "2027-01-04T00:00:00Z" };
  assert.match(text(status(draft({ written, undo: available }, sent), left)), /Sent through Notion\. Created it\. Open page .*Undo is available until/);
  assert.match(v(status(draft({ written, undo: available }, sent), left)), /data-pageundo/);
  const undone = text(status(draft({ written, undo: { available: false, done: true, until: "x" } }, sent), left));
  assert.match(undone, /^ ?Undone\./);
  assert.ok(!/Sent through/.test(undone), "an undone write is not also drawn as sent");
  const noUndo = text(status(draft({ written, undo: { available: false, done: false, until: "x", reason: "the connector has no way to delete a page" } }, sent), left));
  assert.match(noUndo, /Undo is not available\. The connector has no way to delete a page\./);
  assert.match(text(status(draft({ written }, { ...sent, changed: [{ approved: "a", sent: "b" }] }), left)), /Sent, but Notion changed the text\..*− a.*\+ b/);
  assert.match(text(status(draft({ written }, sent), left)), /Sent through Notion\. Created it\. Open page/);
});

test("a draft the owner closed by hand is not drawn as a write", () => {
  const out = text(status(draft({}, { status: "sent", outcome: "Sent by hand." }), () => 1));
  assert.match(out, /You made the change yourself\. Hangar wrote nothing to Notion/);
  assert.ok(!/Sent through/.test(out));
});

test("where it goes names the place Hangar read, and says no Undo for a publish", () => {
  assert.match(text(whereCard(draft({}))), /“Release plan” read at /);
  assert.match(text(whereCard(draft({}))), /7 days, while the page is as Hangar left it/);
  assert.match(text(whereCard(draft({ undo_days: 3 }))), /3 days, while the page/);
  assert.match(text(whereCard(draft({ checking: true }))), /Checking the page/);
  assert.match(text(whereCard(draft({ unchecked: "x", approvable: false }))), /Could not read the page .*no diff to approve, so Send is off/);
  assert.match(text(whereCard(draft({ mode: "create", unchecked: "x" }))), /not checked, so an automatic write would wait for you/);
  assert.match(text(whereCard(draft({ mode: "create", provider: "confluence" }))), /current: published at once .*no Undo through the connector/);
  assert.match(text(whereCard(draft({ mode: "create", provider: "confluence", as_draft: true }))), /draft: you publish it/);
  assert.match(text(whereLine(draft({ mode: "create", title: "Team notes" }))), /a new page under Team notes/);
  assert.match(text(whereLine(draft({ mode: "append" }))), /adds to “Release plan”/);
});

test("a batched page draft shows the place Hangar read and the page as it will be written, not an id and raw text", () => {
  assert.equal(goesTo(draft({ mode: "create", title: "Team notes" })), "a new page under “Team notes” in Notion");
  assert.equal(goesTo(draft({ mode: "append" })), "the end of “Release plan” in Notion");
  assert.equal(goesTo(draft({ title: null, page: "1f2e" })), "the text of 1f2e in Notion");
  const out = v(batchBody(draft({ mode: "create" }, { subject: "Notes", body: "## Hello" })));
  assert.match(out, /<b>Notes<\/b>/);
  assert.match(out, /<h2>Hello<\/h2>/);
});

test("the tabs, Raw and Check again and Undo are wired to what they say", () => {
  const diff = { added: 0, removed: 0, replaced_whole: false, sections: [] };
  const listeners = {};
  const host = { innerHTML: "", addEventListener: (type, fn) => { listeners[type] = fn; } };
  const calls = [];
  const button = (name) => ({ addEventListener: (type, fn) => calls.push([name, type, fn]) });
  const root = { querySelector: (sel) => (sel === "#page-body" ? host : sel === "[data-pagecheck]" ? button("check") : sel === "[data-pageundo]" ? button("undo") : null) };
  let checked = 0, undone = 0;
  bind(root, draft({ diff }), { check: () => { checked += 1; }, undo: () => { undone += 1; } });
  const click = (target) => listeners.click({ target: { closest: (s) => (target[s] ? { dataset: target[s] } : null) } });
  click({ "[data-tab]": { tab: "now" } });
  assert.match(host.innerHTML, /\bold\b/, "the page as it is now");
  click({ "[data-tab]": { tab: "whole" } });
  assert.match(host.innerHTML, /\bnew\b/, "the whole new page");
  assert.deepEqual(calls.map(([n, t]) => `${n}:${t}`), ["check:click", "undo:click"]);
  for (const [, , fn] of calls) fn();
  assert.deepEqual([checked, undone], [1, 1]);
  const created = draft({ mode: "create" }, { body: "## Hi", subject: "N" });
  bind(root, created, { check() {}, undo() {} });
  click({ "[data-pageraw]": { pageraw: "1" } });
  assert.match(host.innerHTML, /<pre/);
  click({ "[data-pageraw]": { pageraw: "0" } });
  assert.match(host.innerHTML, /<h2>Hi<\/h2>/);
  // A draft with no kept page text has no tabs to switch.
  host.innerHTML = "same";
  bind(root, draft({ current_text: null }), { check() {}, undo() {} });
  click({ "[data-tab]": { tab: "now" } });
  assert.equal(host.innerHTML, "same");
});

test("the Actions page shows a page action's tools, its pages and the grants that would skip the draft", () => {
  const a = { name: "Notes", contract: ["new pages only directly under p"], page: { provider: "notion", site: null, space: null, workspace: null, publish: "current", problem: null, undo_days: 7, limits: ["at most 20000 characters", "links only to github.com"],
    tools: [{ name: "mcp__w__read", used_for: "reads the page first" }, { name: "mcp__w__undo", used_for: "Undo" }], made: [{ title: "Week", url: "https://x.example/p", at: "2026-12-21T00:00:00Z", undo: "Undo until 28 Dec" }, { title: "Old", url: null, at: "2026-12-01T00:00:00Z", undo: "no Undo: published" }], wide_grants: ["digest"] } };
  const out = text(actionCard(a));
  assert.match(out, /Notes a page action · Notion/);
  assert.match(out, /mcp__w__read found reads the page first/);
  assert.match(out, /Week .* Undo until 28 Dec/);
  assert.match(out, /digest can write pages without a draft/);
  assert.match(out, /Size and links at most 20000 characters; links only to github\.com Undo 7 days/);
  assert.ok(!/Undo off/.test(out), "an Undo tool is listed");
  const noUndo = text(actionCard({ ...a, page: { ...a.page, tools: [a.page.tools[0]] } }));
  assert.match(noUndo, /Undo off the connector lists no tool to take a write back/);
  assert.match(text(actionCard({ ...a, page: { ...a.page, tools: [], made: [], wide_grants: [], problem: "this Hangar cannot keep pages in Notion yet" } })), /cannot write pages now\. this Hangar cannot keep pages in Notion yet .*None yet/);
  const conf = text(actionCard({ ...a, page: { ...a.page, provider: "confluence", site: "x.atlassian.net", space: "1", limits: [] } }));
  assert.match(conf, /x\.atlassian\.net space 1/);
  assert.match(conf, /no size or link limit: set `max_chars` and `links`/);
});
