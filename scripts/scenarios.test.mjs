// Self-test for scenarios.mjs argument handling: `node --test scripts/`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { resolve } from "node:path";

const script = resolve(import.meta.dirname, "scenarios.mjs");
const run = (...args) => spawnSync("node", [script, ...args], { encoding: "utf8" });

test("scenario numbers that match nothing fail instead of passing with 0/0", () => {
  for (const bad of ["99", "S4"]) {
    const r = run(bad);
    assert.equal(r.status, 1, r.stdout);
    assert.match(r.stdout, /no such scenario/);
  }
});
