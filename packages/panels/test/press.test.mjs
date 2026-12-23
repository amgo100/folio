// What a control kept through a press acts on once the panel has moved on (#1880).

import assert from "node:assert/strict";
import { test } from "node:test";
import { pageNow, Refusals, ruleNow, slideNow } from "@folio/panels";

const deck = (...slides) => {
  const pages = [];
  slides.forEach(([, steps], slide) => {
    for (let step = 1; step <= steps; step++) pages.push({ index: pages.length, label: "", slide, step, kind: "step" });
  });
  return { pages, slides: slides.map(([node, steps], index) => ({ index, node, label: null, steps, title: null, first_page: null })) };
};

test("a slide and a step are found again where slides were added before them", () => {
  const drawn = deck(["a", 1], ["b", 2]);
  const now = deck(["new", 2], ["a", 1], ["b", 1]);
  assert.equal(slideNow(drawn, 1, now), 2);
  assert.equal(pageNow(drawn, 1, now).index, 3);
  assert.equal(pageNow(drawn, 2, now), null, "the slide has no second step any more");
  assert.equal(slideNow(drawn, 1, deck(["a", 1])), null);
  assert.equal(slideNow(drawn, 1, null), null);
  // The slides of a loop share a node.
  assert.equal(slideNow(deck(["l", 1], ["l", 1]), 1, deck(["x", 1], ["l", 1], ["l", 1])), 2);
});

test("a refusal stays for an edit asked for before it, and goes with the next", () => {
  const refusals = new Refusals();
  const before = refusals.asked();
  assert.ok(refusals.clears(before));
  refusals.refused();
  assert.ok(!refusals.clears(before));
  assert.ok(refusals.clears(refusals.asked()));
});

test("a rule is found again in its sheet as it is now", async () => {
  const rule = (start) => ({ path: "a.fsty", kind: "style", selector: "page:left, page:right", master: null, scopes: [], range: { start, end: start + 9 } });
  const sheet = (...starts) => ({ styleRules: () => starts.map(rule) });
  assert.deepEqual(await ruleNow(sheet(30), rule(20)), { path: "a.fsty", start: 30 });
  assert.deepEqual(await ruleNow(sheet(30, 60), rule(20)), { path: "a.fsty", start: 20 }, "two rules written alike cannot be told apart");
});
