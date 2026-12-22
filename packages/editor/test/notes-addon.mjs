// Margin notes on the page view, on the real addon (#150, API 0.2.27):
// the margins corpus opened from memory, a sidenote added by a click in
// the margin column and one moved to another line by its handle, each one
// undo step, laid out again by the addon.
//
//     node test/notes-addon.mjs <path to folio.node> <margins directory>

import { createRequire } from "node:module";
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative, sep } from "node:path";
import assert from "node:assert/strict";

import { decode } from "@folio/viewer";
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
const handles = new BlockHandles(session);
const original = session.text(source);
const count = (s) => s.split("#sidenote[").length - 1;

const shown = project.pages("pdf", null, null);
const margin = shown.marginColumn(0);
assert.ok(margin, "the first page has a margin column");
const map = session.caretMap;
// Body lines of page 1, left of the margin column.
const body = map.lines.filter(
  (l, i) => l.page === 0 && l.right <= margin.x && map.stops.some((s) => s.line === i && map.paths[s.file] === source),
);
assert.ok(body.length > 4, "the first page has body lines");

// A click in the margin beside a body line with no note beside it.
let added = false;
for (const line of body.slice(2)) {
  const x = margin.x + margin.width / 2;
  const y = (line.top + line.bottom) / 2;
  await handles.hover(0, x, y);
  if (handles.hovered !== null || !handles.inMargin(0, x, y)) continue;
  assert.equal(handles.inMargin(0, (line.left + line.right) / 2, y), false, "the body is not the margin");
  added = await handles.addNote(0, x, y);
  break;
}
assert.equal(added, true, "a click in the margin adds a note");
await session.settled();
assert.equal(count(session.text(source)), count(original) + 1);
const empty = session.text(source).indexOf("#sidenote[]");
assert.ok(empty >= 0, "an empty sidenote is written");
assert.equal(session.focus.offset, Buffer.byteLength(session.text(source).slice(0, empty)) + "#sidenote[".length, "the caret is in its body");
await session.undo();
await session.settled();
assert.equal(session.text(source), original, "undo takes the note away");

// The first sidenote dragged by its handle to the last body line of the page.
const pages = project.pages("pdf", null, null);
let note = null;
for (let i = 0; note === null; i++) {
  const element = pages.element(i);
  if (!element) break;
  if (element.name !== "sidenote") continue;
  const marks = decode(pages.overlay(0, { block: i })).overlay.marks;
  const rect = marks.find((m) => m.kind === "handle" && m.handle === "block")?.rect;
  if (rect) note = rect;
}
assert.ok(note, "a sidenote is on the first page");
await handles.hover(0, note.x + note.width / 2, note.y + note.height / 2);
assert.notEqual(handles.note, null, "the note's handle drags the note");
assert.equal(await handles.startDrag(), true);
const last = body[body.length - 1];
await handles.drag(0, (last.left + last.right) / 2, (last.top + last.bottom) / 2);
assert.notEqual(handles.noteTarget, null, "the line it would be anchored at is found");
assert.ok(handles.marks(0).some((m) => m.kind === "handle" && m.handle === "snap"), "its anchor is drawn");
assert.equal(await handles.drop(), true, "the drop moves the note");
await session.settled();
const moved = session.text(source);
assert.notEqual(moved, original);
assert.equal(count(moved), count(original), "the note moved, not copied");
assert.ok(
  moved.indexOf("#sidenote[A short note") > original.indexOf("#sidenote[A short note"),
  "the note is anchored further down",
);
await session.undo();
await session.settled();
assert.equal(session.text(source), original, "one undo takes the move back");

// A note the project declares (#1614): the same page with the first
// sidenote written as a `hint`, whose handle drags it as a note, or, where
// the stylesheet sets it in the text, as a block.
for (const inText of [false, true]) {
  const hinted = new Project(text("folio.toml"), text("folio.lock"));
  for (const [path, disk] of all) {
    if (path === "folio.toml" || path === "folio.lock") continue;
    if (path === source) {
      const main = readFileSync(disk, "utf8").replace("#sidenote[A short note", "#hint[A short note");
      hinted.setSource(path, `#element hint() {\n  kind: note\n  body: inline\n}\n\n${main}`);
    } else if (path.endsWith(".fsty")) {
      hinted.setSource(path, readFileSync(disk, "utf8") + (inText ? "\nhint { placement: here; extend: outer; }\n" : ""));
    } else if (path.endsWith(".fol")) hinted.setSource(path, readFileSync(disk, "utf8"));
    else hinted.setFile(path, readFileSync(disk));
  }
  const hintSession = new EditorSession(addonCore(hinted, new Editor()));
  hintSession.onError = (e) => failures.push(e);
  await hintSession.open(source);
  const hintHandles = new BlockHandles(hintSession);
  const hintPages = hinted.pages("pdf", null, null);
  let rect = null;
  let listed = null;
  for (let i = 0; rect === null; i++) {
    const element = hintPages.element(i);
    if (!element) break;
    if (element.name !== "project.hint") continue;
    const marks = decode(hintPages.overlay(0, { block: i })).overlay.marks;
    const mark = marks.find((m) => m.kind === "handle" && m.handle === "block");
    rect = mark?.rect ?? null;
    listed = mark ? hintPages.marginNotes().includes(`${mark.span.source}:${mark.span.instance}`) : null;
  }
  assert.ok(rect, "the hint is on the first page");
  await hintHandles.hover(0, rect.x + rect.width / 2, rect.y + rect.height / 2);
  assert.equal(listed, !inText, "the pages list the hint where it is in the margin");
  assert.equal(hintHandles.note !== null, !inText);
  assert.equal(await hintHandles.startDrag(), true);
  assert.equal(hintHandles.noting, !inText, inText ? "a hint in the text drags as a block" : "a hint in the margin drags as a note");
}

assert.deepEqual(failures, []);
console.log("margin notes added and moved");
