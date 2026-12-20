// The navigator's Outline (#1568): where a dragged entry goes.

import assert from "node:assert/strict";
import { test } from "node:test";

import { dropTarget, entryAt } from "../dist/renderer/outline.js";

// A question (element 1) with parts (a) and (b) (elements 2 and 3) and a
// paragraph after them (element 4), which is no entry; then question 2.
const entry = (element, parent, next, page, y) =>
  ({ kind: "item", element, name: "exam.part", depth: 1, number: null, title: "", parent, next, at: { page, x: 0, y } });
const entries = [
  { ...entry(1, 0, 5, 0, 10), depth: 0, name: "exam.question" },
  entry(2, 1, 3, 0, 20),
  entry(3, 1, 4, 0, 30),
  { ...entry(5, 0, null, 1, 10), depth: 0, name: "exam.question" },
];

test("a drop after an entry goes just after it, not after what follows it", () => {
  // (a) after (b): before the paragraph that follows (b), not after it.
  assert.equal(dropTarget(entries, 1, { index: 2, after: true }), 4);
  // Question 1 after question 2, the last: its parent names the end.
  assert.equal(dropTarget(entries, 0, { index: 3, after: true }), 0);
  // (b) before (a).
  assert.equal(dropTarget(entries, 2, { index: 1, after: false }), 2);
});

test("a drop that leaves an entry where it is, or among others, names nothing", () => {
  assert.equal(dropTarget(entries, 1, { index: 1, after: true }), null);
  assert.equal(dropTarget(entries, 1, { index: 2, after: false }), null, "(a) is already before (b)");
  assert.equal(dropTarget(entries, 2, { index: 1, after: true }), null, "(b) is already after (a)");
  assert.equal(dropTarget(entries, 1, { index: 3, after: false }), null, "a part among questions");
});

test("the entry at a point is the last that starts at or before it", () => {
  assert.equal(entryAt(entries, 0, 5), null);
  assert.equal(entryAt(entries, 0, 25), 1);
  assert.equal(entryAt(entries, 0, 500), 2);
  assert.equal(entryAt(entries, 1, 12), 3);
});
