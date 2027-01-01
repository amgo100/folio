// Editing through the addon (SPEC §12.4): `node edit.mjs <folio.node>`.
// A transaction changes the source and the next compile sees it, and undo
// restores the text byte for byte.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const { Project, Editor, loadDictionary, dictionaries } = require(process.argv[2]);

const manifest =
  '[components]\nexam = {}\n\n[project]\nentry = "main.fol"\nedition = "2027"\ncompiler = "0.1.0-alpha.10"\nlang = "en-GB"\n';
const main = "// a comment\nHello world.\n\n#question(marks: 2)[Find it.]\n";
const edited = "// a comment\nHello big world.\n\n#question(marks: 2)[Find it.]\n";

const project = new Project(manifest, null);
project.setSource("main.fol", main);
const pdf = (p) => p.compile("pdf").output;
const before = pdf(project);

const editor = new Editor();
assert.equal(editor.open(project, "main.fol").modified, false);
const event = editor.transact(project, "main.fol", "Typing", [
  { op: "insertText", at: main.indexOf("world"), text: "big " },
], 1);
assert.equal(event.path, "main.fol");
assert.deepEqual(event.changes, [[{ start: 13 + 6, end: 13 + 6, text: "big " }]]);
assert.equal(event.state.modified, true);
assert.equal(event.state.undoLabel, "Typing");
assert.equal(editor.text("main.fol"), edited);

const fresh = new Project(manifest, null);
fresh.setSource("main.fol", edited);
assert.ok(pdf(project).equals(pdf(fresh)));

const undone = editor.undo(project, "main.fol");
assert.equal(undone.state.modified, false);
assert.equal(editor.text("main.fol"), main);
assert.ok(pdf(project).equals(before));

assert.throws(() =>
  editor.transact(project, "main.fol", "Bad", [{ op: "insertElement", at: 0, callee: "nothing-here" }]),
);
assert.equal(editor.text("main.fol"), main);

// An input method's composition: provisional, then committed as one step.
const at = main.indexOf("world");
assert.equal(editor.compose(project, "main.fol", at, at, "w").state.composing, true);
editor.compose(project, "main.fol", at, at, "wo");
assert.throws(() => editor.transact(project, "main.fol", "Type", [{ op: "insertText", at: 0, text: "x" }]));
const committed = editor.endComposition(project, "main.fol", "Typing", true, 3);
assert.equal(committed.state.composing, false);
assert.equal(committed.state.undoLabel, "Typing");
assert.equal(editor.text("main.fol"), main.replace("world", "woworld"));
editor.undo(project, "main.fol");
assert.equal(editor.text("main.fol"), main);

// The pages for editing: lists, the caret map as data, the revision.
const pages = project.pages("pdf");
assert.equal(pages.lists.length, 1);
assert.equal(pages.sizes.length, 1);
assert.equal(pages.caret.paths[0], "main.fol");
const stop = pages.caret.stops.find((s) => s.offset === main.indexOf("world"));
assert.ok(stop && pages.caret.lines[stop.line].page === 0);
// Handles and marks over the pages: the block a click makes active, its
// element, and its handles as a wire overlay and as SVG.
const band = pages.caret.lines[stop.line];
const block = pages.blockAt(0, stop.x, (band.top + band.bottom) / 2);
assert.equal(typeof block, "number");
const element = pages.element(block);
assert.equal(element.name, "paragraph");
assert.match(element.span, /^\d+:\d+$/);
const overlay = pages.overlay(0, { block, diagnostics: [{ path: "main.fol", start: stop.offset, end: stop.offset + 5, severity: "error" }] });
assert.ok(Buffer.isBuffer(overlay) && overlay.length > 8);
assert.match(pages.overlaySvg(0, { block }), /data-element="paragraph"/);
assert.throws(() => pages.overlay(9, {}));
assert.ok(pages.glyphs(0, 16, ["1.0"]) !== undefined);
const later = await project.pagesAsync("pdf");
assert.equal(later.revision, pages.revision);
project.setSource("main.fol", edited);
assert.ok(project.pages("pdf").revision > pages.revision);
assert.throws(() => project.pages("docx"));
// Spell checking off the typing path, its squiggles over the pages and a
// suggestion made through the editor.
const spelt = new Project(manifest, null);
const typo = "A wave of recieved energy.\n";
spelt.setSource("main.fol", typo);
// The addon carries no dictionaries: until the host loads English, nothing
// is misspelt (D-1587-1).
assert.deepEqual(dictionaries(), []);
assert.deepEqual(spelt.spelling("pdf"), []);
const dictionary = (file) => readFileSync(new URL(`../../../dictionaries/${file}`, import.meta.url));
assert.throws(() => loadDictionary("en GB", Buffer.alloc(0), Buffer.alloc(0)));
loadDictionary("en-GB", dictionary("en-GB.aff"), dictionary("en-GB.dic.zz"));
assert.deepEqual(dictionaries(), ["en-GB"]);
const [miss] = await spelt.spellingAsync("pdf");
assert.deepEqual(miss, { path: "main.fol", start: 10, end: 18, word: "recieved", lang: "en-GB" });
assert.deepEqual(spelt.spelling("pdf"), [miss]);
const [best] = spelt.suggest(miss.lang, miss.word);
assert.equal(best, "received");
const squiggled = spelt.pages("pdf").overlaySvg(0, { misspellings: [miss] });
assert.match(squiggled, /<path /);
const speller = new Editor();
speller.open(spelt, "main.fol");
speller.transact(spelt, "main.fol", "Correct spelling", spelt.correction(miss, best));
assert.equal(speller.text("main.fol"), "A wave of received energy.\n");
assert.deepEqual(spelt.spelling("pdf"), []);
// A misspelling found before an edit is refused.
assert.throws(() => spelt.correction(miss, best), /check the spelling again/);
console.log("editing through the addon: ok");
