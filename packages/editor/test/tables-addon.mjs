// Tables on the page view, on the real addon (#150, API 0.2.29): the
// tables corpus opened from memory, an edge between two of its grid's
// columns dragged, two cells merged and a row added, each one undo step,
// laid out again by the addon.
//
//     node test/tables-addon.mjs <path to folio.node> <tables directory>

import { createRequire } from "node:module";
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative, sep } from "node:path";
import assert from "node:assert/strict";

import { addonCore, BlockHandles, EditorSession } from "../src/index.ts";

const [addonPath, root] = process.argv.slice(2);
const source = "main.fol";
const { Project, Editor } = createRequire(import.meta.url)(addonPath);

function files(dir) {
  return readdirSync(dir)
    .sort()
    .flatMap((name) => {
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

const session = new EditorSession(addonCore(project, new Editor()));
const failures = [];
session.onError = (e) => failures.push(e);
await session.open(source);
await session.settled();
const handles = new BlockHandles(session);
const original = session.text(source);

// The grid on page 1, found down the middle of the page.
const shown = project.pages("pdf", null, null);
let table = null;
for (let y = 0; y < 842 && !table; y += 4) table = project.tableColumns(shown, 0, 297, y);
assert.ok(table, "the first page shows the grid");
assert.equal(table.edges.length, 6, "five columns");

// Hovering a cell offers its grid's edges; the second is dragged right.
const y = table.y + table.height / 2;
await handles.hover(0, (table.edges[0] + table.edges[1]) / 2, y);
assert.ok(handles.columns, "a hovered cell offers its grid's columns");
const edge = table.edges[2];
assert.equal(handles.onColumnEdge(0, edge + 1, y), 2, "the pointer is on the edge");
assert.ok(await handles.startDrag({ page: 0, x: edge, y }));
await handles.drag(0, edge + 30, y);
assert.ok(await handles.drop(), "the drop resizes the columns");
await session.settled();
const resized = session.text(source);
assert.match(resized, /column-tracks: \(\d+(\.\d)?%, \d+(\.\d)?%, \d+(\.\d)?%, \d+(\.\d)?%, \d+(\.\d)?%,\)/u, "shares of the grid");
await session.undo();
await session.settled();
assert.equal(session.text(source), original, "undo restores the tracks");

// Two cells of a row merged into one that spans them.
const from = Buffer.byteLength(original.slice(0, original.indexOf('#qty("0.200"')));
const to = Buffer.byteLength(original.slice(0, original.indexOf('#qty("8.97"')));
await session.select(source, from, to);
assert.equal(await session.mergeCells(), true);
await session.settled();
assert.ok(session.text(source).includes('#cell(colspan: 2)[#qty("0.200", "m") #qty("8.97", "s")]'), "the cells merge");
await session.undo();
await session.settled();
assert.equal(session.text(source), original, "undo splits them again");

// A row added below the caret's.
await session.select(source, from, from);
assert.equal(await session.insertRow(true), true);
await session.settled();
assert.equal(session.text(source).split("\n").length, original.split("\n").length + 1, "one more line");
await session.undo();
await session.settled();
assert.equal(session.text(source), original);

assert.deepEqual(failures, []);
console.log("tables on the page view: ok");
