// Self-test for what the scripts send with a decision (scripts/lib/drawn.mjs, #62): `node --test scripts/`.

import test from "node:test";
import assert from "node:assert/strict";
import { drawnSeen } from "./lib/drawn.mjs";

const views = {
  "/drafts?limit=1000": [{ id: "d1", seen: "s-d1" }, { id: "d2", seen: "s-d2" }],
  "/proposals/p1": { id: "p1", seen: "s-p1" },
  "/suggestions/x1": { id: "x1", seen: "s-x1" },
  "/runs/r1": { id: "r1", seen: "s-r1" },
  "/needs": [{ key: "health:a", seen: "s-need" }],
};
const get = async (path) => {
  if (!(path in views)) throw new Error("not found");
  return views[path];
};

test("a decision carries the seen of the item as its view draws it", async () => {
  assert.equal(await drawnSeen(get, "POST", "/drafts/d2/approve", {}), "s-d2");
  assert.equal(await drawnSeen(get, "POST", "/drafts/d1/reject"), "s-d1");
  for (const verb of ["accept", "reject", "snooze", "revert"]) assert.equal(await drawnSeen(get, "POST", `/proposals/p1/${verb}`), "s-p1");
  for (const verb of ["apply", "dismiss", "undo"]) assert.equal(await drawnSeen(get, "POST", `/suggestions/x1/${verb}`, { hash: "h" }), "s-x1");
  assert.equal(await drawnSeen(get, "POST", "/suggestions/x1/share/apply", { hash: "h" }), "s-x1");
  assert.equal(await drawnSeen(get, "POST", "/suggestions/x1/share/preview", {}), undefined);
  for (const verb of ["retry", "not-an-attack"]) assert.equal(await drawnSeen(get, "POST", `/runs/r1/${verb}`), "s-r1");
  assert.equal(await drawnSeen(get, "POST", "/needs/health%3Aa/answer", { choice: "recheck" }), "s-need");
});

test("an item that is not there gets a placeholder, so the server's own refusal shows", async () => {
  assert.equal(await drawnSeen(get, "POST", "/drafts/nope/approve", {}), "not-drawn");
  assert.equal(await drawnSeen(get, "POST", "/proposals/nope/accept"), "not-drawn");
  assert.equal(await drawnSeen(get, "POST", "/needs/gone/answer", {}), "not-drawn");
});

test("a read, a preview and any other route carry none", async () => {
  assert.equal(await drawnSeen(get, "GET", "/drafts/d1/approve"), undefined);
  assert.equal(await drawnSeen(get, "POST", "/suggestions/x1/apply", { dry_run: true }), undefined, "a preview decides nothing");
  assert.equal(await drawnSeen(get, "POST", "/reload"), undefined);
  assert.equal(await drawnSeen(get, "POST", "/drafts/batch", {}), undefined, "a batch names a seen per draft in its body");
});
