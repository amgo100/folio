// Function fields of the inspector (#160): a plot's `fn: x => …` and the
// closures of `#animate` and `#live` are written from their parameters
// and body, never as source.

import { test } from "node:test";
import assert from "node:assert/strict";

import { functionSource, showable, typedParams } from "../src/index.ts";

const field = (widget, written) => ({
  name: "fn", label: "fn", help: null, widget, type: "function", default: null, required: false,
  written: written === undefined ? null : { text: written, range: { start: 0, end: written.length }, positional: false },
});

test("a closure is written from its parameters and body", () => {
  assert.equal(functionSource("x", "height(x, u: 12)"), "x => height(x, u: 12)");
  assert.equal(functionSource(" angle, speed ", " [Range] "), "(angle, speed) => [Range]");
  assert.equal(functionSource("", "1"), "() => 1");
  assert.equal(functionSource("u: 1", "u"), "(u: 1) => u");
  assert.equal(functionSource("x", "  "), null);
  // Parameters typed with their parentheses, and a body with a line comment.
  assert.equal(functionSource(typedParams("(x, k)"), "k * x"), "(x, k) => k * x");
  assert.equal(functionSource(typedParams(" (x) "), "x"), "x => x");
  assert.equal(functionSource(typedParams("(a), (b)"), "a"), "((a), (b)) => a");
  assert.equal(functionSource("x", "x * x // metres"), "x => x * x // metres\n");
  assert.equal(functionSource("x", "a, b // note"), "x => (a, b // note\n)");
  // A comma outside brackets would end the argument.
  assert.equal(functionSource("x", "x, domain: (0, 2)"), "x => (x, domain: (0, 2))");
  assert.equal(functionSource("x", "f(x, 2) + \"a,b\""), "x => f(x, 2) + \"a,b\"");
});

test("a function field shows a closure and leaves anything else to source", () => {
  const closure = { kind: "function", params: "x", body: "x * x", content: false };
  assert.equal(showable(field(closure, "x => x * x")), true);
  assert.equal(showable(field({ kind: "function", params: null, body: null, content: false }, "height")), false);
  assert.equal(showable(field({ kind: "function", params: null, body: null, content: false })), true);
});
