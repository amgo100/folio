// The markup of a reference and a label typed (#160).

import assert from "node:assert/strict";
import { test } from "node:test";

import { describe, labelFrom, referenceMarkup } from "../dist/renderer/references.js";

test("a reference is `@label` where markup reads it as one", () => {
  assert.equal(referenceMarkup("q:ball", "number", "see ", " for"), "@q:ball");
  assert.equal(referenceMarkup("q:ball", "number", "see ", "."), "@q:ball");
  // Running into a word, or a word into it.
  assert.equal(referenceMarkup("q:ball", "number", "", "A"), "#ref(<q:ball>)");
  assert.equal(referenceMarkup("q:ball", "number", "see", " "), "#ref(<q:ball>)");
  // A bracket would be its supplement, a parenthesis the call's arguments.
  assert.equal(referenceMarkup("q:ball", "number", " ", "[sic]"), "#ref(<q:ball>);");
  assert.equal(referenceMarkup("q:ball", "page", " ", "(see"), '#ref(<q:ball>, form: "page");');
  assert.equal(referenceMarkup("q:ball", "page", " ", ". Next"), '#ref(<q:ball>, form: "page");');
  assert.equal(referenceMarkup("q:ball", "page", " ", " "), '#ref(<q:ball>, form: "page")');
  // After an escaping backslash it would be text; after an escaped one it is not.
  assert.throws(() => referenceMarkup("q:ball", "number", "a \\", " "));
  assert.equal(referenceMarkup("q:ball", "number", "a \\\\", " "), "@q:ball");
});

test("a label typed is made one, and listed by its element and number", () => {
  assert.equal(labelFrom("fig wave 2"), "fig-wave-2");
  assert.equal(labelFrom(" Fig. wave: "), "Fig-wave");
  assert.equal(labelFrom("q:ball"), "q:ball");
  assert.equal(describe({ label: "q:ball", shown: true, element: "exam.question", number: "2", path: null, line: null, byte: null, references: 0 }),
    "Question 2 · q:ball");
});
