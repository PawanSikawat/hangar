// Self-test for patch-coverage.mjs: `node --test scripts/`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, mkdirSync, writeFileSync, realpathSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const script = resolve(import.meta.dirname, "patch-coverage.mjs");
const git = (cwd, ...a) => execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@t", ...a], { cwd, encoding: "utf8" });

// A repo whose second commit adds src/x/tests.rs (10 lines) and 1 line in src/x.rs.
function fixture() {
  const dir = realpathSync(mkdtempSync(join(tmpdir(), "patchcov-")));
  git(dir, "init", "-q");
  mkdirSync(join(dir, "src/x"), { recursive: true });
  writeFileSync(join(dir, "src/x.rs"), "fn a() {}\n");
  git(dir, "add", "."); git(dir, "commit", "-qm", "one");
  writeFileSync(join(dir, "src/x.rs"), "fn a() {}\nfn b() {}\n");
  writeFileSync(join(dir, "src/x/tests.rs"), Array.from({ length: 10 }, (_, i) => `fn t${i}() {}`).join("\n") + "\n");
  git(dir, "add", "."); git(dir, "commit", "-qm", "two");
  return dir;
}
const run = (dir, lcov) => {
  writeFileSync(join(dir, "lcov.info"), lcov);
  return spawnSync("node", [script, "--base", "HEAD~1", "--lcov", "lcov.info", "--min", "95"], { cwd: dir, encoding: "utf8" });
};
const sf = (dir, f, da) => `SF:${join(dir, f)}\n${da.map(([n, c]) => `DA:${n},${c}`).join("\n")}\nend_of_record\n`;

test("module test files do not pad the covered side", () => {
  const dir = fixture();
  const tests = Array.from({ length: 10 }, (_, i) => [i + 1, 1]);
  const r = run(dir, sf(dir, "src/x.rs", [[1, 1], [2, 0]]) + sf(dir, "src/x/tests.rs", tests));
  assert.equal(r.status, 1, r.stdout);
  assert.match(r.stdout, /0\/1 = 0\.0%/);
});

test("a changed file missing from lcov fails and is named", () => {
  const dir = fixture();
  const r = run(dir, sf(dir, "src/other.rs", [[1, 1]]));
  assert.equal(r.status, 1, r.stdout);
  assert.match(r.stdout, /absent from the lcov report[\s\S]*src\/x\.rs/);
});

test("fully covered change passes", () => {
  const dir = fixture();
  const r = run(dir, sf(dir, "src/x.rs", [[1, 1], [2, 1]]));
  assert.equal(r.status, 0, r.stdout);
});

test("a file of declarations only is not a gap, but other code missing from lcov is", () => {
  const dir = fixture();
  writeFileSync(join(dir, "src/lib.rs"), "pub mod x;\n");
  git(dir, "add", "."); git(dir, "commit", "-qm", "three");
  writeFileSync(join(dir, "src/lib.rs"), "pub mod x;\n// The y module.\npub use x::{a, b};\n#[cfg(test)]\nmod y;\n");
  git(dir, "add", "."); git(dir, "commit", "-qm", "four");
  writeFileSync(join(dir, "lcov.info"), "");
  const r = spawnSync("node", [script, "--base", "HEAD~1", "--lcov", "lcov.info", "--min", "95"], { cwd: dir, encoding: "utf8" });
  assert.equal(r.status, 0, r.stdout);
  writeFileSync(join(dir, "src/lib.rs"), "pub mod x;\npub fn c() -> u8 { 1 }\n");
  git(dir, "add", "."); git(dir, "commit", "-qm", "five");
  const r2 = spawnSync("node", [script, "--base", "HEAD~1", "--lcov", "lcov.info", "--min", "95"], { cwd: dir, encoding: "utf8" });
  assert.equal(r2.status, 1, r2.stdout);
  assert.match(r2.stdout, /absent from the lcov report[\s\S]*src\/lib\.rs/);
});
