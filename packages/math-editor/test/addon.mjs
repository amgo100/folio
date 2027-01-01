// The math editor on the real addon (folio-node API 0.2.13): a formula
// typed into a paragraph by keys alone, as a teacher types it, gives clean
// native math; the build compiles; Tab leaves a fraction; the source toggle
// edits it as text; undo takes it all back.
//
//     node test/addon.mjs <path to folio.node>

import { createRequire } from "node:module";
import assert from "node:assert/strict";

import { addonMathCore, MathEditor } from "../src/index.ts";

const [addonPath] = process.argv.slice(2);
const { Project, Editor } = createRequire(import.meta.url)(addonPath);
const project = new Project('[project]\nentry = "main.fol"\nedition = "2027"\ncompiler = "0.1.0-alpha.10"\n', null);
const original = "The speed is  here.\n";
project.setSource("main.fol", original);
const native = new Editor();
native.open(project, "main.fol");
const editor = new MathEditor(addonMathCore(project, native), "main.fol");

const keys = async (...all) => {
  for (const k of all) assert.ok(await editor.key(k), `key ${k} at ${JSON.stringify(editor.state.caret)}`);
};
await editor.insertFormula(13);
assert.equal(editor.text, "The speed is $$ here.\n");
await keys("v", "^", "2", "ArrowRight", " ", "=", " ", "u", "^", "2", "ArrowRight", " ", "+", " ");
await keys("2", " ", "a", " ", "s");
assert.equal(editor.text, "The speed is $v^2 = u^2 + 2 a s$ here.\n");
await keys(" ", "-", " ", "1", "/", "2", "Tab", " ", "b", "<", "3");
console.log(editor.text.trim());
assert.match(editor.text, /\$v\^2 = u\^2 \+ 2 a s - 1\/2 b < 3\$/);
assert.equal(native.text("main.fol"), editor.text);

const pdf = project.compile("pdf", null, null);
assert.ok(!pdf.hasErrors && pdf.output, pdf.diagnostics);

await editor.toggleSource();
assert.equal(editor.state.mode, "source");
await editor.editSource(editor.source.replace("1/2 b", "sqrt(b)"));
await editor.toggleSource();
assert.equal(editor.state.mode, "structure");
assert.match(editor.text, /sqrt\(b\)/);
assert.ok(editor.state.formula.slots.some((s) => s.function === "sqrt"));

while (native.state("main.fol").undoLabel) native.undo(project, "main.fol");
assert.equal(native.text("main.fol"), original);
console.log("math editor on the addon: ok");
