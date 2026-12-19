// The panels' headless models on a stand-in core (`toy.mjs`): the variant
// switcher, diagnostics, inspector, style panel, insert menu and step
// strip, kept in step with an `EditorSession` of @folio/editor.

import { afterEach, test } from "node:test";
import assert from "node:assert/strict";

import { EditorSession } from "@folio/editor";
import { byteOfPlace, callText, Panels, placeholder } from "../src/index.ts";
import { toyPanels } from "./toy.mjs";

const MAIN = "#question(marks: 3)[\n#part[Find the force.]\n]\n\nA TODO here.\n";

const errors = [];
afterEach(() => {
  const failures = errors.splice(0);
  assert.deepEqual(failures, [], "no call failed");
});

async function setup(files = { "main.fol": MAIN, "main.fsty": "question { space-before: 6pt; }\n" }) {
  const { editing, panels: core } = toyPanels(files);
  const session = new EditorSession(editing);
  session.onError = (e) => errors.push(e);
  const build = { variant: "paper" };
  const panels = new Panels(session, core, build, { checkDelay: 0, caretDelay: 0 });
  const events = [];
  panels.subscribe((e) => {
    if (e.kind === "error") errors.push(e.error);
    else events.push(e);
  });
  await session.open("main.fol");
  await panels.refreshAll();
  await panels.settled();
  return { session, panels, core, editing, build, events };
}

const offset = (text, needle) => new TextEncoder().encode(text.slice(0, text.indexOf(needle))).length;

test("placeholders and the text of a call", () => {
  assert.equal(placeholder("int"), "0");
  assert.equal(placeholder('choice("top", "bottom")'), '"top"');
  assert.equal(placeholder("array of str"), "()");
  assert.equal(placeholder("element"), "none");
  assert.deepEqual(callText({ name: "question", required: [{ name: "marks", type: "int" }], body: "blocks" }),
    { text: "#question(marks: 0)[]", caret: 20 });
  assert.deepEqual(callText({ name: "strong", required: [], body: "inline" }), { text: "#strong[]", caret: 8 });
  assert.deepEqual(callText({ name: "pagebreak", required: [], body: "none" }), { text: "#pagebreak()", caret: 12 });
});

test("the switcher lists the builds and edits the one chosen", async () => {
  const { panels, core, editing, build } = await setup();
  assert.deepEqual(panels.builds.variants, ["paper", "scheme"]);
  assert.deepEqual(panels.builds.targets("paper"), ["pdf", "docx"]);
  assert.deepEqual(panels.builds.current, { variant: "paper", target: "pdf", version: null });
  assert.equal(panels.diagnostics.counts.errors, 0);
  const layouts = editing.calls.filter(([c]) => c === "layout").length;
  await panels.builds.choose({ variant: "scheme" });
  await panels.settled();
  // The same object the editing core lays out, changed in place.
  assert.equal(build.variant, "scheme");
  assert.ok(editing.calls.filter(([c]) => c === "layout").length > layouts, "laid out again");
  assert.ok(core.calls.some(([c, v]) => c === "check" && v === "scheme"));
  assert.equal(panels.diagnostics.counts.errors, 1);
  assert.equal(panels.styles.styles.properties[0].value, "9pt");
});

test("diagnostics follow the text and reveal where they point", async () => {
  const { session, panels, events } = await setup();
  assert.equal(panels.diagnostics.items.length, 1);
  const end = new TextEncoder().encode(MAIN).length - 1;
  await session.select("main.fol", end, end);
  await session.insertText(" TODO");
  await session.settled();
  await panels.settled();
  assert.equal(panels.diagnostics.counts.warnings, 2);
  assert.deepEqual([...panels.diagnostics.byFile().keys()], ["main.fol"]);
  const first = panels.diagnostics.items[0];
  await panels.diagnostics.reveal(first);
  assert.deepEqual(events.at(-1), { kind: "reveal", path: "main.fol", range: first.location.bytes });
  const range = session.range();
  assert.deepEqual([range.start, range.end], [first.location.bytes.start, first.location.bytes.end]);
});

test("a diagnostic's bytes in the file are taken to the text by line and column", async () => {
  // The file on disk starts with a byte order mark the text leaves out.
  const text = "Zażółć\r\nB TODO.\n";
  const { session, panels } = await setup({ "main.fol": "Intro.\n", "bom.fol": text });
  await panels.diagnostics.refresh();
  const [inFile] = panels.diagnostics.of("bom.fol");
  assert.equal(inFile.location.bytes.start, offset(text, "TODO") + 3, "not loaded: as the file counts");
  await session.load("bom.fol");
  await panels.diagnostics.refresh();
  const [inText] = panels.diagnostics.of("bom.fol");
  assert.deepEqual(inText.location.bytes, { start: offset(text, "TODO"), end: offset(text, "TODO") + 4 });
});

test("places by line and column", () => {
  const text = "ab\r\nżó\u2028x😀y\n";
  assert.equal(byteOfPlace(text, { line: 1, column: 1 }), 0);
  assert.equal(byteOfPlace(text, { line: 2, column: 2 }), offset(text, "ó"));
  assert.equal(byteOfPlace(text, { line: 2, column: 9 }), offset(text, "\u2028"));
  assert.equal(byteOfPlace(text, { line: 3, column: 3 }), offset(text, "y"));
  assert.equal(byteOfPlace(text, { line: 9, column: 1 }), new TextEncoder().encode(text).length);
});

test("the inspector follows the caret and pins an element of the breadcrumb", async () => {
  const { session, panels } = await setup();
  await session.select("main.fol", offset(MAIN, "Find"), offset(MAIN, "Find"));
  await panels.settled();
  const found = panels.inspector.inspection;
  assert.equal(found.element.name, "part");
  assert.deepEqual(found.ancestors.map((a) => a.name), ["question"]);
  // Pinning the question inspects it, and styles follow.
  await panels.inspector.choose(found.ancestors[0]);
  await panels.settled();
  assert.equal(panels.inspector.inspection.element.name, "question");
  assert.equal(panels.styles.styles.element.name, "question");
  // A move inside the question keeps the pin; one out of it drops it.
  await session.move("right");
  await panels.settled();
  assert.equal(panels.inspector.inspection.element.name, "question");
  await session.move("documentEnd");
  await panels.settled();
  assert.equal(panels.inspector.pinned, null);
  assert.equal(panels.inspector.inspection, null);
});

test("the inspector sets fields and classes as undoable edits", async () => {
  const { session, panels } = await setup();
  await session.select("main.fol", offset(MAIN, "Find"), offset(MAIN, "Find"));
  await panels.settled();
  await panels.inspector.choose(panels.inspector.inspection.ancestors[0]);
  assert.equal(await panels.inspector.setField("marks", "5"), true);
  await panels.settled();
  assert.ok(session.text("main.fol").startsWith("#question(marks: 5)["));
  assert.equal(panels.inspector.inspection.fields.find((f) => f.name === "marks").written.text, "5");
  assert.equal(await panels.inspector.setClasses(["wide", "tight"]), true);
  await panels.settled();
  assert.ok(session.text("main.fol").startsWith('#question(marks: 5, class: "wide tight")['));
  assert.deepEqual(panels.inspector.inspection.classes, ["wide", "tight"]);
  assert.equal(session.state("main.fol").undoLabel, "Set classes");
  await session.undo();
  await session.undo();
  await panels.settled();
  assert.equal(session.text("main.fol"), MAIN);
  assert.equal(panels.inspector.inspection.fields.find((f) => f.name === "marks").written.text, "3");
  // An element written as markup has no node: nothing is made.
  panels.inspector.inspection = { ...panels.inspector.inspection, element: { ...panels.inspector.inspection.element, node: null } };
  assert.equal(await panels.inspector.removeField("marks"), false);
});

test("the style panel groups and filters the computed style and reveals declarations", async () => {
  const { session, panels, events } = await setup();
  await session.select("main.fol", 1, 1);
  await panels.settled();
  assert.deepEqual(panels.styles.groups().map((g) => g.group), ["spacing"]);
  panels.styles.setFilter({ declaredOnly: false });
  assert.deepEqual(panels.styles.groups().map((g) => [g.group, g.properties.length]), [["spacing", 2], ["font", 1]]);
  panels.styles.setFilter({ query: "WEIGHT" });
  assert.deepEqual(panels.styles.groups().map((g) => g.properties[0].name), ["font-weight"]);
  const prop = panels.styles.styles.properties[0];
  assert.equal(panels.styles.reveal(prop.declaration), true);
  assert.deepEqual(events.at(-1), { kind: "reveal", path: "main.fsty", range: { start: 0, end: 18 } });
  // The base sheet's declaration is in no file.
  assert.equal(panels.styles.reveal(prop.overridden[0]), false);
});

test("the insert menu filters and inserts blocks after the caret's block, inline elements around the selection", async () => {
  const { session, panels } = await setup();
  assert.deepEqual(panels.insert.groups().map((g) => g.detail), ["component `exam`", "built in"]);
  assert.deepEqual(panels.insert.groups()[1].items.map((i) => i.name), ["strong"]);
  panels.insert.setQuery("str");
  assert.deepEqual(panels.insert.filtered().map((i) => i.name), ["strong"]);
  panels.insert.setQuery("ar");
  assert.deepEqual(panels.insert.filtered().map((i) => i.name), ["part"]);
  const question = panels.insert.items.find((i) => i.name === "question");
  // In the middle of "A TODO here.": the question goes after that block.
  await session.select("main.fol", offset(MAIN, "TODO"), offset(MAIN, "TODO"));
  assert.equal(await panels.insert.insert(question), true);
  await panels.settled();
  assert.equal(session.text("main.fol"), MAIN + "\n#question(marks: 0)[]\n");
  const caret = session.focus.offset;
  assert.equal(session.text("main.fol").slice(caret - 1, caret + 1), "[]");
  assert.equal(session.state("main.fol").undoLabel, "Insert question");
  // A selection wrapped in an inline element.
  const text = session.text("main.fol");
  await session.select("main.fol", offset(text, "force"), offset(text, "force") + 5);
  const strong = panels.insert.items.find((i) => i.name === "strong");
  assert.equal(await panels.insert.insert(strong), true);
  assert.ok(session.text("main.fol").includes("Find the #strong[force]."));
  // With a required field, written with its placeholder.
  const t2 = session.text("main.fol");
  await session.select("main.fol", offset(t2, "Find"), offset(t2, "Find") + 4);
  const link = panels.insert.items.find((i) => i.name === "link");
  assert.equal(await panels.insert.insert(link), true);
  assert.ok(session.text("main.fol").includes('#link(href: "")[Find] the'), session.text("main.fol"));
  // Before a blank line: a blank line on each side.
  await session.select("main.fol", offset(MAIN, "Find"), offset(MAIN, "Find"));
  const part = panels.insert.items.find((i) => i.name === "part");
  await panels.insert.insert(part);
  assert.ok(session.text("main.fol").includes("]\n\n#part[]\n\nA TODO"));
});

test("the step strip lists a deck's slides and steps", async () => {
  const deck = "#slide[One]\n\n#slide[Two]\n";
  const { panels, events } = await setup({ "main.fol": deck });
  const slides = panels.steps.slides();
  assert.deepEqual(slides.map((s) => [s.title, s.pages.map((p) => p.label)]), [["Slide 1", ["1a", "1b"]], ["Slide 2", ["2a", "2b"]]]);
  assert.equal(panels.steps.current, 0);
  panels.steps.choose(3);
  assert.deepEqual(events.at(-1), { kind: "page", index: 3 });
  const plain = await setup();
  assert.deepEqual(plain.panels.steps.slides(), []);
});

test("answers that a later request overtook are dropped", async () => {
  const { session, panels, core } = await setup();
  // The first inspection answers last.
  core.delays.push(40, 0);
  const at = offset(MAIN, "Find");
  await session.select("main.fol", at, at);
  const slow = panels.inspector.refresh();
  await session.select("main.fol", 1, 1);
  await panels.inspector.refresh();
  await slow;
  assert.equal(panels.inspector.inspection.element.name, "question");
});

test("edits against an older text move through edits made since, and are refused where they overlap them", async () => {
  const { session } = await setup();
  const old = session.text("main.fol");
  // Elsewhere: a heading at the start.
  await session.edit("main.fol", "Elsewhere", [{ op: "editSource", range: { start: 0, end: 0 }, text: "= T\n\n" }]);
  // Against the old text: "!" after "TODO", which moved by five bytes.
  const at = offset(old, "TODO") + 4;
  const event = await session.editAgainst("main.fol", old, "Edit source", [{ op: "editSource", range: { start: at, end: at }, text: "!" }]);
  assert.notEqual(event, null);
  assert.ok(session.text("main.fol").startsWith("= T\n\n#question"));
  assert.ok(session.text("main.fol").includes("A TODO! here."));
  // A range over what changed since is not made.
  const now = session.text("main.fol");
  await session.edit("main.fol", "Elsewhere", [{ op: "editSource", range: { start: offset(now, "here"), end: offset(now, "here") + 4 }, text: "XYZW" }]);
  const over = await session.editAgainst("main.fol", now, "Edit source", [{ op: "editSource", range: { start: offset(now, "here"), end: offset(now, "here") + 2 }, text: "" }]);
  assert.equal(over, null);
  assert.ok(session.text("main.fol").includes("A TODO! XYZW."));
});

test("typing in a source view makes one undo step per word", async () => {
  const { session } = await setup();
  const before = session.text("main.fol");
  let at = offset(before, "TODO") + 4;
  for (const ch of " big") {
    const against = session.text("main.fol");
    await session.editAgainst("main.fol", against, "Edit source", [{ op: "editSource", range: { start: at, end: at }, text: ch }]);
    at += 1;
  }
  assert.ok(session.text("main.fol").includes("A TODO big here."));
  await session.select("main.fol", at, at);
  await session.undo();
  assert.equal(session.text("main.fol"), before);
});

test("blocks go after the caret's block in a file with Windows line breaks", async () => {
  const crlf = "First para\r\ngoes on.\r\n\r\nSecond.\r\n";
  const { session, panels } = await setup({ "main.fol": crlf });
  await session.select("main.fol", 2, 2);
  const question = panels.insert.items.find((i) => i.name === "question");
  assert.equal(await panels.insert.insert(question), true);
  assert.equal(session.text("main.fol"), "First para\r\ngoes on.\r\n\r\n#question(marks: 0)[]\r\n\r\nSecond.\r\n");
});

test("a field given by position is not set or removed by name", async () => {
  const { session, panels } = await setup();
  await session.select("main.fol", 1, 1);
  await panels.settled();
  const found = panels.inspector.inspection;
  const marks = found.fields.find((f) => f.name === "marks");
  panels.inspector.inspection = {
    ...found, fields: found.fields.map((f) => (f === marks ? { ...f, written: { ...f.written, positional: true } } : f)),
  };
  assert.equal(panels.inspector.byPosition("marks"), true);
  assert.equal(await panels.inspector.setField("marks", "9"), false);
  assert.equal(await panels.inspector.removeField("marks"), false);
  assert.equal(session.text("main.fol"), MAIN);
});
