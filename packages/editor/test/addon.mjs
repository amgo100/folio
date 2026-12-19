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

assert.deepEqual(failures, []);
console.log(`edited ${source}: ${session.caretMap.length} stops on ${session.view().lists.length} pages`);
