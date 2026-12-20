// The caret in words (#155, #164), on `$x^2 + 1/2$` as the core reads it
// (fixture.json).

import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

import { describeCaret, slotName } from "../src/index.ts";

const formula = JSON.parse(readFileSync(new URL("fixture.json", import.meta.url), "utf8"));
const text = "Text $x^2 + 1/2$ end.\n";

test("says the slot and where in it the caret stands", () => {
  const say = (slot, at) => describeCaret(formula, { slot, at }, text);
  assert.equal(say({ start: 6, end: 15 }, 6), "In the formula, at the start");
  assert.equal(say({ start: 8, end: 9 }, 9), "In the superscript, at the end, after 2");
  assert.equal(say({ start: 12, end: 13 }, 12), "In the numerator, at the start");
  assert.equal(say({ start: 14, end: 15 }, 15), "In the denominator, at the end, after 2");
  assert.equal(say({ start: 6, end: 15 }, 11), "In the formula, after plus");
  // A caret the formula does not hold.
  assert.equal(say({ start: 0, end: 3 }, 1), "");
});

test("names slots by what they are", () => {
  const slot = (kind, fn = null, param = null) => ({ kind, range: { start: 0, end: 0 }, parenthesised: false,
    parent: null, structure: { start: 0, end: 0 }, depth: 1, function: fn, param });
  assert.equal(slotName(slot({ type: "argument", index: 1, row: 0, column: 1 }, "vec")), "argument 2 of vec");
  // A component's maths function, its arguments named by their parameters.
  assert.equal(slotName(slot({ type: "argument", index: 0, row: 0, column: 0 }, "qty", "value")),
    "the value of the quantity");
  assert.equal(slotName(slot({ type: "text", index: 1 }, "units.qty", "unit")), "the unit of the quantity");
  assert.equal(slotName(slot({ type: "argument", index: 1, row: 0, column: 1 }, "ce", "sig-figs")),
    "the sig figs of ce");
  // Without the parameter, as an older addon answers.
  assert.equal(slotName(slot({ type: "text", index: 1 }, "qty")), "the text");
  assert.equal(slotName(slot({ type: "argument", index: 3, row: 1, column: 1 }, "mat")), "row 2, column 2 of the matrix");
  assert.equal(slotName(slot({ type: "radicand" })), "the square root");
});

test("an empty slot and a nested one", () => {
  const nested = {
    ...formula,
    slots: [...formula.slots, { kind: { type: "superscript" }, range: { start: 13, end: 13 }, parenthesised: false,
      parent: 2, structure: { start: 12, end: 13 }, depth: 2, function: null }],
  };
  assert.equal(describeCaret(nested, { slot: { start: 13, end: 13 }, at: 13 }, text),
    "In the superscript of the numerator, empty");
});
