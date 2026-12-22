// Self-test for the keys and bookkeeping of a question (ui/question-keys.js, #46): `node --test scripts/`.
// Enter accepts the recommended choice by pressing its button, never by another path; nothing fires
// while typing, with a dialog open, on a repeat, or when another control owns Enter.
import { test } from "node:test";
import assert from "node:assert/strict";
import { keyAction, press, session } from "../crates/server/ui/question-keys.js";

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
  assert.equal(keyAction(key("Enter", { repeat: true }), state({ recommended: null })), null, "nothing to swallow");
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
