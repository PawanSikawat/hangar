// Self-test for the keys and bookkeeping of a question (ui/question-keys.js, #46): `node --test scripts/`.
// Enter accepts the recommended choice by pressing its button, never by another path; nothing fires
// while typing, with a dialog open, on a repeat, or when another control owns Enter.
import { test } from "node:test";
import assert from "node:assert/strict";
import { enterGate, guarded, keyAction, press, session } from "../crates/server/ui/question-keys.js";
import { questionBlock } from "../crates/server/ui/question.js";
import { v } from "../crates/server/ui/components.js";

const ids = ["grant", "leave"];
const state = (over = {}) => ({ recommended: "grant", ids, target: "none", ...over });
const key = (k, over = {}) => ({ key: k, repeat: false, metaKey: false, ctrlKey: false, altKey: false, ...over });

test("Enter accepts the recommended choice, a digit chooses the nth", () => {
  assert.deepEqual(keyAction(key("Enter"), state()), { choice: "grant" });
  assert.deepEqual(keyAction(key("Enter"), state({ target: "recommended" })), { choice: "grant" }, "focused on it: once, by us");
  assert.deepEqual(keyAction(key("2"), state()), { choice: "leave" });
  assert.deepEqual(keyAction(key("1"), state()), { choice: "grant" });
  assert.equal(keyAction(key("3"), state()), null, "no third choice");
  assert.equal(keyAction(key("a"), state()), null, "not ours");
});

test("with no recommendation Enter does nothing, and a digit still chooses", () => {
  assert.equal(keyAction(key("Enter"), state({ recommended: null })), null);
  assert.deepEqual(keyAction(key("2"), state({ recommended: null })), { choice: "leave" });
});

test("nothing fires while typing, with a dialog open or with a modifier held", () => {
  for (const k of ["Enter", "1"]) {
    assert.equal(keyAction(key(k), state({ typing: true })), null);
    assert.equal(keyAction(key(k), state({ dialog: true })), null);
    assert.equal(keyAction(key(k, { metaKey: true }), state()), null);
    assert.equal(keyAction(key(k, { ctrlKey: true }), state()), null);
    assert.equal(keyAction(key(k, { altKey: true }), state()), null);
  }
});

test("a held key is swallowed, never a second decision", () => {
  assert.deepEqual(keyAction(key("Enter", { repeat: true }), state()), { swallow: true });
  assert.deepEqual(keyAction(key("1", { repeat: true }), state()), { swallow: true });
  assert.deepEqual(keyAction(key("Enter", { repeat: true }), state({ target: "choice" })), { swallow: true }, "a focused button would click again");
  assert.deepEqual(keyAction(key("Enter", { repeat: true }), state({ recommended: null })), { swallow: true }, "a repeat never reaches what has focus, recommended or not");
});

test("another control keeps its own Enter, and a highlighted row opens first", () => {
  assert.equal(keyAction(key("Enter"), state({ target: "other" })), null, "a link or another button");
  assert.equal(keyAction(key("1"), state({ target: "other" })), null);
  assert.equal(keyAction(key("Enter"), state({ target: "choice" })), null, "another choice's button clicks itself");
  assert.equal(keyAction(key("Enter"), state({ rowHighlighted: true })), null, "that Enter opens the row, never acts unseen");
});

/** A stand-in for the block: buttons that count their clicks. */
function block(buttons) {
  const made = Object.fromEntries(buttons.map(([id, disabled]) => [id, { disabled, clicks: 0, click() { this.clicks++; } }]));
  return { made, querySelector: (sel) => made[/data-q="([a-z_]+)"/.exec(sel)?.[1]] };
}

test("accepting presses the button: the same path as a click, and only that", () => {
  const root = block([["grant"], ["leave"]]);
  assert.equal(press(root, "grant"), true);
  assert.deepEqual([root.made.grant.clicks, root.made.leave.clicks], [1, 0]);
  const off = block([["grant", true]]);
  assert.equal(press(off, "grant"), false, "a disabled button is not pressed");
  assert.equal(press(off, "gone"), false, "no such button");
  assert.equal(press(root, 'x"] , [data-q="grant'), false, "an id is a plain name or nothing");
  assert.equal(root.made.grant.clicks, 1);
});

test("a question is timed from when it is shown to when it is answered, and a decision says whether the recommendation was taken", () => {
  const events = [];
  let now = 1000;
  const s = session((kind, f) => events.push([kind, f]), () => now);
  assert.equal(s.open("held:a", "held", true), true, "new: to be focused");
  now = 3400;
  assert.equal(s.open("held:a", "held", true), false, "a redraw is the same question");
  s.resolve("review", "review");
  assert.deepEqual(events, [["question.resolved", { element: "held", count: 1, duration_ms: 2400, flag: true }]]);
  // Drawn again while the page catches up: not a new question, so leaving it records nothing.
  now = 4000;
  assert.equal(s.open("held:a", "held", true), false);
  s.leave();
  assert.equal(events.length, 1);
  s.resolve("x", "y");
  assert.equal(events.length, 1, "nothing open: nothing to answer");
});

test("another choice than the recommended one, and none recommended, are told apart", () => {
  const events = [];
  let now = 0;
  const s = session((kind, f) => events.push([kind, f]), () => now);
  s.open("a", "refused", true);
  now = 500;
  s.resolve("leave", "grant");
  s.open("b", "problem", false);
  now = 900;
  s.resolve("open", null);
  assert.deepEqual(events.map(([, f]) => [f.element, f.count, f.flag, f.duration_ms]), [["refused", 1, false, 500], ["problem", 0, false, 400]]);
});

test("a question opened and left without an answer is recorded as left", () => {
  const events = [];
  let now = 0;
  const s = session((kind, f) => events.push([kind, f]), () => now);
  s.open("a", "held", true);
  now = 7000;
  s.open("b", "disk", true);
  assert.deepEqual(events, [["question.left", { element: "held", count: 1, duration_ms: 7000, flag: false }]]);
  now = 8000;
  s.leave();
  assert.equal(events[1][0], "question.left");
  s.leave();
  assert.equal(events.length, 2, "once");
  // A decided question is shown again after the settle time: a new one.
  s.open("c", "held", true);
  s.resolve("review", "review");
  now = 30000;
  assert.equal(s.open("c", "held", true), true);
});

test("a held key is swallowed with a dialog open too: it never repeats into the dialog's focused button", () => {
  const held = (k, extra = {}) => key(k, { repeat: true, ...extra });
  assert.deepEqual(keyAction(held("Enter"), state({ dialog: true, target: "other" })), { swallow: true }, "the Enter that opened a confirmation");
  assert.deepEqual(keyAction(held("1"), state({ dialog: true })), { swallow: true });
  assert.equal(keyAction(held("3"), state({ dialog: true })), null, "a digit that is no choice is not ours");
  assert.equal(keyAction(held("Enter"), state({ dialog: true, typing: true })), null, "typing in a dialog's field is left alone");
  assert.equal(keyAction(key("Enter"), state({ dialog: true })), null, "a fresh press is the dialog's own");
  assert.equal(keyAction(held("Enter", { metaKey: true }), state()), null);
});

test("a dialog never takes the Enter that opened it, nor a held one", () => {
  const gate = enterGate();
  const enter = (extra = {}) => ({ key: "Enter", repeat: false, ...extra });
  // Held down when the dialog opens: that press and its repeats are not for the dialog.
  gate.down(enter());
  gate.opened();
  assert.equal(gate.allows(enter({ repeat: true })), false);
  assert.equal(gate.allows(enter()), false, "still the press that opened it");
  gate.up(enter());
  assert.equal(gate.allows(enter()), true, "a fresh press after the key went up");
  assert.equal(gate.allows(enter({ repeat: true })), false, "a repeat is never a decision");
  assert.equal(gate.allows({ key: "Escape", repeat: true }), true, "only Enter is gated");
  // Opened by a click while Enter was up: the first Enter is the owner's.
  gate.opened();
  assert.equal(gate.allows(enter()), true);
  // A window that lost focus with Enter down never sees the keyup: it must not stay blocked.
  gate.down(enter());
  gate.opened();
  gate.lost();
  assert.equal(gate.allows(enter()), true);
});

test("a recommendation that no longer applies is not shown, and offers no key", () => {
  const q = { kind: "proposal", recommended: "accept", reason: "from 3 of your decisions", choices: [
    { id: "accept", label: "Accept", effect: "Adds one line.", widens: false },
    { id: "reject", label: "Reject", effect: "Drops it.", widens: false },
  ] };
  const live = v(questionBlock(q));
  assert.ok(live.includes("has-rec") && live.includes("Recommended") && live.includes("⏎"));
  const held = v(questionBlock(q, null, { suspended: "You are editing the rule." }));
  assert.ok(held.includes("Not recommended") && held.includes("You are editing the rule."));
  assert.ok(!held.includes("has-rec") && !held.includes("⏎") && !held.includes("<kbd>"), "no recommended button, no key hint");
  assert.ok(held.includes('data-q="accept"') && held.includes('data-q="reject"'), "the choices stay clickable");
  assert.ok(v(questionBlock(null)) === "", "nothing asked, nothing drawn");
});

test("one answer at a time per question, across a redraw that binds it again", async () => {
  let release;
  const slow = new Promise((r) => { release = r; });
  let posts = 0;
  const handler = async () => { posts += 1; await slow; return undefined; };
  const first = guarded("test:alerts", handler);
  // A live redraw draws the question again and binds a new block; a second Enter there is the same question.
  // (Raced against a short timer so a broken guard fails this test instead of waiting on the slow answer.)
  const second = await Promise.race([guarded("test:alerts", handler), new Promise((r) => setTimeout(() => r("ran the handler again"), 50))]);
  assert.deepEqual(second, { ran: false });
  assert.equal(posts, 1, "the second press posted nothing");
  assert.deepEqual(await guarded("test:other", async () => "x"), { ran: true, value: "x" }, "another question is free");
  release();
  assert.deepEqual(await first, { ran: true, value: undefined });
  assert.deepEqual(await guarded("test:alerts", async () => false), { ran: true, value: false }, "free again once it ended");
});

test("a handler that throws frees the question", async () => {
  await assert.rejects(guarded("test:throws", async () => { throw new Error("boom"); }), /boom/);
  assert.equal((await guarded("test:throws", async () => 1)).ran, true);
});
