// The panels on the real addon (folio-node API 0.2.6): the acceptance
// exam opened from memory with an editing session and its panels on one
// build. The caret is put in a part of the first question; the inspector,
// style panel, completion, hover, insert menu and diagnostics answer from
// the compiler; the question's marks are set and an element inserted, each
// an undoable edit that the pages and the panels follow; and the switcher
// moves to the mark scheme.
//
//     node test/addon.mjs <path to folio.node> <exam directory>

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
for (const [path, disk] of all) {
  if (path === "folio.toml" || path === "folio.lock") continue;
  if (path.endsWith(".fol") || path.endsWith(".fsty")) project.setSource(path, readFileSync(disk, "utf8"));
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
await time("open and lay out", () => session.open(source));
await time("every panel", () => panels.refreshAll());
await panels.settled();

assert.deepEqual(panels.builds.variants, ["exam", "markscheme"]);
assert.ok(panels.insert.items.some((i) => i.name === "exam.question" || i.name === "question"), "the exam's elements");
console.log(`insert menu: ${panels.insert.items.length} elements`);
console.log(`diagnostics: ${JSON.stringify(panels.diagnostics.counts)}`);

const original = session.text(source);
const bytes = (s) => new TextEncoder().encode(s).length;
const at = bytes(original.slice(0, original.indexOf("Calculate her speed")));
await session.select(source, at, at);
await time("inspector and styles at the caret", () => panels.settled());
const found = panels.inspector.inspection;
const crumbs = [...found.ancestors, found.element].map((e) => e.name);
console.log(`breadcrumb: ${crumbs.join(" › ")}`);
assert.ok(crumbs.includes("exam.part") && crumbs.includes("exam.question"), crumbs.join(" "));
const question = found.ancestors.find((a) => a.name === "exam.question");
await panels.inspector.choose(question);
await panels.settled();
const marks = panels.inspector.inspection.fields.find((f) => f.name === "marks");
assert.equal(marks.written.text, "6");
assert.ok(panels.styles.styles.properties.length > 0);
console.log(`styles: ${panels.styles.styles.properties.length} properties, ${panels.styles.groups().length} groups set`);

const completion = await panels.core.complete(source, bytes(original.slice(0, original.indexOf("#question"))) + 3);
assert.ok(completion.items.some((i) => i.kind === "element"), "elements offered after `#qu`");
const hover = await panels.core.hover(source, bytes(original.slice(0, original.indexOf("#question"))) + 2);
assert.ok(hover && hover.text.length > 0, "hover over `question`");

await time("set the question's marks", () => panels.inspector.setField("marks", "7"));
await panels.settled();
assert.ok(session.text(source).includes("#question(marks: 7)["));
assert.equal(panels.inspector.inspection.fields.find((f) => f.name === "marks").written.text, "7");
await session.settled();
assert.ok(session.view().lists.length > 0);

const note = panels.insert.items.find((i) => /(^|\.)markscheme-note$/.test(i.name));
await session.select(source, at, at);
await time("insert an element", () => panels.insert.insert(note));
await panels.settled();
assert.ok(session.text(source).includes(`#${note.name}[]`), "inserted");

await time("switch to the mark scheme", () => panels.builds.choose({ variant: "markscheme" }));
await panels.settled();
assert.equal(build.variant, "markscheme");
await session.undo();
await session.undo();
await session.settled();
await panels.settled();
assert.equal(session.text(source), original, "undo takes the panels' edits back");
assert.deepEqual(failures, []);
console.log(`panels on ${source}: ${session.view().lists.length} pages of the mark scheme, ${panels.diagnostics.items.length} diagnostics`);
