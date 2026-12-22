// Self-test for waiting on outstanding changes (ui/api.js afterWrites, #62): `node --test scripts/`.

import test from "node:test";
import assert from "node:assert/strict";

// The friction log, which api.js reports to, reads the page's address when it is loaded; give it one.
globalThis.location = { hash: "#/inbox", pathname: "/", search: "" };
let release;
globalThis.fetch = () => new Promise((resolve) => { release = () => resolve({ status: 200, ok: true, text: async () => "{}" }); });
const { api, writesOutstanding, afterWrites } = await import("../crates/server/ui/api.js");

test("a queued callback runs once the change is answered, and a cancelled one never does", async () => {
  const ran = [];
  const pending = api("/x", { method: "POST", body: {} });
  assert.equal(writesOutstanding(), true);
  afterWrites(() => ran.push("kept"));
  const cancel = afterWrites(() => ran.push("cancelled"));
  cancel();
  cancel(); // cancelling twice is harmless
  assert.deepEqual(ran, [], "nothing runs while the change is outstanding");
  release();
  await pending;
  assert.equal(writesOutstanding(), false);
  assert.deepEqual(ran, ["kept"], "a view that was left does not run its queued update");
  // With nothing outstanding it runs at once.
  afterWrites(() => ran.push("now"));
  assert.deepEqual(ran, ["kept", "now"]);
});
