// The New Project dialog's description of a component it offers to
// declare (D-1562-6), without a window.

import assert from "node:assert/strict";
import { test } from "node:test";

import { describe } from "../dist/renderer/new-project.js";

test("a component is described by what it offers", () => {
  const component = (fields) => ({ name: "c", version: "0.1.0", elements: [], properties: [], constants: 0, ...fields });
  assert.equal(describe(component({ elements: ["question", "part", "answer", "mark", "note"] })),
    "elements question, part, answer and 2 more");
  assert.equal(describe(component({ elements: ["plot"], properties: ["axis-style"] })), "element plot");
  assert.equal(describe(component({ properties: ["columns", "column-gap"] })), "properties columns, column-gap");
  assert.equal(describe(component({ constants: 1 })), "1 named constant");
  assert.equal(describe(component({ elements: ["cite"], constants: 30 })), "element cite; 30 named constants");
  assert.equal(describe(component({})), "");
});
