// Formula fields of the inspector (#160): a tuple or a dictionary item by
// item, and a value no widget shows as a formula box, not as source.

import { test } from "node:test";
import assert from "node:assert/strict";

import { controlKind, itemsSource, oneFormula } from "../src/index.ts";

test("a tuple or dictionary is written from its items", () => {
  const item = (text, name = null) => ({ name, text });
  assert.equal(itemsSource([item("0"), item(" 16 "), item('"x"'), item('"m"')], false), '(0, 16, "x", "m")');
  assert.equal(itemsSource([item("1")], false), "(1,)");
  assert.equal(itemsSource([item("30", "angle")], true), "(angle: 30)");
  assert.equal(itemsSource([item("0"), item("")], false), null);
});

test("a value no widget shows is a formula where it is one expression", () => {
  const field = (widget, written, expression) => ({
    name: "f", label: "f", help: null, widget, type: "any", default: null, required: false,
    written: written === null ? null : { text: written, range: { start: 0, end: written.length }, positional: false },
    expression,
  });
  assert.equal(controlKind(field({ kind: "source" }, "on-step(1)", true)), "expression");
  assert.equal(controlKind(field({ kind: "source" }, null, false)), "expression");
  assert.equal(controlKind(field({ kind: "source" }, "[a\nb]", false)), "source");
  // A string built by a formula, in a text field.
  assert.equal(controlKind(field({ kind: "text", multiline: false }, '"a " + str(x)', true)), "expression");
  assert.equal(controlKind(field({ kind: "text", multiline: false }, '"a"', true)), "text");
  assert.equal(controlKind(field({ kind: "items", dict: false, items: [] }, "(0, 1)", true)), "items");
});

test("an item stays one value", () => {
  const item = (text) => ({ name: null, text });
  for (const bad of ["16 // m", "[a]", "f({ x })", "..xs", "$a", "`raw", "1, 2", "a: 1", "x)", "(1", "1 /* m */", '"open', "a\nb"]) {
    assert.equal(oneFormula(bad), false, bad);
    assert.equal(itemsSource([item("0"), item(bad)], false), null, bad);
  }
  for (const good of ["16", '"a, b: // c"', "f(1, 2)", "(a: 1)", "((1, 2), 3)", "<sec:intro>", "a < b", "on-step(1)", '"a \\" b"', "$a, b: c$", "`a, \"b`"]) {
    assert.equal(oneFormula(good), true, good);
  }
});
