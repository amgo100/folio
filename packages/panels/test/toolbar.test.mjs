// The semantic toolbar (#150) on a stand-in core (`toy.mjs`): what the
// caret's line is, the elements offered and the classes the stylesheets
// give the element at the caret, toggled as undoable edits.

import { afterEach, test } from "node:test";
import assert from "node:assert/strict";

import { EditorSession } from "@folio/editor";
import { blockOfLine, classesOf, lineAt, Panels, Toolbar } from "../src/index.ts";
import { toyPanels } from "./toy.mjs";

const MAIN = "#question(marks: 3)[\n#part[Find the force.]\n]\n\n= A heading\n\n- an item\n";

const errors = [];
afterEach(() => {
  const failures = errors.splice(0);
  assert.deepEqual(failures, [], "no call failed");
});

const offset = (text, needle) => new TextEncoder().encode(text.slice(0, text.indexOf(needle))).length;

const rule = (selector) => ({ path: "main.fsty", range: { start: 0, end: 1 }, kind: "style", selector, master: null, scopes: [], declarations: [] });

test("a line of markup is a heading, an item or a paragraph", () => {
  assert.deepEqual(blockOfLine("== Forces"), { kind: "heading", level: 2 });
  assert.deepEqual(blockOfLine("  - item"), { kind: "list", level: 1 });
  assert.deepEqual(blockOfLine("3. item"), { kind: "enum", level: 1 });
  assert.deepEqual(blockOfLine("Text with = sign"), { kind: "paragraph", level: 1 });
  assert.equal(lineAt("ab\nżółw\ncd", 5), "żółw");
  assert.equal(lineAt("ab\n", 3), "");
  assert.equal(lineAt("= Title\nbody\n", 0), "= Title");
});

test("a rule's selectors give an element their subject's classes", () => {
  assert.deepEqual(classesOf(rule("question.long, question.short:step(2)"), "exam.question"), ["long", "short"]);
  assert.deepEqual(classesOf(rule("exam.question.wide"), "exam.question"), ["wide"]);
  assert.deepEqual(classesOf(rule(".note"), "paragraph"), ["note"]);
  assert.deepEqual(classesOf(rule("question.long part.tight"), "exam.question"), []);
  assert.deepEqual(classesOf(rule("paragraph.note"), "exam.question"), []);
  assert.deepEqual(classesOf(rule("question"), "exam.question"), []);
  assert.deepEqual(classesOf({ kind: "slide-master", selector: "title.big" }, "title"), []);
});

test("the toolbar offers the project's elements and the classes of the element at the caret", async () => {
  const { editing, panels: core } = toyPanels({ "main.fol": MAIN, "main.fsty": "question.long { space-before: 6pt; }\n" });
  const session = new EditorSession(editing);
  session.onError = (e) => errors.push(e);
  const panels = new Panels(session, core, { variant: "paper" }, { checkDelay: 0, caretDelay: 0 });
  panels.subscribe((e) => { if (e.kind === "error") errors.push(e.error); });
  await session.open("main.fol");
  await panels.refreshAll();
  await panels.settled();
  const style = { stylesheets: () => ["main.fsty"], styleRules: () => [rule("question.long, .boxed")] };
  const toolbar = new Toolbar(panels, style);
  await toolbar.refresh();
  assert.deepEqual(toolbar.elements.map((e) => e.name), ["question", "part"], "the component's elements, no inline built-ins");

  await session.select("main.fol", offset(MAIN, "A heading"), offset(MAIN, "A heading"));
  await panels.settled();
  assert.deepEqual(toolbar.block, { kind: "heading", level: 1 });
  await session.select("main.fol", offset(MAIN, "an item"), offset(MAIN, "an item"));
  assert.deepEqual(toolbar.block, { kind: "list", level: 1 });

  await session.select("main.fol", offset(MAIN, "Find"), offset(MAIN, "Find"));
  await panels.settled();
  await panels.inspector.choose(panels.inspector.inspection.ancestors[0]);
  await panels.settled();
  await toolbar.refresh();
  assert.equal(toolbar.element, "question");
  assert.deepEqual(toolbar.classes, [{ name: "boxed", on: false }, { name: "long", on: false }]);
  assert.equal(await toolbar.toggleClass("long"), true);
  await panels.settled();
  assert.ok(session.text("main.fol").startsWith('#question(marks: 3, class: "long")['));
  await toolbar.refresh();
  assert.deepEqual(toolbar.classes.find((c) => c.name === "long"), { name: "long", on: true });
  assert.equal(await toolbar.toggleClass("long"), true);
  await panels.settled();
  assert.ok(session.text("main.fol").startsWith("#question(marks: 3)["));
  toolbar.dispose();
});
