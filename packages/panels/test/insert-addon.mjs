// The insert menu on the real addon (#160, API 0.2.34): on the acceptance
// lesson, each step control wraps the selection with steps that evaluate
// (`#uncover(on: "+-")[..]`), a pause, speaker notes and a live region
// stay in the slide the caret is in, a deck section goes after that slide,
// and a countdown and each input go beside the selection, never around
// it, since their component makes their body. After each, the slides
// build without an error; each is undone before the next. A second input
// of the same kind takes a name of its own; a quantity takes a selected
// number as its value; a drawing starts with a frame.
//
//     node test/insert-addon.mjs <path to folio.node> <lesson directory>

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
const read = (name) => readFileSync(all.find(([p]) => p === name)[1], "utf8");
const project = new Project(read("folio.toml"), null);
for (const [path, disk] of all) {
  if (path === "folio.toml") continue;
  if (path.endsWith(".fol") || path.endsWith(".fsty")) project.setSource(path, readFileSync(disk, "utf8"));
  else project.setFile(path, readFileSync(disk));
}

const build = { target: "pdf", variant: "slides", version: null };
const session = new EditorSession(addonCore(project, new Editor(), build));
const failures = [];
session.onError = (e) => failures.push(e);
const panels = new Panels(session, addonPanelsCore(project), build, { checkDelay: 0, caretDelay: 0 });
panels.subscribe((e) => { if (e.kind === "error") failures.push(e.error); });
await session.open(source);
await panels.refreshAll();
await panels.settled();
const errors = () => panels.diagnostics.items.filter((d) => d.severity === "error").map((d) => d.message);
assert.deepEqual(errors(), [], "the lesson builds");

const original = session.text(source);
const bytes = (s) => Buffer.byteLength(s);
const word = "Resolve a launch velocity";
const wordAt = bytes(original.slice(0, original.indexOf(word)));
const item = (label) => {
  const found = panels.insert.items.find((i) => i.label === label);
  assert.ok(found, `the insert menu offers ${label}`);
  return found;
};
/** Inserts `label` with `word` selected (or the caret before it); the text that changed, the errors after. */
async function insert(label, select = true) {
  await session.select(source, wordAt, wordAt + (select ? bytes(word) : 0));
  assert.ok(await panels.insert.insert(item(label)), `${label} is inserted`);
  await session.settled();
  await panels.refreshAll();
  await panels.settled();
  const text = session.text(source);
  let start = 0;
  while (text[start] === original[start]) start++;
  let end = 0;
  while (end < text.length - start && text[text.length - 1 - end] === original[original.length - 1 - end]) end++;
  const found = { text, inserted: text.slice(start, text.length - end), at: start, errors: errors() };
  await session.undo();
  await session.settled();
  assert.equal(session.text(source), original, `${label} is undone`);
  return found;
}

// Step controls wrap the selection, from the next step.
for (const [label, steps] of [["uncover", "+-"], ["only", "+-"], ["alert", "+"]]) {
  const { text, errors: e } = await insert(label);
  assert.ok(text.includes(`#${label}(on: "${steps}")[${word}]`), `${label} wraps the selection`);
  assert.deepEqual(e, [], `${label} evaluates`);
}
{
  const { inserted, errors: e } = await insert("pause", false);
  assert.equal(inserted, "#pause()");
  assert.deepEqual(e, []);
}

// Blocks stay in the slide the caret is in, the last block of it here.
const slideEnd = original.indexOf("\n]", original.indexOf(word));
const lastLine = original.slice(original.lastIndexOf("\n", slideEnd - 1) + 1, slideEnd);
for (const [label, call] of [["speaker", "#speaker[]"], ["live", "#live(func: () => [])[]"]]) {
  const { text, errors: e } = await insert(label, false);
  assert.ok(text.includes(`${lastLine}\n\n  ${call}\n]`), `${label} is in the slide`);
  assert.deepEqual(e, [], `${label} evaluates`);
}

// A deck section after the slide, at the top level.
{
  const { text, errors: e } = await insert("Deck section", false);
  assert.ok(text.includes(`${lastLine}\n]\n\n#heading[Section title]\n\n`), "after the slide");
  assert.deepEqual(e, []);
}

// A countdown and the inputs beside the selection, which stays text.
for (const label of ["Countdown", "Slider", "Stepper", "Toggle", "Choice", "Button"]) {
  const { text, inserted, errors: e } = await insert(label);
  assert.ok(text.includes(`${word} #`), `${label} goes after the selection: ${JSON.stringify(inserted)}`);
  assert.ok(inserted.endsWith(")[]"), `${label} gives no body: ${JSON.stringify(inserted)}`);
  assert.deepEqual(e, [], `${label} evaluates`);
}

// A quantity: a selected number becomes its value, the unit selected;
// with no number, `1` is selected.
{
  const numberAt = bytes(original.slice(0, original.indexOf("at 40°") + 3));
  await session.select(source, numberAt, numberAt + 2);
  assert.ok(await panels.insert.insert(item("Quantity")));
  await session.settled();
  const text = session.text(source);
  assert.ok(text.includes('at #qty(40, "m")°'), "the number is its value");
  const sel = session.range();
  assert.equal(Buffer.from(text).subarray(sel.start, sel.end).toString(), "m", "the unit is selected");
  await session.undo();
  await session.settled();
  assert.equal(session.text(source), original);
  const { inserted, errors: e } = await insert("Quantity", false);
  assert.equal(inserted, '#qty(1, "m")');
  assert.deepEqual(e, [], "a quantity evaluates");
}

// A drawing starts with a frame to draw in, and builds.
{
  const { inserted, errors: e } = await insert("draw", false);
  assert.ok(inserted.includes('#draw[\n') && inserted.includes('#shape(rect((0, 0), (8, 5)))'), JSON.stringify(inserted));
  assert.deepEqual(e, [], "a drawing evaluates");
}

// Beside a star that is a character, which is escaped, the caret goes where
// it goes elsewhere (#2083).
for (const [label, head] of [["pause", "#pause("], ["Slider", "#"]]) {
  const places = [];
  for (const beside of ["ab", "a*b"]) {
    await session.edit(source, "Edit", [{ op: "editSource", range: { start: wordAt, end: wordAt }, text: `${beside} ` }]);
    const at = wordAt + beside.length - 1;
    await session.select(source, at, at);
    assert.ok(await panels.insert.insert(item(label)), `${label} beside ${beside}`);
    const text = session.text(source);
    const call = bytes(text.slice(0, text.indexOf(head, original.indexOf(word))));
    places.push([session.anchor.offset - call, session.focus.offset - call]);
    await session.undo();
    await session.undo();
    await session.settled();
    assert.equal(session.text(source), original);
  }
  assert.deepEqual(places[1], places[0], `the caret in ${label}`);
}

// The same input twice in one slide: the second takes a name of its own.
{
  for (let n = 0; n < 2; n++) {
    await session.select(source, wordAt, wordAt);
    assert.ok(await panels.insert.insert(item("Slider")), "a slider is inserted");
    await session.settled();
  }
  await panels.refreshAll();
  await panels.settled();
  const text = session.text(source);
  assert.ok(text.includes('"value"') && text.includes('"value-2"'), "named apart");
  assert.deepEqual(errors(), [], "two sliders evaluate");
  await session.undo();
  await session.undo();
  await session.settled();
  assert.equal(session.text(source), original, "both undone");
}

assert.deepEqual(failures, []);
console.log("insert menu: step controls, notes, sections, countdowns and inputs");
