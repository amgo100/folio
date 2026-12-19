// The math editor's model on a scripted core: caret moves through the
// structure of `$x^2 + 1/2$` as `Editor.mathFormula` reads it
// (fixture.json, from folio-node), keys made into structural operations,
// edits applied to the editor's text and the source toggle.

import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

import { applyChanges, mapOffset, MathEditor, next, prev, nextSlot, exit, up, down, slotOf, stopAt } from "../src/index.ts";

const formula = JSON.parse(readFileSync(new URL("fixture.json", import.meta.url), "utf8"));
const text = "Text $x^2 + 1/2$ end.\n";
const kinds = (c) => formula.slots[slotOf(formula, c)].kind.type;

test("moves through the structure", () => {
  let c = formula.stops[0];
  assert.equal(c.at, 6);
  c = next(formula, c);
  assert.deepEqual([kinds(c), c.at], ["superscript", 8]);
  c = next(formula, next(formula, c));
  assert.deepEqual([kinds(c), c.at], ["formula", 9]);
  assert.deepEqual(prev(formula, c), { slot: { start: 8, end: 9 }, at: 9 });
  const numerator = { slot: { start: 12, end: 13 }, at: 12 };
  assert.equal(kinds(nextSlot(formula, numerator)), "denominator");
  assert.deepEqual(down(formula, numerator).slot, { start: 14, end: 15 });
  assert.deepEqual(up(formula, down(formula, numerator)).slot, { start: 12, end: 13 });
  assert.deepEqual(exit(formula, numerator), { slot: { start: 6, end: 15 }, at: 15 });
  assert.equal(kinds(stopAt(formula, 13)), "numerator");
});

test("follows an edit's changes", () => {
  const changes = [[{ start: 13, end: 13, text: "0" }], [{ start: 6, end: 7, text: "y" }]];
  assert.equal(applyChanges(text, changes), "Text $y^2 + 10/2$ end.\n");
  assert.equal(mapOffset(15, changes), 16);
  assert.equal(mapOffset(13, changes), 14);
  assert.equal(mapOffset(5, changes), 5);
});

/** A core that answers with the fixture and records what it was asked. */
function scripted(answers = {}) {
  const calls = [];
  return {
    calls,
    text: () => text,
    formula: (_path, at) => (at >= formula.range.start && at <= formula.range.end ? formula : null),
    edit: (path, label, op, group) => {
      calls.push({ label, op, group });
      if (answers[op.op] === "fail") throw new Error("refused");
      return answers[op.op] ?? { event: { path, changes: [], state: {} }, caret: null };
    },
    editSource: (path, label, range, source, group) => {
      calls.push({ label, range, source, group });
      return { path, changes: [[{ ...range, text: source }]], state: {} };
    },
  };
}

test("keys become structural operations", async () => {
  const core = scripted({
    insertText: { event: { path: "main.fol", changes: [[{ start: 9, end: 9, text: "y" }]], state: {} }, caret: null },
  });
  const editor = new MathEditor(core, "main.fol");
  assert.ok(await editor.open(7));
  assert.equal(editor.state.mode, "structure");
  await editor.key("End");
  assert.equal(editor.state.caret.at, 15);
  const end = editor.state.caret;
  await editor.key("^");
  assert.deepEqual(core.calls.at(-1).op, { op: "attach", caret: end, script: "superscript" });
  await editor.key("Home");
  await editor.key("ArrowRight");
  await editor.key("ArrowRight");
  assert.equal(editor.state.caret.at, 9);
  await editor.key("a");
  await editor.key("b");
  const typing = core.calls.filter((c) => c.op.op === "insertText");
  assert.equal(typing.length, 2);
  assert.equal(typing[0].group, typing[1].group, "typing is one undo step");
  assert.equal(editor.text, "Text $x^2yy + 1/2$ end.\n");
  assert.equal(await editor.key("s", { ctrl: true }), false);
});

test("`/` makes the item before the caret a numerator, or inserts a fraction", async () => {
  const core = scripted();
  const editor = new MathEditor(core, "main.fol");
  await editor.open(6);
  await editor.moveTo({ slot: { start: 6, end: 15 }, at: 7 });
  await editor.key("/");
  assert.deepEqual(core.calls.at(-1).op.range, { start: 6, end: 7 });
  await editor.key("Home");
  const refused = scripted({ wrap: "fail" });
  const other = new MathEditor(refused, "main.fol");
  await other.open(6);
  await other.moveTo({ slot: { start: 6, end: 15 }, at: 7 });
  await other.key("/");
  assert.deepEqual(refused.calls.map((c) => c.op.op), ["wrap", "insert"]);
});

test("toggles to the formula's source and back", async () => {
  const core = scripted();
  const editor = new MathEditor(core, "main.fol");
  await editor.open(6);
  assert.equal(editor.source, "x^2 + 1/2");
  assert.equal(await editor.toggleSource(), "source");
  assert.equal(await editor.key("a"), false, "keys go to the source editor");
  assert.ok(await editor.editSource("x^3 + 1/2"));
  assert.deepEqual(core.calls.at(-1).range, { start: 6, end: 15 });
  assert.equal(editor.text, "Text $x^3 + 1/2$ end.\n");
  assert.equal(await editor.toggleSource(), "structure");
});

test("a source that ends the formula is refused; one that does not parse is kept", async () => {
  const core = scripted();
  const real = new MathEditor(core, "main.fol");
  await real.open(6);
  await real.toggleSource();
  assert.equal(await real.editSource("x$y"), false);
  assert.equal(await real.editSource("x\\\\$y"), false, "after an escaped backslash");
  core.formula = () => null;
  assert.ok(await real.editSource("x^("));
  assert.deepEqual(real.state.formula.range, { start: 5, end: 10 });
  assert.equal(await real.toggleSource(), "source", "stays in source while it does not parse");
  assert.ok(await real.editSource("x^2"));
  assert.deepEqual(core.calls.at(-1).range, { start: 6, end: 9 });
});
