// The graphic editor on the real addon (folio-node API 0.2.18): the
// free-body diagram of SPEC §9.1 edited by pointer drags alone, in a
// strict-mode project: the reaction's head dragged, the block dragged
// whole, the weight's label dragged to the middle of its arrow (an id rule
// of the overrides sheet). The source stays clean, the build compiles,
// and undo takes each drag back as one step. Then a rectangle, circle,
// arrow, path and label drawn with the tools, and the arrow deleted.
//
//     node test/addon.mjs <path to folio.node>

import { createRequire } from "node:module";
import assert from "node:assert/strict";

import { addonGraphicCore, GraphicEditor, toPage } from "../src/index.ts";

const [addonPath] = process.argv.slice(2);
const { Project, Editor } = createRequire(import.meta.url)(addonPath);
const manifest =
  '[project]\nentry = "main.fol"\nedition = "2027"\ncompiler = "0.1.0-alpha.10"\nstyles = ["main.fsty"]\n\n' +
  '[formatting]\nmode = "strict"\noverrides-sheet = "overrides.fsty"\n';
const fbd =
  '#draw(unit: 1cm)[\n' +
  '  #shape(rect((0, 0), (3, 1.5)), class: "block")\n' +
  '  #arrow((1.5, 1.5), (1.5, 3), class: "force", label: $R$)\n' +
  '  #arrow((1.5, 0), (1.5, -1.5), class: "force weight", label: $W$)\n' +
  '] <fig:fbd>\n';
const project = new Project(manifest, null);
project.setSource("main.fsty", "arrow.force { stroke: 1.2pt; label-side: right; }\nshape.block { stroke: 0.6pt; }\n");
project.setSource("overrides.fsty", "");
project.setSource("main.fol", fbd);
const native = new Editor();
native.open(project, "main.fol");
native.open(project, "overrides.fsty");
const editor = new GraphicEditor(addonGraphicCore(project, native, { target: "pdf", variant: null }), "main.fol");

assert.ok(await editor.open(3));
let g = editor.state.graphic;
console.log(`parts: ${g.parts.map((p) => `${p.element} (${p.rules[0]?.selector ?? "no rule"})`).join(", ")}`);

// The reaction's head, dragged up half a unit and right by half.
const head = g.parts[1].points[1].page;
assert.equal(editor.pointerDown(0, head).kind, "point");
await editor.pointerMove({ x: head.x + 7, y: head.y - 7 });
await editor.pointerMove({ x: head.x + 14.2, y: head.y - 14.2 });
await editor.pointerUp();

// The block, dragged right by a unit.
g = editor.state.graphic;
const inside = toPage(g, [1, 0.5]);
assert.equal(editor.pointerDown(0, inside).kind, "move");
await editor.pointerMove(toPage(g, [1.5, 0.5]));
await editor.pointerMove(toPage(g, [2, 0.5]));
await editor.pointerUp();

// The weight's label, to the middle of its arrow.
g = editor.state.graphic;
const box = g.parts[2].labelBox;
assert.equal(editor.pointerDown(0, { x: box.x + 1, y: box.y + 1 }).kind, "label");
await editor.pointerUp(toPage(g, [1.6, -0.75]));

const main = native.text("main.fol");
console.log(main);
assert.equal(
  main,
  '#draw(unit: 1cm)[\n' +
    '  #shape(rect((1, 0), (4, 1.5)), class: "block")\n' +
    '  #arrow((1.5, 1.5), (2, 3.5), class: "force", label: $R$)\n' +
    '  #arrow((1.5, 0), (1.5, -1.5), class: "force weight", label: $W$) <arrow:1>\n' +
    '] <fig:fbd>\n',
);
const sheet = native.text("overrides.fsty");
console.log(sheet);
assert.match(sheet, /label-position: middle;/);
const built = project.compile("pdf", null, null);
assert.ok(!built.hasErrors && built.output, built.diagnostics);

// Undo: the drags come back one step each.
native.undo(project, "main.fol");
native.undo(project, "main.fol");
assert.match(native.text("main.fol"), /#arrow\(\(1\.5, 1\.5\), \(2, 3\.5\)/);
native.undo(project, "main.fol");
assert.equal(native.text("main.fol"), fbd);

// New primitives drawn with the tools (#160, API 0.2.33), each selected
// once written, the build compiling with each; then the arrow deleted.
const before = native.text("main.fol");
g = editor.state.graphic;
editor.setTool("rect");
editor.pointerDown(0, toPage(g, [5, 0]));
await editor.pointerMove(toPage(g, [7, 1]));
await editor.pointerUp();
assert.equal(editor.state.graphic.parts[editor.state.selected].geometry, "rect");
// Each read again: the drawing's box grows with what is drawn.
g = editor.state.graphic;
editor.setTool("circle");
editor.pointerDown(0, toPage(g, [6, 3]));
await editor.pointerUp();
g = editor.state.graphic;
editor.setTool("arrow");
editor.pointerDown(0, toPage(g, [0, 4]));
await editor.pointerMove(toPage(g, [2, 4]));
await editor.pointerUp();
assert.equal(editor.state.graphic.parts[editor.state.selected].element, "arrow");
g = editor.state.graphic;
editor.setTool("path");
for (const [x, y] of [[0, -2], [1, -1], [2, -2]]) {
  editor.pointerDown(0, toPage(g, [x, y]));
  await editor.pointerUp();
}
assert.ok(await editor.finish());
g = editor.state.graphic;
editor.setTool("label");
editor.pointerDown(0, toPage(g, [4, 4]));
await editor.pointerUp();
const drawn = native.text("main.fol");
console.log(drawn);
for (const call of [
  "#shape(rect((5, 0), (7, 1)))",
  "#shape(circle((6, 3), 1))",
  "#arrow((0, 4), (2, 4))",
  "#path((0, -2), (1, -1), (2, -2))",
  "#label((4, 4))[Label]",
]) assert.ok(drawn.includes(`\n  ${call}\n`), call);
const withNew = project.compile("pdf", null, null);
assert.ok(!withNew.hasErrors && withNew.output, withNew.diagnostics);
const arrow = editor.state.graphic.parts.findIndex((p) => p.element === "arrow" && p.points[0]?.at[1] === 4);
editor.select(arrow);
assert.ok(await editor.remove());
assert.ok(!native.text("main.fol").includes("#arrow((0, 4)"), "the arrow is deleted with its line");
for (let n = 0; n < 6; n++) native.undo(project, "main.fol");
assert.equal(native.text("main.fol"), before, "each addition and the deletion is one step");

// The drawing's own centre dragged by its cross, written once placed, and
// its baseline placed by its tool (#965, API 0.2.54).
g = editor.state.graphic;
assert.equal(g.center.written, false);
editor.setTool("center");
editor.pointerDown(0, toPage(g, [1.5, 0]));
await editor.pointerUp(toPage(g, [1.5, 0]));
g = editor.state.graphic;
assert.deepEqual(g.center.at, [1.5, 0]);
editor.setTool("baseline");
editor.pointerDown(0, toPage(g, [0, 0.5]));
await editor.pointerUp(toPage(g, [0, 0.5]));
assert.ok(native.text("main.fol").startsWith("#draw(unit: 1cm, center: (1.5, 0), baseline: 0.5)["));
g = editor.state.graphic;
const grip = { x: g.frame.x - 5, y: g.baseline.page.y };
editor.select(null);
assert.deepEqual(editor.pointerDown(0, grip)?.own, "baseline");
await editor.pointerMove({ x: grip.x, y: grip.y - g.unit[1] });
await editor.pointerUp();
assert.ok(native.text("main.fol").includes("baseline: 1.5)["), native.text("main.fol"));
for (let n = 0; n < 3; n++) native.undo(project, "main.fol");
assert.equal(native.text("main.fol"), before, "each is one step");
console.log("graphic editor on the addon: ok");
