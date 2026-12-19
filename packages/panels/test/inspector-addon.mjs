// The inspector's forms and the insert menu on the real addon (folio-node
// API 0.2.11, #151): with the acceptance exam open in an editing session
// and its panels, a question with parts, a project's own example and a
// figure with an image are inserted from the menu, and their fields set
// through their forms (the marks by the spinner's step, the image's path
// given by position, the caption as markup), without writing source. Every
// build of the paper and its mark scheme then checks without errors, the
// pages follow, and undo takes every edit back.
//
//     node test/inspector-addon.mjs <path to folio.node> <exam directory>

import { createRequire } from "node:module";
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative, sep } from "node:path";
import assert from "node:assert/strict";

import { addonCore, EditorSession } from "@folio/editor";
import { addonPanelsCore, Panels } from "../src/index.ts";

const [addonPath, root] = process.argv.slice(2);
const { Project, Editor } = createRequire(import.meta.url)(addonPath);
const source = "main.fol";

function files(dir) {
  return readdirSync(dir).sort().flatMap((name) => {
    const path = join(dir, name);
    return statSync(path).isDirectory() ? files(path) : [path];
  });
}
const all = files(root).map((path) => [relative(root, path).split(sep).join("/"), path]);
const text = (name) => {
  const found = all.find(([p]) => p === name);
  return found ? readFileSync(found[1], "utf8") : null;
};
const project = new Project(text("folio.toml"), text("folio.lock"));
// The teacher's house style declares an example element, as a project may.
const DECL = '#element example(title: str = "Worked example") {\n  kind: block\n  body: blocks\n}\n\n';
for (const [path, disk] of all) {
  if (path === "folio.toml" || path === "folio.lock") continue;
  if (path === source) project.setSource(path, DECL + readFileSync(disk, "utf8"));
  else if (path.endsWith(".fol") || path.endsWith(".fsty")) project.setSource(path, readFileSync(disk, "utf8"));
  else project.setFile(path, readFileSync(disk));
}

const build = { target: "pdf", variant: "exam", version: null };
const session = new EditorSession(addonCore(project, new Editor(), build));
const failures = [];
session.onError = (e) => failures.push(e);
const panels = new Panels(session, addonPanelsCore(project), build, { checkDelay: 0, caretDelay: 0 });
panels.subscribe((e) => { if (e.kind === "error") failures.push(e.error); });
const time = async (label, f) => {
  const t = performance.now();
  const out = await f();
  console.log(`${label}: ${(performance.now() - t).toFixed(1)} ms`);
  return out;
};
await session.open(source);
await time("every panel", () => panels.refreshAll());
await panels.settled();

const bytes = (s) => new TextEncoder().encode(s).length;
const sliceBytes = (s, start, end) => new TextDecoder().decode(new TextEncoder().encode(s).slice(start, end));
const original = session.text(source);
const item = (pick) => {
  const found = panels.insert.items.find(pick);
  assert.ok(found, String(pick));
  return found;
};
/** Puts the caret at the start of `needle` (after `from`) and returns its byte. */
const caretAt = async (needle, from = 0) => {
  const t = session.text(source);
  const i = t.indexOf(needle, from);
  assert.ok(i >= 0, needle);
  await session.select(source, bytes(t.slice(0, i)), bytes(t.slice(0, i)));
  await panels.settled();
  return i;
};
/** Inspects the element whose call starts at `needle`, by its range in the breadcrumb or as the caret's own. */
const inspectCall = async (needle, from = 0) => {
  const i = await caretAt(needle, from);
  await session.select(source, bytes(session.text(source).slice(0, i)) + 2, bytes(session.text(source).slice(0, i)) + 2);
  await panels.settled();
  const start = bytes(session.text(source).slice(0, i)) + 1;
  const found = panels.inspector.inspection;
  const chain = [...found.ancestors, found.element];
  const element = chain.reverse().find((e) => e.range.start === start && e.node !== null);
  assert.ok(element, `a call at ${needle}`);
  if (element !== found.element) await panels.inspector.choose(element);
  await panels.settled();
  return panels.inspector;
};

// The exam's entries in the menu, labelled, before its elements.
const parts = item((i) => i.entry === "question-with-parts");
assert.equal(parts.label, "Question with parts");
console.log(`insert menu: ${panels.insert.items.length} items, ${panels.insert.items.filter((i) => i.entry).length} entries`);

// A question with two parts, after the first question.
await caretAt("<q:cyclist>");
await time("insert a question with parts", () => panels.insert.insert(parts));
const range = session.range();
assert.equal(sliceBytes(session.text(source), range.start, range.end), "Question text.", "the placeholder text is selected");
let t = session.text(source);
const question = t.indexOf("#question[\n  Question text.");
assert.ok(question > t.indexOf("<q:cyclist>"), "after the first question");

// The first part's marks, stepped up twice with the spinner.
const inspector = await inspectCall("#part(marks: 1)", question);
const marks = inspector.field("marks");
assert.equal(marks.label, "Marks");
assert.equal(marks.widget.kind, "number");
assert.equal(marks.widget.spinner, true);
await time("step the marks", () => inspector.step("marks", 1));
await inspector.step("marks", 1);
t = session.text(source);
assert.ok(t.slice(question).includes("#part(marks: 3)["), "stepped to 3");

// The project's own example, after the new question, then its title.
await caretAt("Question text.", question);
await panels.insert.insert(item((i) => i.name === "example" && i.detail === "this project"));
await (await inspectCall("#example")).setInput("title", "Stopping distance");
assert.ok(session.text(source).includes('#example(title: "Stopping distance")['));

// A figure after the example, an image in its body, then the image's path,
// its alt text and the figure's caption from their forms.
await caretAt("#example(");
await panels.insert.insert(item((i) => i.name === "figure" && i.entry === null));
const image = item((i) => i.name === "image" && i.entry === null);
assert.deepEqual(image.fields, [["path", '""']]);
// The path is asked for as the image is inserted, as a host asks for a file.
await panels.insert.insert({ ...image, fields: [["path", '"assets/sledge.svg"']] });
const imageForm = await inspectCall("#image(path:");
await imageForm.setInput("path", "assets/trace.png");
await imageForm.setInput("alt", "An oscilloscope trace.");
await (await inspectCall("#figure[#image(path:")).setInput("caption", "A second trace.");
t = session.text(source);
assert.ok(
  t.includes('#figure(caption: [A second trace.])[#image(path: "assets/trace.png", alt: "An oscilloscope trace.")]'),
  t.slice(t.indexOf("#figure(caption"), t.indexOf("#figure(caption") + 120),
);

// The paper's own figure: its caption, given by position, set in place.
await (await inspectCall('#figure[#image("assets/sledge')).setInput("caption", "The forces on the sledge.");
assert.ok(session.text(source).includes(")][The forces on the sledge.] <fig:sledge>"));

// Every build checks without errors; the pages follow.
for (const { target, variant, version } of project.builds()) {
  const checked = project.check(target, variant, version);
  const errors = JSON.parse(checked.diagnostics).filter((d) => d.severity === "error");
  assert.deepEqual(errors.map((d) => d.message), [], `${variant} ${target}`);
}
await session.settled();
assert.ok(session.view().lists.length > 0);
assert.deepEqual(failures, []);

// Undo takes every edit back.
while (session.state(source).undoLabel !== null) await session.undo();
await session.settled();
assert.equal(session.text(source), original, "undo takes the panels' edits back");
console.log("questions, an example and figures inserted and edited without source");
