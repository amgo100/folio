// The source pane's calls on the real addon (folio-node API 0.2.13, #157):
// with the acceptance exam open in an editing session and its panels,
// go-to-definition from a figure's reference reaches its label, a rename
// of the label changes it and every reference in one undo step, and *Edit
// source* from a point on the first page opens the place that made what
// is drawn there.
//
//     node test/source-addon.mjs <path to folio.node> <exam directory>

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
const events = [];
panels.subscribe((e) => { if (e.kind === "error") failures.push(e.error); else events.push(e); });
await session.open(source);
await panels.refreshAll();
await panels.settled();

const encoder = new TextEncoder();
const byteOf = (t, needle) => encoder.encode(t.slice(0, t.indexOf(needle))).length;
const sliceBytes = (t, start, end) => new TextDecoder().decode(encoder.encode(t).slice(start, end));
const original = session.text(source);

// Go-to-definition from `@fig:sledge` reaches the label where it is written.
assert.equal(await panels.goToDefinition(source, byteOf(original, "@fig:sledge") + 3), true);
let shown = events.splice(0).find((e) => e.kind === "reveal");
assert.equal(shown.path, source);
assert.equal(sliceBytes(original, shown.range.start, shown.range.end), "fig:sledge");
assert.ok(shown.range.start > byteOf(original, "@fig:sledge"), "the label is written after its reference");

// A component's element: its schema page.
assert.equal(await panels.goToDefinition(source, byteOf(original, "#question") + 3)
  || await panels.goToDefinition(source, byteOf(original, "#exam.question") + 3), true);
const schema = events.splice(0).find((e) => e.kind === "schema");
assert.ok(schema && /question/.test(schema.name), JSON.stringify(schema));

// A name in use is refused, and nothing changes.
const refused = await panels.rename(source, byteOf(original, "@fig:sledge") + 3, "fig:trace");
assert.match(refused.error, /already used/);
failures.splice(0);
assert.equal(session.text(source), original);

// The rename: the label and its references, one undo step.
const done = await panels.rename(source, byteOf(original, "@fig:sledge") + 3, "fig:forces");
assert.deepEqual(done, { files: [source] });
await session.settled();
const renamed = session.text(source);
assert.ok(!renamed.includes("fig:sledge"), "no fig:sledge is left");
assert.ok(renamed.includes("@fig:forces") && renamed.includes("<fig:forces>"));
const check = project.check("pdf", "exam", null);
assert.equal(check.hasErrors, false, check.diagnostics);
await session.select(source, 0, 0);
await session.undo();
await session.settled();
assert.equal(session.text(source), original, "undone in one step");

// Edit source: the first point down page 1 that shows something of a source.
let found = null;
for (let y = 40; y < 800 && !found; y += 6) {
  for (let x = 40; x < 560 && !found; x += 12) found = await panels.editSource(0, x, y);
}
assert.ok(found, "something on page 1 has a source");
assert.ok(["literal", "instance", "generated"].includes(found.class));
shown = events.splice(0).find((e) => e.kind === "reveal");
assert.deepEqual(shown, { kind: "reveal", path: found.jump.path, range: found.jump.range });
assert.ok(found.jump.range.end > found.jump.range.start);

assert.deepEqual(failures, []);
console.log("source pane on the addon: definitions, rename and Edit source checked");
