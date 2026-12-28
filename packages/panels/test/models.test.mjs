// The panels' headless models on a stand-in core (`toy.mjs`): the variant
// switcher, diagnostics, inspector, style panel, insert menu and step
// strip, kept in step with an `EditorSession` of @folio/editor.

import { afterEach, test } from "node:test";
import assert from "node:assert/strict";

import { EditorSession } from "@folio/editor";
import { blockEnd, byteOfPlace, callText, Panels, placeholder, sourceText, uniqueNames } from "../src/index.ts";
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
  // A required content field's placeholder is no place for the caret: the body is.
  assert.deepEqual(callText({ name: "box", required: [{ name: "title", type: "content" }], body: "blocks" }),
    { text: "#box(title: [])[]", caret: 16 });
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
  // The last block of the question's body: the part stays in it, a blank
  // line before it.
  await session.select("main.fol", offset(MAIN, "Find"), offset(MAIN, "Find"));
  const part = panels.insert.items.find((i) => i.name === "part");
  await panels.insert.insert(part);
  assert.ok(session.text("main.fol").includes("].]\n\n#part[]\n]\n\nA TODO"), session.text("main.fol"));
});

test("the step strip lists a deck's slides and steps", async () => {
  const deck = "#slide[One]\n\n#slide[Two]\n";
  const { panels, events } = await setup({ "main.fol": deck });
  const slides = panels.steps.slides();
  assert.deepEqual(slides.map((s) => [s.title, s.pages.map((p) => p.label)]), [["Slide 1", ["1a", "1b"]], ["Slide 2", ["2a", "2b"]]]);
  // The toy editor lays out one page, which matches no page of two slides.
  assert.equal(panels.steps.current, null);
  const before = events.length;
  panels.steps.choose(3);
  assert.equal(events.length, before, "no page is shown that the layout cannot match");
  // One slide on one page, as a PDF build's editor lays it out: its last step.
  const one = await setup({ "main.fol": "#slide[One]\n" });
  assert.equal(one.panels.steps.current, 1);
  one.panels.steps.choose(0);
  assert.deepEqual(one.events.at(-1), { kind: "page", index: 0 });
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

test("a field given by position is set where it stands, not removed by name", async () => {
  const { session, panels } = await setup();
  await session.select("main.fol", 1, 1);
  await panels.settled();
  const found = panels.inspector.inspection;
  const marks = found.fields.find((f) => f.name === "marks");
  panels.inspector.inspection = {
    ...found, fields: found.fields.map((f) => (f === marks ? { ...f, written: { ...f.written, positional: true } } : f)),
  };
  assert.equal(panels.inspector.byPosition("marks"), true);
  assert.equal(await panels.inspector.removeField("marks"), false);
  assert.equal(session.text("main.fol"), MAIN);
  // `setField` replaces a value given by position where it stands (the
  // toy core writes it by name).
  assert.equal(await panels.inspector.setField("marks", "9"), true);
});

/** The toy core with forms and menu entries, as API 0.2.11 answers them. */
async function setupWithForms() {
  const files = { "main.fol": MAIN, "main.fsty": "question { space-before: 6pt; }\n" };
  const { editing, panels: toy } = toyPanels(files);
  const core = Object.assign(Object.create(toy), {
    async inspectorForm(build, path, byte, end, lang) {
      const found = await toy.inspect(build, path, byte, end);
      if (!found) return null;
      return {
        fields: found.fields.filter((f) => f.type !== "universal").map((f) => ({
          name: f.name,
          label: f.name === "marks" ? (lang === "pl" ? "Punkty" : "Marks") : f.name,
          help: null,
          widget: f.name === "marks"
            ? { kind: "number", spinner: true, min: 0, max: null, step: 1 }
            : f.type.startsWith("choice") ? { kind: "choice", choices: ["top", "bottom"] } : { kind: "source" },
          type: f.type,
          default: f.default,
          required: f.required,
          written: f.written,
        })),
        handles: [],
        grid: null,
      };
    },
    insertMenu(lang) {
      return [{
        label: lang === "pl" ? "Zadanie z częściami" : "Question with parts",
        detail: "component `exam`",
        entry: "question-with-parts",
        element: "question",
        kind: "block",
        fields: [["marks", "1"]],
        body: "\n  Question text.\n  #part(marks: 1)[]\n",
        required: [{ name: "marks", type: "int" }],
        shape: "blocks",
      }, ...toy.insertable().map((i) => ({
        label: i.name, detail: i.detail, entry: null, element: i.name, kind: i.kind,
        fields: i.required.map((f) => [f.name, placeholder(f.type)]), body: i.body === "none" ? null : "",
        required: i.required, shape: i.body,
      }))];
    },
  });
  const session = new EditorSession(editing);
  session.onError = (e) => errors.push(e);
  const panels = new Panels(session, core, { variant: "paper" }, { checkDelay: 0, caretDelay: 0, lang: "pl" });
  panels.subscribe((e) => {
    if (e.kind === "error") errors.push(e.error);
  });
  await session.open("main.fol");
  await panels.refreshAll();
  await panels.settled();
  return { session, panels };
}

test("steps asked for before the caret moved are made one on the other, on their element", async () => {
  const { session, panels } = await setupWithForms();
  await session.select("main.fol", 1, 1);
  await panels.settled();
  const text = session.text("main.fol");
  const steps = [panels.inspector.step("marks", 1), panels.inspector.step("marks", 1)];
  const at = new TextEncoder().encode(text.slice(0, text.indexOf("Find"))).length;
  await session.select("main.fol", at, at);
  assert.deepEqual(await Promise.all(steps), [true, true]);
  await panels.settled();
  assert.ok(session.text("main.fol").startsWith("#question(marks: 5)["), session.text("main.fol"));
  assert.equal(panels.inspector.inspection.element.name, "part");
});

test("the inspector's form: a marks spinner, inputs written as source", async () => {
  const { session, panels } = await setupWithForms();
  await session.select("main.fol", 1, 1);
  await panels.settled();
  const marks = panels.inspector.field("marks");
  assert.equal(marks.label, "Punkty");
  assert.equal(marks.widget.kind, "number");
  assert.equal(await panels.inspector.step("marks", 1), true);
  assert.ok(session.text("main.fol").startsWith("#question(marks: 4)["));
  assert.equal(await panels.inspector.step("marks", -1), true);
  assert.ok(session.text("main.fol").startsWith("#question(marks: 3)["));
  // Typed input on the spinner's steps, never below its least value.
  assert.equal(await panels.inspector.setInput("marks", "-2"), true);
  assert.ok(session.text("main.fol").startsWith("#question(marks: 0)["), session.text("main.fol"));
  assert.equal(await panels.inspector.setInput("marks", "x"), false);
  // A choice is written as a string; one it does not offer is refused.
  assert.equal(await panels.inspector.setInput("placement", "bottom"), true);
  assert.ok(session.text("main.fol").includes('placement: "bottom"'), session.text("main.fol"));
  assert.equal(await panels.inspector.setInput("placement", "middle"), false);
  // An empty input removes the field.
  assert.equal(await panels.inspector.setInput("placement", ""), true);
  assert.ok(!session.text("main.fol").includes("placement"));
});

test("the insert menu's entries insert their calls, indented, the placeholder text selected", async () => {
  const { session, panels } = await setupWithForms();
  assert.equal(panels.insert.items[0].label, "Zadanie z częściami");
  panels.insert.setQuery("zadanie");
  assert.deepEqual(panels.insert.filtered().map((i) => i.entry), ["question-with-parts"]);
  await session.select("main.fol", offset(MAIN, "TODO"), offset(MAIN, "TODO"));
  assert.equal(await panels.insert.insert(panels.insert.items[0]), true);
  await panels.settled();
  assert.equal(
    session.text("main.fol"),
    MAIN + "\n#question(marks: 1)[\n  Question text.\n  #part(marks: 1)[]\n]\n",
  );
  const { offset: start } = session.focus;
  const range = session.range();
  assert.equal(session.text("main.fol").slice(range.start, range.end), "Question text.");
  assert.ok(start >= range.start);
  assert.equal(session.state("main.fol").undoLabel, "Insert Zadanie z częściami");
});

test("what is typed while an item is inserted goes where the caret is put", async () => {
  const { session, panels } = await setupWithForms();
  const table = {
    name: "grid", label: "Table", detail: "built in", kind: "block", required: [], body: "blocks", entry: null,
    fields: [], text: "\n|   |   |\n|   |   |\n", caret: 3, wraps: false, source: null,
  };
  await session.select("main.fol", offset(MAIN, "TODO"), offset(MAIN, "TODO"));
  const { edit } = session;
  let typed;
  // A key pressed as soon as the edit is asked for, before it is made.
  session.edit = (...args) => {
    const made = edit.apply(session, args);
    typed = session.insertText("5 m/s");
    return made;
  };
  assert.equal(await panels.insert.insert(table), true);
  await typed;
  await panels.settled();
  assert.equal(session.text("main.fol"), MAIN + "\n#grid[\n| 5 m/s  |   |\n|   |   |\n]\n");
});

test("definitions, renames across files and Edit source go through the session", async () => {
  const files = { "main.fol": "See @intro.\n", "intro.fol": "= Intro <intro>\n" };
  const { session, panels, core, events } = await setup(files);
  // A core before API 0.2.13 answers none of them.
  assert.equal(await panels.goToDefinition("main.fol", 6), false);
  assert.equal(await panels.editSource(0, 1, 1), null);
  assert.deepEqual(await panels.rename("main.fol", 6, "start"), { error: "this core cannot rename labels" });

  const place = (path, needle, n) => ({ path, range: { start: offset(files[path], needle), end: offset(files[path], needle) + n } });
  core.definition = (path, byte) => (byte === 6 ? [{ kind: "source", ...place("intro.fol", "intro>", 5) }]
    : byte === 0 ? [{ kind: "schema", name: "exam.question", text: "# `exam.question`" }] : []);
  core.sourceAt = (build, page) => (page === 0
    ? { class: "instance", node: place("main.fol", "@", 6), call: null, definition: null, jump: place("intro.fol", "Intro", 5) }
    : null);
  core.rename = (path, byte, to) => {
    if (to === "taken") throw new Error("the label `taken` is already used at intro.fol:2");
    return {
      from: "intro", to, files: [
        { path: "intro.fol", edits: [{ range: place("intro.fol", "intro>", 5).range, text: to }] },
        { path: "main.fol", edits: [{ range: place("main.fol", "intro.", 5).range, text: to }] },
      ],
    };
  };

  assert.equal(await panels.goToDefinition("main.fol", 6), true);
  assert.equal(await panels.goToDefinition("main.fol", 0), true);
  assert.equal(await panels.goToDefinition("main.fol", 3), false);
  assert.deepEqual(events.splice(0), [
    { kind: "reveal", ...place("intro.fol", "intro>", 5) },
    { kind: "schema", name: "exam.question", text: "# `exam.question`" },
  ]);

  const found = await panels.editSource(0, 10, 10);
  assert.equal(found.class, "instance");
  assert.equal(await panels.editSource(1, 10, 10), null);
  assert.deepEqual(events.splice(0), [{ kind: "reveal", ...place("intro.fol", "Intro", 5) }]);

  const refused = await panels.rename("main.fol", 6, "taken");
  assert.match(refused.error, /already used/);
  errors.splice(0); // the refusal is reported as an error event too
  assert.deepEqual(await panels.rename("main.fol", 6, "start"), { files: ["intro.fol", "main.fol"] });
  await session.settled();
  assert.equal(session.text("main.fol"), "See @start.\n");
  assert.equal(session.text("intro.fol"), "= Intro <start>\n");
  assert.equal(session.state("main.fol").undoLabel, "Rename intro to start");

  // A file that cannot open stops the rename before anything changes.
  core.rename = (path, byte, to) => ({
    from: "start", to, files: [
      { path: "main.fol", edits: [{ range: { start: 5, end: 10 }, text: to }] },
      { path: "missing.fol", edits: [{ range: { start: 0, end: 1 }, text: to }] },
    ],
  });
  const partial = await panels.rename("main.fol", 6, "again");
  assert.match(partial.error, /missing\.fol did not open/);
  errors.splice(0);
  await session.settled();
  assert.equal(session.text("main.fol"), "See @start.\n");
  assert.equal(session.state("main.fol").undoLabel, "Rename intro to start");
});

test("a block goes after the caret's block, in the body that holds it", () => {
  const text = "#slide[\n  First.\n\n  - One\n  - Two\n]\n\n#slide[\n  Next #alert(\"2\")[inline] text.\n]\n";
  const at = (s) => text.indexOf(s);
  // A blank line ends the block.
  assert.deepEqual(blockEnd(text, at("First")), { at: at("First.") + 6, closes: false, own: false, passed: null });
  // The last block of a slide: before the line of its `]`.
  assert.deepEqual(blockEnd(text, at("One")), { at: at("Two") + 3, closes: true, own: false, passed: null });
  // An inline body's `]` closes no block, even with the caret in it.
  assert.deepEqual(blockEnd(text, at("inline")), { at: at("text.") + 5, closes: true, own: false, passed: null });
  // A slide after the top-level block the caret is in.
  assert.deepEqual(blockEnd(text, at("One"), true), { at: at("]\n\n#slide") + 1, closes: false, own: false, passed: null });
  assert.deepEqual(blockEnd(text, at("Next"), true), { at: text.length, closes: false, own: false, passed: null });
  // Brackets in raw text, strings, maths, comments and escapes close nothing.
  const tricky = '#slide[\n  `]` and #f("]") and $x in [0, 1)$ // ]\n  /* ] */ \\] here.\n\n  Last.\n]\n';
  assert.deepEqual(blockEnd(tricky, tricky.indexOf("and")), { at: tricky.indexOf("here.") + 5, closes: false, own: false, passed: null });
  assert.deepEqual(blockEnd(tricky, tricky.indexOf("Last")), { at: tricky.indexOf("Last.") + 5, closes: true, own: false, passed: null });
  // A body closed on its last line: before its `]`, which then needs a line of its own.
  const same = "#slide[\n  One.\n\n  Two.]\n\n#slide[Three.]\n";
  assert.deepEqual(blockEnd(same, same.indexOf("Two")), { at: same.indexOf("Two.") + 4, closes: true, own: true, passed: null });
  // Parentheses in prose, and maths with a bracket, leave the slide open.
  const prose = "#slide[\n  Find $v$ (for $t in [0, 1)$).\n]\n";
  assert.deepEqual(blockEnd(prose, prose.indexOf("Find")), { at: prose.indexOf(").") + 2, closes: true, own: false, passed: null });
  // A body in a call's arguments leaves the call's own body to it.
  const args = '#slide(title: [A (b])[\n  One.\n]\n';
  assert.deepEqual(blockEnd(args, args.indexOf("One")), { at: args.indexOf("One.") + 4, closes: true, own: false, passed: null });
  // Strings in code lines and code blocks, a blank line among a call's
  // arguments and a line break's backslash.
  const code = '#slide[\n  #let unit = "]"\n  #{ "[" }\n  One.\n\n  Two.\n]\n';
  assert.deepEqual(blockEnd(code, code.indexOf("One")), { at: code.indexOf("One.") + 4, closes: false, own: false, passed: null });
  assert.deepEqual(blockEnd(code, code.indexOf("Two")), { at: code.indexOf("Two.") + 4, closes: true, own: false, passed: null });
  const argsBlank = '#figure(\n  caption: [Path],\n\n  alt: "x",\n)[Body]\n\nNext.\n';
  assert.deepEqual(blockEnd(argsBlank, argsBlank.indexOf("Path")),
    { at: argsBlank.indexOf("[Body]") + 6, closes: false, own: false, passed: null });
  const broken = "Line one \\\n\nNext para.\n";
  assert.deepEqual(blockEnd(broken, 0), { at: broken.indexOf("\n"), closes: false, own: false, passed: null });
  // A slide written on one line still holds the block.
  const oneLine = "#slide[= Kinematics]\n\nNext.\n";
  assert.deepEqual(blockEnd(oneLine, 8), { at: oneLine.indexOf("]"), closes: true, own: true, passed: null });
  // Never inside a call of the element inserted: after it, at the indentation of its `]`.
  const exam = "#question[\n  #part[\n    A.\n  ]\n]\n\nNext.\n";
  assert.deepEqual(blockEnd(exam, exam.indexOf("A."), false, "part"),
    { at: exam.indexOf("  ]") + 3, closes: true, own: false, passed: exam.indexOf("  ]") + 2 });
  // A slide after the slide the caret is in, in the body around that slide.
  const wrapped = '#in-variant("slides")[\n  #slide[\n    One.\n  ]\n]\n';
  assert.deepEqual(blockEnd(wrapped, wrapped.indexOf("One"), true, "slide"),
    { at: wrapped.indexOf("  ]") + 3, closes: true, own: false, passed: wrapped.indexOf("  ]") + 2 });
  const out = blockEnd(exam, exam.indexOf("A."), false, "exam.question");
  assert.deepEqual(out, { at: exam.indexOf("]\n\nNext") + 1, closes: false, own: false, passed: exam.indexOf("]\n\nNext") });
});

test("an input's name is one the file does not write yet", () => {
  const fields = [["name", '"value"'], ["min", "0"]];
  assert.deepEqual(uniqueNames("Nothing.", fields), fields);
  assert.deepEqual(uniqueNames('#slider("value")\n#slider("value-2")', fields), [["name", '"value-3"'], ["min", "0"]]);
  // A placeholder is left as it is.
  assert.deepEqual(uniqueNames('#f("")', [["name", '""']]), [["name", '""']]);
  // Only a `name` given as a string.
  assert.deepEqual(uniqueNames('"x"', [["label", '"x"'], ["name", "x"]]), [["label", '"x"'], ["name", "x"]]);
});

test("a quantity's source takes a selected number as its value", () => {
  const source = '#qty({value}, "m")';
  assert.deepEqual(sourceText(source, ""), { text: '#qty(1, "m")', caret: [5, 6], replaces: false });
  assert.deepEqual(sourceText(source, "speed"), { text: '#qty(1, "m")', caret: [5, 6], replaces: false });
  assert.deepEqual(sourceText(source, " 9,81 "), { text: '#qty(9.81, "m")', caret: [12, 13], replaces: true });
  assert.deepEqual(sourceText(source, "1,000"), { text: '#qty(1, "m")', caret: [5, 6], replaces: false });
  assert.deepEqual(sourceText(source, "-1.5e3"), { text: '#qty(-1.5e3, "m")', caret: [14, 15], replaces: true });
});
