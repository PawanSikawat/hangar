// Self-test for the palette's search highlight (ui/mark.js): `node --test scripts/`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { mark, queryTerms } from "../crates/server/ui/mark.js";

test("a typed & < > or quote is marked in a title that holds it (T05-F001)", () => {
  assert.equal(mark("Tom & Jerry <report>", queryTerms("tom & jerry")), "<mark>Tom</mark> <mark>&amp;</mark> <mark>Jerry</mark> &lt;report&gt;");
  assert.equal(mark("R&D plan", queryTerms("r&d")), "<mark>R&amp;D</mark> plan");
  assert.equal(mark("say \"hi\" <b>", queryTerms('"hi" <b>')), "say <mark>&quot;hi&quot;</mark> <mark>&lt;b&gt;</mark>");
});

test("a term that equals an entity body marks nothing that was not typed", () => {
  assert.equal(mark("a & b", queryTerms("amp")), "a &amp; b");
});
