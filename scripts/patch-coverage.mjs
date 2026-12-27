#!/usr/bin/env node
// Changed-line coverage: of the Rust lines a change adds or edits outside
// tests, how many ran in the test suite. Fails below --min (default 95).
//
//   cargo llvm-cov --workspace --lcov --output-path lcov.info
//   node scripts/patch-coverage.mjs --base origin/main --lcov lcov.info [--min 95]
//
// Lines inside `#[cfg(test)]` modules and `tests/` folders are tests, not code
// to cover. Lines llvm-cov does not count (comments, blank, declarations) are
// left out of both sides.
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { resolve, relative } from "node:path";

const argv = process.argv.slice(2);
const opt = (name, fallback) => { const i = argv.indexOf(name); return i < 0 ? fallback : argv[i + 1]; };
// A first push has no "before": compare with the previous commit.
const rawBase = opt("--base", "origin/main");
const base = /^0+$/.test(rawBase) || !rawBase ? "HEAD~1" : rawBase;
const lcovFile = opt("--lcov", "lcov.info");
const min = Number(opt("--min", "95"));
const root = execFileSync("git", ["rev-parse", "--show-toplevel"], { encoding: "utf8" }).trim();

// Changed line numbers per file: the new side of `git diff -U0`.
const diff = execFileSync("git", ["diff", "-U0", "--no-color", `${base}...HEAD`, "--", "*.rs"], { encoding: "utf8", maxBuffer: 1 << 28 });
const changed = new Map();
let file = null;
for (const line of diff.split("\n")) {
  if (line.startsWith("+++ ")) { file = line.slice(4) === "/dev/null" ? null : line.slice(6); continue; }
  const m = /^@@ -\S+ \+(\d+)(?:,(\d+))? @@/.exec(line);
  if (m && file) {
    const start = Number(m[1]), count = m[2] === undefined ? 1 : Number(m[2]);
    if (!changed.has(file)) changed.set(file, new Set());
    for (let i = 0; i < count; i++) changed.get(file).add(start + i);
  }
}

// Test code: `tests/` folders, and the lines of each `#[cfg(test)] mod name { ... }`
// (to its closing brace). A `#[cfg(test)]` on anything else (a helper inside an
// impl, say) marks only that item, which stays code to cover, and code after a
// test module is code too.
// A module in its own file (`#[cfg(test)] mod tests;` in the parent) is a
// `tests.rs` or `*_tests.rs`.
const isTestFile = (f) =>
  /(^|\/)tests\//.test(f) || /(^|\/)(build|benches)\//.test(f) || /(^|\/)([a-z_]*_)?tests\.rs$/.test(f);
/** The index just past the `}` matching the `{` at `open`, skipping comments, strings and
 *  char literals; the end of the text if it never closes. */
function closeOf(text, open) {
  let depth = 0;
  for (let i = open; i < text.length; i++) {
    const c = text[i], d = text[i + 1];
    if (c === "/" && d === "/") { while (i < text.length && text[i] !== "\n") i++; }
    else if (c === "/" && d === "*") { const e = text.indexOf("*/", i + 2); if (e < 0) return text.length; i = e + 1; }
    else if (c === "r" && /^r#*"/.test(text.slice(i, i + 12)) && !/[A-Za-z0-9_]/.test(text[i - 1] || "")) {
      const hashes = /^r(#*)"/.exec(text.slice(i, i + 12))[1];
      const e = text.indexOf('"' + hashes, i + 2 + hashes.length);
      if (e < 0) return text.length;
      i = e + hashes.length;
    }
    else if (c === '"') { for (i++; i < text.length && text[i] !== '"'; i++) if (text[i] === "\\") i++; }
    else if (c === "'") {
      const lit = /^'(\\(u\{[0-9a-fA-F]+\}|x[0-9a-fA-F]{2}|.)|[^\\'])'/.exec(text.slice(i, i + 12));
      if (lit) i += lit[0].length - 1;
    }
    else if (c === "{") depth++;
    else if (c === "}" && --depth === 0) return i + 1;
  }
  return text.length;
}
/** `[first, last]` line ranges (1-based) of the `#[cfg(test)] mod name { ... }` blocks of `f`. */
const testRanges = (f) => {
  const text = readFileSync(resolve(root, f), "utf8");
  const ranges = [];
  const attr = /^[ \t]*#\[cfg\(test\)\][ \t]*$/gm;
  for (let m; (m = attr.exec(text)); ) {
    // No two whitespace runs side by side, so a long run of blanks cannot make the match backtrack without end.
    const rest = /^(?:\s*#\[[^\]\n]*\])*\s*(?:pub(?:\([^)\n]*\))?\s+)?mod\s+\w+\s*\{/.exec(text.slice(attr.lastIndex));
    if (!rest) continue;
    const open = attr.lastIndex + rest[0].length - 1;
    const end = closeOf(text, open);
    const line = (at) => text.slice(0, at).split("\n").length;
    ranges.push([line(m.index), line(end - 1)]);
    attr.lastIndex = end;
  }
  return ranges;
};

// Hit counts per file and line, from lcov.
const hits = new Map();
let cur = null;
for (const line of readFileSync(lcovFile, "utf8").split("\n")) {
  if (line.startsWith("SF:")) { cur = relative(root, resolve(line.slice(3))); hits.set(cur, hits.get(cur) || new Map()); }
  else if (line.startsWith("DA:") && cur) {
    const [n, c] = line.slice(3).split(",").map(Number);
    const m = hits.get(cur);
    m.set(n, Math.max(m.get(n) || 0, c));
  }
}

/** Whether every changed line of `f` is a module or `use` declaration, an
 *  attribute, a comment, a brace or blank: nothing a test could run. */
function declarationsOnly(f, lines) {
  let src;
  try { src = readFileSync(resolve(root, f), "utf8").split("\n"); } catch { return false; }
  const decl = /^\s*((pub(\([^)]*\))?\s+)?(mod|use|extern crate)\b|\/\/|#!?\[|[{}]?\s*$)/;
  return [...lines].every((n) => decl.test(src[n - 1] ?? ""));
}

let total = 0, covered = 0;
const missed = [];
// Changed code files lcov knows nothing about: nothing measured their lines.
const unmeasured = [];
for (const [f, lines] of changed) {
  if (isTestFile(f) || lines.size === 0) continue;
  // A file of declarations only (`lib.rs`: `mod`, `pub use`) has nothing to
  // measure, so lcov leaves it out: that is no gap. Any other line is.
  if (!hits.has(f)) { if (!declarationsOnly(f, lines)) unmeasured.push(f); continue; }
  const tests = testRanges(f);
  const h = hits.get(f);
  for (const n of [...lines].sort((a, b) => a - b)) {
    if (tests.some(([a, b]) => n >= a && n <= b) || !h.has(n)) continue;
    total++;
    if (h.get(n) > 0) covered++; else missed.push(`${f}:${n}`);
  }
}

let pct = total ? (100 * covered) / total : 100;
console.log(`changed-line coverage against ${base}: ${covered}/${total} = ${pct.toFixed(1)}% (minimum ${min}%)`);
if (missed.length) {
  const byFile = {};
  for (const m of missed) { const [f, n] = m.split(":"); (byFile[f] ||= []).push(n); }
  for (const [f, ns] of Object.entries(byFile)) console.log(`  ${f}: ${ns.join(", ")}`);
}
if (unmeasured.length) {
  console.log("changed files absent from the lcov report (not compiled in the run, or spelt differently):");
  for (const f of unmeasured) console.log(`  ${f}`);
  pct = 0;
}
process.exit(pct + 1e-9 >= min && !unmeasured.length ? 0 : 1);
