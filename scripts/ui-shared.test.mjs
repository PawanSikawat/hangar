// Self-tests for the shared UI modules: live-update batching, markdown links, safeHref and the pause
// switch (`node --test scripts/`).
import { test } from "node:test";
import assert from "node:assert/strict";
import { coalescer, merge } from "../crates/server/ui/coalesce.js";
import { md } from "../crates/server/ui/md.js";
import { safeHref } from "../crates/server/ui/components.js";
import { setPausedAll } from "../crates/server/ui/pause.js";

/** A coalescer on a fake clock. */
function rig(ms = 300) {
  const r = { heard: [], timers: [] };
  r.c = coalescer((c) => r.heard.push(c), ms, (fn) => { r.timers.push(fn); return r.timers.length; }, () => { r.timers.length = 0; });
  r.fire = () => r.timers.splice(0).forEach((f) => f());
  return r;
}

test("a window with changes of two records hands the handler a change that names neither alone (R04-F005)", () => {
  const r = rig();
  r.c.add({ kind: "run", id: "A" });
  r.c.add({ kind: "transcript", id: "B" });
  r.fire();
  assert.equal(r.heard.length, 1, "once per window");
  const c = r.heard[0];
  // The view's own test for "is it my open run": it must refetch, not skip.
  assert.ok(!c.id || c.id === "A", "a handler testing `!c.id || c.id === open` refetches");
  assert.equal(c.kind, "*");
  assert.deepEqual(c.changes.map((x) => x.id), ["A", "B"], "nothing dropped");
});

test("a window of one change, or the same change repeated, is passed as it is", () => {
  const r = rig();
  r.c.add({ kind: "run", id: "A" });
  r.c.add({ kind: "run", id: "A" });
  r.fire();
  assert.deepEqual(r.heard, [{ kind: "run", id: "A" }]);
  r.c.add({ kind: "item", id: "7" });
  r.fire();
  assert.deepEqual(r.heard[1], { kind: "item", id: "7" }, "the next window starts empty");
  assert.deepEqual(merge([{ kind: "agents", id: null }, { kind: "registry", id: null }]).kind, "*", "an agents change followed by a registry one still reaches an agents view");
});

test("stop drops what is waiting", () => {
  const r = rig();
  r.c.add({ kind: "run", id: "A" });
  r.c.stop();
  r.fire();
  assert.deepEqual(r.heard, []);
});

test("a markdown link goes through safeHref: off-site paths are text (T08-F002)", () => {
  for (const bad of ["//evil.example/login", "/\\evil.example", "///evil.example", "javascript:alert(1)", "data:text/html,x", "mailto:a@b.example"]) {
    const out = String(md(`[Sign in](${bad})`));
    assert.ok(!out.includes("<a "), `${bad} must not become a link: ${out}`);
  }
  assert.match(String(md("[ok](https://example.org/a?b=1&c=2)")), /<a href="https:\/\/example\.org\/a\?b=1&amp;c=2" target="_blank" rel="noopener">ok<\/a>/);
  assert.match(String(md("[x](/runs/r1)")), /<a href="\/runs\/r1"/);
  assert.match(String(md("[x](#/runs)")), /<a href="#\/runs"/);
  assert.match(String(md("[x](./a.md) [y](../b.md)")), /<a href=".\/a.md".*<a href="..\/b.md"/);
});

test("safeHref refuses every form a browser reads as another host", () => {
  for (const bad of ["//h", "/\\h", "\\\\h", "/\t/h", "/\n/h", "javascript:x", ".//\\h", "http://a b"]) assert.equal(safeHref(bad), "#", JSON.stringify(bad));
  for (const ok of ["/a/b", "#/x", "./a", "../a", "https://example.org/x", "mailto:a@b.example"]) assert.equal(safeHref(ok), ok);
});

test("a failed pause request says so, reports false and does not refresh or toast success (A07-F007)", async () => {
  const log = [];
  const deps = (fail) => ({
    post: async (path, body) => { log.push(["post", path, body]); if (fail) throw new Error("disk full"); },
    toast: (t, tone) => log.push(["toast", t, tone]),
    refreshBadges: async () => log.push(["badges"]),
  });
  assert.equal(await setPausedAll(true, deps(true)), false);
  assert.deepEqual(log.map((x) => x[0]), ["post", "toast"]);
  assert.equal(log[1][2], "bad");
  assert.match(log[1][1], /disk full/);
  log.length = 0;
  assert.equal(await setPausedAll(true, { ...deps(false), pausedText: "Everything paused" }), true);
  assert.deepEqual(log.slice(1), [["toast", "Everything paused", "warn"], ["badges"]]);
  log.length = 0;
  assert.equal(await setPausedAll(false, deps(false)), true);
  assert.deepEqual(log[1], ["toast", "Resumed", "ok"]);
});
