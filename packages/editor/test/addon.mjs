// The editor on the real addon (folio-node API 0.2.2, `Project.pages`):
// the acceptance exam opened from memory, the caret placed by a click on
// the first page, words typed in English, Polish and Chinese, a pinyin
// composition committed and another cancelled, undo and redo, each
// recompiled into pages whose caret map finds the caret again.
//
//     node test/addon.mjs <path to folio.node> <exam directory> [source]
//
// `source` is the file to edit, `main.fol` when left out.

import { createRequire } from "node:module";
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative, sep } from "node:path";
import assert from "node:assert/strict";

import { decode } from "@folio/viewer";
import { addonCore, BlockHandles, EditorSession } from "../src/index.ts";

const [addonPath, root, source = "main.fol"] = process.argv.slice(2);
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
const map = session.caretMap;
assert.ok(map.length > 0, "the pages show text of the source");
assert.ok(session.view().lists.length > 0, "the pages are laid out");

// Click in the middle of the first line of the source's text on page 1.
const line = map.lines.find((l, i) => l.page === 0 && map.stops.some((s) => s.line === i && map.paths[s.file] === source));
await session.click(0, (line.left + line.right) / 2, (line.top + line.bottom) / 2);
const start = session.focus.offset;
const original = session.text(source);

const typed = " zażółć 你好";
for (const ch of typed) session.insertText(ch);
await session.settled();
const now = session.text(source);
assert.ok(now.includes("zażółć 你好"), "the typed text is in the source");
assert.equal(session.focus.offset, start + new TextEncoder().encode(typed).length);
assert.notEqual(session.caretMap.near(source, session.focus.offset), null, "the caret is found on the new pages");

await session.compositionStart();
for (const t of ["n", "ni", "nih", "niha", "nihao"]) await session.compositionUpdate(t);
await session.compositionCommit("你好");
await session.compositionStart();
await session.compositionUpdate("zh");
await session.compositionCancel();
await session.settled();
assert.ok(session.text(source).includes("zażółć 你好你好"));

for (let i = 0; i < 4; i++) await session.undo();
await session.settled();
assert.equal(session.text(source), original, "undo takes every step back");
await session.redo();
await session.settled();
assert.notEqual(session.text(source), original);

// Ctrl+B on the typed word, then the block made a level-2 heading and back
// (SPEC §12.4, "Editing objects", #150), each laid out again and undone.
const before = session.text(source);
const word = Buffer.byteLength(before.slice(0, before.indexOf("zażółć")));
await session.select(source, word, word + Buffer.byteLength("zażółć"));
assert.equal(await session.toggleEmphasis("strong"), true);
await session.settled();
assert.ok(session.text(source).includes("*zażółć*"), "the word is strong");
assert.equal(session.selectedText(), "zażółć");
assert.notEqual(session.caretMap.near(source, session.focus.offset), null);
assert.equal(await session.toggleEmphasis("strong"), true);
await session.settled();
assert.equal(session.text(source), before, "toggled back");
await session.undo();
await session.undo();
await session.settled();
assert.equal(session.text(source), before);

// A block dragged by its handle and dropped among the blocks after it
// (#150, API 0.2.19): one undo step that takes it back.
const handles = new BlockHandles(session);
assert.ok(handles.available, "the addon draws block handles");
const moved = session.text(source);
const shown = session.caretMap;
const lines = shown.lines
  .map((l, i) => ({ ...l, i }))
  .filter((l) => l.page === 0 && shown.stops.some((s) => s.line === l.i && shown.paths[s.file] === source));
// The first line is the document's title; the second starts a paragraph.
const grab = lines[1];
await handles.hover(0, (grab.left + grab.right) / 2, (grab.top + grab.bottom) / 2);
assert.notEqual(handles.hovered, null, "a block is under the pointer");
assert.ok(handles.marks(0).some((m) => m.kind === "handle" && m.handle === "drag"), "its grip is drawn");
assert.equal(await handles.startDrag(), true);
const last = lines[lines.length - 1];
await handles.drag(0, (last.left + last.right) / 2, last.bottom + 2);
assert.notEqual(handles.snap, null, "a snap target is chosen");
assert.equal(await handles.drop(), true, "the drop moves the block");
await session.settled();
assert.notEqual(session.text(source), moved, "the block moved in source");
await session.undo();
await session.settled();
assert.equal(session.text(source), moved, "one undo takes the move back");

// A figure dragged to the top of the body, and an image resized by its grip (#150,
// API 0.2.20): each one change, as the project's mode writes it, taken
// back by undo.
{
  await session.settled();
  const shownPages = project.pages("pdf", null, null);
  let figure = null;
  for (let i = 0; figure === null; i++) {
    const element = shownPages.element(i);
    if (!element) break;
    if (element.name !== "figure") continue;
    for (let page = 0; page < shownPages.lists.length && figure === null; page++) {
      const marks = decode(shownPages.overlay(page, { block: i })).overlay.marks;
      const box = marks.find((m) => m.kind === "handle" && m.handle === "block")?.rect;
      if (box) figure = { page, box };
    }
  }
  assert.ok(figure, "the exam has a figure on its pages");
  const { page, box } = figure;
  const floats = new BlockHandles(session);
  await floats.hover(page, box.x + box.width / 2, box.y + box.height / 2);
  assert.ok(floats.float, "the figure is a float");
  assert.ok(floats.float.targets.some((t) => t.set[0][1] === "top"));
  const before = session.text(source);
  assert.equal(await floats.startDrag({ page, x: box.x + box.width / 2, y: box.y + box.height / 2 }), true);
  const top = floats.float.targets.find((t) => t.set[0][1] === "top");
  await floats.drag(page, top.x + top.width / 2, top.y);
  assert.equal(floats.placement?.target, top, "the body's top is chosen");
  assert.equal(await floats.drop(), true, "the drop places the figure");
  await session.settled();
  assert.ok(session.text(source).includes("placement: \"top\""), "the figure's call says where it goes");
  await session.undo();
  await session.settled();
  assert.equal(session.text(source), before, "undo takes the placement back");

  // An image's or a drawing's resize grip at the middle of its right edge,
  // dragged to half its width.
  let object = null;
  for (let i = 0; object === null; i++) {
    const element = shownPages.element(i);
    if (!element) break;
    if (element.name !== "image" && element.name !== "draw") continue;
    for (let page = 0; page < shownPages.lists.length && object === null; page++) {
      const marks = decode(shownPages.overlay(page, { block: i })).overlay.marks;
      const rect = marks.find((m) => m.kind === "handle" && m.handle === "block")?.rect;
      if (rect) object = { page, rect };
    }
  }
  assert.ok(object, "the exam has an image or a drawing on its pages");
  const at = object.rect;
  await floats.hover(object.page, at.x + at.width / 2, at.y + at.height / 2);
  assert.ok(floats.resizable, "an image or a drawing is resizable");
  const grip = { page: object.page, x: at.x + at.width, y: at.y + at.height / 2 };
  assert.equal(floats.onResizeGrip(grip.page, grip.x, grip.y), true);
  assert.equal(await floats.startDrag(grip), true);
  assert.ok(floats.resizing, "the grip resizes");
  await floats.drag(grip.page, at.x + at.width / 2, grip.y);
  assert.equal(await floats.drop(), true, "the resize sets a width");
  await session.settled();
  assert.match(session.text(source), /width: \d+%/u);
  await session.undo();
  await session.settled();
  assert.equal(session.text(source), before);
}

assert.deepEqual(failures, []);
console.log(`edited ${source}: ${session.caretMap.length} stops on ${session.view().lists.length} pages`);
