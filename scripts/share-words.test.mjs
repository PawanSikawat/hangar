// Self-test for what the page draws of a shared guideline (ui/share.js, #87): `node --test scripts/`.
// The module runs against stubs of the parts that need a browser; the pure drawing needs none.
import { test } from "node:test";
import assert from "node:assert/strict";
import { copyFileSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const ui = resolve(import.meta.dirname, "../crates/server/ui");
const dir = mkdtempSync(join(tmpdir(), "hangar-share-words-"));
copyFileSync(join(ui, "share.js"), join(dir, "share.js"));
copyFileSync(join(ui, "components.js"), join(dir, "components.js"));
writeFileSync(join(dir, "api.js"), "export const api = async () => null, post = async () => ({});\n");
writeFileSync(join(dir, "page.js"), "export const dialog = async () => null, toast = () => {}, ago = () => '1m';\n");

const s = await import(join(dir, "share.js"));
const { v } = await import(join(dir, "components.js"));
const cand = (o = {}) => ({ id: "triage", name: "Issue triage", state: "ok", why: null, tickable: true, ticked: true, origin: false, uses: 2, ...o });

test("only a merge suggestion is a share", () => {
  assert.equal(s.isShare({ facet: "guideline.merge" }), true);
  assert.equal(s.isShare({ facet: "trigger.routine" }), false);
});

test("a held automation is listed, never tickable; a paused one is listed and unticked; the origin is always in", () => {
  const held = v(s.candRow(cand({ state: "held", tickable: false, ticked: false, why: "held after a possible prompt injection: release it first" })));
  assert.match(held, /is-held/);
  assert.match(held, /disabled/);
  assert.match(held, /release it first/);
  const paused = v(s.candRow(cand({ state: "paused", ticked: false, why: "paused: it does not run" })));
  assert.doesNotMatch(paused, /checked/);
  assert.doesNotMatch(paused, /disabled/);
  const origin = v(s.candRow(cand({ origin: true })));
  assert.match(origin, /always/);
  assert.doesNotMatch(origin, /name="share-triage"/);
});

test("the offer says local is the default, and the text of the rule is escaped", () => {
  const html = v(s.offerBox({ rule: "<b>x</b> keep it short", new_id: "keep-it-short", extend: null, automations: [cand()] }));
  assert.match(html, /Just this automation/);
  assert.match(html, /name="share-mode" value="local" checked/);
  assert.doesNotMatch(html, /<b>x<\/b>/);
  assert.match(html, /&lt;b&gt;x&lt;\/b&gt;/);
  assert.match(html, /guidelines\/keep-it-short\.md/);
});

test("extending names who already uses the guideline, and a rule it already holds needs only a link", () => {
  const e = { id: "voice", name: "Public voice", file: "guidelines/voice.md", same: false, line: "Replies are short.", users: [{ id: "a", name: "Docs link check" }] };
  const close = v(s.offerBox({ rule: "r", new_id: "n", extend: e, automations: [] }));
  assert.match(close, /close match/);
  assert.match(close, /Docs link check/);
  assert.match(close, /All of them will read the added line/);
  const same = v(s.offerBox({ rule: "r", new_id: "n", extend: { ...e, same: true }, automations: [] }));
  assert.match(same, /already says it/);
  assert.match(same, /Only a link is written/);
});

test("the preview names every file and says what happens to each", () => {
  const pv = {
    rule: "Keep it short.", hash: "abcdef0123", same: false, users: [],
    files: [
      { file: "guidelines/x.md", what: "new", automation: null, diff: [["@", "guidelines/x.md"], ["+", "- Keep it short."]] },
      { file: "automations/triage/automation.yaml", what: "link", automation: "triage", diff: [["@", "a"], ["+", "guidelines: [x]"]] },
      { file: "automations/triage/guidelines/learned.md", what: "removed", automation: "triage", diff: [["@", "b"], ["-", "- Keep it short."]] },
    ],
    automations: [cand()],
  };
  const html = v(s.previewBody(pv, { merge: true, editable: true }));
  for (const t of ["3 files change", "guidelines/x.md", "link added", "local copy removed", "Issue triage", "abcdef01", "name=\"tick-triage\""]) assert.ok(html.includes(t), t);
});

test("a share's card offers Undo only while every file is as it was left, and says why not", () => {
  const c = { change_id: "c1", state: "applied", applied_at: "2026-12-24T10:00:00Z", rule: "Keep it short.", guideline: "x", extended: false, automations: [{ id: "a", name: "A" }], removed: 1, can_undo: true, diff: [] };
  assert.match(v(s.shareCard(c)), /data-undoshare="c1"/);
  const edited = v(s.shareCard({ ...c, can_undo: false }));
  assert.doesNotMatch(edited, /data-undoshare/);
  assert.match(edited, /edited since/);
  assert.match(v(s.shareCard({ ...c, state: "reverted", reverted_at: "2026-12-24T11:00:00Z" })), /Share undone/);
  assert.equal(v(s.shareCard(null)), "");
});

test("a fresh share says just now, and the title starts with the rule", () => {
  assert.match(v(s.when(new Date(Date.now() - 5000).toISOString())), /just now/);
  assert.doesNotMatch(v(s.when(new Date(Date.now() - 5000).toISOString())), /now ago/);
  assert.match(v(s.when(new Date(Date.now() - 3 * 3600 * 1000).toISOString())), /ago/);
  assert.equal(s.shareTitle({ runs: 3, share: { rule: "Keep replies short, with no emoji, and sign off." } }), "Share one rule: “Keep replies short, with no emoji, and s…”");
  assert.equal(s.shareTitle({ runs: 3, from_words: "Be brief." }), "Share one rule: “Be brief.”");
  assert.equal(s.shareTitle({ runs: 3 }), "Share one rule across 3 automations");
});

test("what stops Undo is named on the card, and what was chosen is kept when the proposal is drawn again", () => {
  const c = { change_id: "c1", state: "applied", applied_at: "2026-12-24T10:00:00Z", rule: "r", guideline: "x", extended: false, automations: [], removed: 0, can_undo: false, blocker: "automations/a/automation.yaml was edited since this share", diff: [] };
  assert.match(v(s.shareCard(c)), /automations\/a\/automation\.yaml was edited since this share/);
  const offer = { rule: "Keep it short.", new_id: "keep-it-short", extend: null, extend_note: "A shared guideline already says something close, but it is not extended: Docs is held.", automations: [cand({ id: "a", name: "A", ticked: true }), cand({ id: "b", name: "B", ticked: true })] };
  const kept = v(s.offerBox(offer, { mode: "shared", extend: true, ticks: new Set(["a"]) }));
  assert.match(kept, /name="share-mode" value="shared" checked/);
  assert.doesNotMatch(kept, /name="share-mode" value="local" checked/);
  assert.doesNotMatch(kept, /<div class="share-body" hidden>/);
  assert.match(kept, /not extended: Docs is held/);
  const rows = kept.split('data-cand="');
  assert.match(rows.find((r) => r.startsWith("a")), /name="share-a" checked/);
  assert.doesNotMatch(rows.find((r) => r.startsWith("b")), /name="share-b"[^>]* checked/);
});
