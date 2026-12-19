// The core process's state (`src/core/studio-core.ts`) against a stand-in
// addon: a project opens from the main process's files, documents are kept
// per revision, edits and changes on disk move the revision, saves go to
// the main process, and a renderer reaches only the calls meant for it.
import assert from "node:assert/strict";
import { test } from "node:test";

import { FileStore, rendererApi, StudioCore } from "../dist/core/studio-core.js";

const bytes = (text) => new TextEncoder().encode(text);

// A stand-in for folio-node: a project whose pages are its main.fol's
// lines, an editor that inserts text. A line "fail" fails layout.
class FakePages {
  constructor(lines) {
    this.lists = lines.map(bytes);
    this.sizes = lines.map(() => [595, 842]);
  }
  get revision() { return 0; }
  glyphs(font) { return font === 0 ? bytes("glyphs") : null; }
  font(id) { return id === 0 ? { data: bytes("font"), index: 0 } : null; }
  figure(hash) { return hash === "f".repeat(16) ? "<svg/>" : null; }
  get fonts() { return "0123456789abcdef"; }
}

class FakeProject {
  constructor(store) {
    if (!store.read("folio.toml")) throw new Error("no folio.toml");
    this.store = store;
    this.sources = new Map([["main.fol", new TextDecoder().decode(store.read("main.fol"))]]);
    this.laidOut = 0;
  }
  get compilerVersion() { return "0.0.0"; }
  builds() {
    return [
      { variant: "exam", version: null, target: "pdf" },
      { variant: "exam", version: null, target: "docx" },
      { variant: "slides", version: null, target: "pptx" },
    ];
  }
  lines() { return this.sources.get("main.fol").split("\n").filter(Boolean); }
  pages(target) {
    assert.equal(target, "pdf");
    this.laidOut++;
    if (this.lines().includes("fail")) throw new Error("the build has no pages");
    return new FakePages(this.lines());
  }
  check() {
    const bad = this.lines().includes("fail");
    return { hasErrors: bad, diagnostics: bad ? '[{"severity":"error","message":"bad"}]' : "[]" };
  }
}

class FakeEditor {
  constructor() { this.open_ = new Set(); }
  open(project, path) { this.open_.add(path); }
  text(path) {
    if (!this.open_.has(path)) throw new Error("not open");
    return this.project?.sources.get(path) ?? "";
  }
  transact(project, path, label, ops) {
    this.project = project;
    let text = project.sources.get(path);
    for (const op of ops) text = text.slice(0, op.at) + op.text + text.slice(op.at);
    project.sources.set(path, text);
    return { path, changes: [], state: { revision: 1, modified: true, undoLabel: label, redoLabel: null } };
  }
  undo() { throw new Error("nothing to undo"); }
  redo() { throw new Error("nothing to redo"); }
  save(project, store, path) { store.write(path, bytes(project.sources.get(path))); return { modified: false }; }
  storeChanged(project, store, changed) {
    FakeEditor.changed = changed;
    for (const path of changed) {
      const b = store.read(path);
      if (b && path.endsWith(".fol")) project.sources.set(path, new TextDecoder().decode(b));
    }
    return { changed, buffers: [], errors: null };
  }
}

const addon = { version: () => ({ api: "0.2.2", compiler: "0.0.0" }), Project: { open: (s) => new FakeProject(s) }, Editor: FakeEditor };

function opened() {
  const sent = [];
  const core = new StudioCore(addon, (m) => sent.push(m));
  const error = core.open("paper", [
    { path: "folio.toml", bytes: bytes("[project]") },
    { path: "main.fol", bytes: bytes("one\ntwo\n") },
  ]);
  assert.equal(error, null);
  return { core, sent };
}

test("a project opens with the variants built for PDF", () => {
  const { core } = opened();
  const info = core.info();
  assert.equal(info.name, "paper");
  assert.deepEqual(info.variants, ["exam"]);
  assert.equal(info.api, "0.2.2");
  assert.equal(info.revision, 1);
});

test("a project that does not open reports why", () => {
  const core = new StudioCore(addon, () => {});
  assert.equal(core.open("empty", []), "no folio.toml");
  assert.equal(core.info().error, "no folio.toml");
  assert.deepEqual(core.info().variants, []);
  assert.throws(() => core.document(null), /no project is open/);
});

test("a document is made once per revision, and its pages are those of that revision", () => {
  const { core } = opened();
  const doc = core.document("exam");
  assert.equal(doc.pages.length, 2);
  assert.equal(doc.revision, 1);
  assert.equal(core.document("exam").elapsed, doc.elapsed, "the same document");
  assert.equal(doc.pages[0].hash.length, 16);
  assert.notEqual(doc.pages[0].hash, doc.pages[1].hash);
  assert.throws(() => core.page(1, "exam", 2), /not a page 2/);
  assert.deepEqual(core.page(1, "exam", 1).list, bytes("two"));
  assert.throws(() => core.page(0, "exam", 0), /ask for the document again/);
  assert.throws(() => core.page(1, "slides", 0), /ask for the document again/);
  assert.deepEqual(core.glyphs(1, "exam", 0, 16, ["3.0"]), bytes("glyphs"));
  assert.equal(core.glyphs(1, "exam", 9, 16, ["3.0"]), null);
  assert.throws(() => core.glyphs(1, "slides", 0, 16, ["3.0"]), /ask for the document again/,
    "a variant no window asked for");
  assert.equal(core.figure(1, "exam", "f".repeat(16)), "<svg/>");
  assert.deepEqual(core.font(1, "exam", 0).data, bytes("font"));
  assert.equal(doc.fonts.length, 16);
});

test("an edit moves the revision and wakes those waiting for a change", async () => {
  const { core } = opened();
  core.document("exam");
  const woken = core.changes(1);
  assert.equal(core.text("main.fol"), "");
  core.transact("main.fol", "Typing", [{ op: "insertText", at: 0, text: "zero\n" }], 1);
  assert.equal(await woken, 2);
  assert.equal(await core.changes(0), 2, "a revision already past answers at once");
  const doc = core.document("exam");
  assert.equal(doc.revision, 2);
  assert.equal(doc.pages.length, 3);
  // A window still drawing the revision before gets its pages and figures.
  assert.deepEqual(core.page(1, "exam", 0).list, bytes("one"));
  assert.equal(core.figure(1, "exam", "f".repeat(16)), "<svg/>");
  assert.equal(core.document("exam").fonts, doc.fonts, "the same fonts");
  for (let i = 0; i < 4; i++) {
    core.transact("main.fol", "Typing", [{ op: "insertText", at: 0, text: "x" }], 1);
    core.document("exam");
  }
  assert.throws(() => core.page(1, "exam", 0), /ask for the document again/, "only the last few are kept");
});

test("a build that fails before layout has no pages, and its diagnostics", () => {
  const { core } = opened();
  core.transact("main.fol", "Typing", [{ op: "insertText", at: 0, text: "fail\n" }]);
  const doc = core.document("exam");
  assert.equal(doc.pages.length, 0);
  assert.equal(doc.hasErrors, true);
  assert.match(doc.diagnostics, /bad/);
  assert.equal(core.glyphs(doc.revision, "exam", 0, 16, ["3.0"]), null);
});

test("a save goes to the main process, and coming back from disk changes nothing", () => {
  const { core, sent } = opened();
  core.transact("main.fol", "Typing", [{ op: "insertText", at: 0, text: "zero\n" }]);
  core.save("main.fol");
  const write = sent.find((m) => m.type === "write");
  assert.equal(write.path, "main.fol");
  assert.equal(new TextDecoder().decode(write.bytes), "zero\none\ntwo\n");
  const revision = core.info().revision;
  core.changed([{ path: "main.fol", bytes: write.bytes }]);
  assert.equal(core.info().revision, revision, "its own write");
  core.changed([{ path: "main.fol", bytes: bytes("changed\n") }]);
  assert.equal(core.info().revision, revision + 1);
  assert.equal(core.document("exam").pages.length, 1);
  core.changed([{ path: "gone.fol", bytes: null }]);
  assert.equal(core.info().revision, revision + 1, "a file it never had");
});

test("a directory that is gone takes its files with it", () => {
  const { core } = opened();
  core.changed([{ path: "figures/a.svg", bytes: bytes("<svg/>") }, { path: "figures/b/c.svg", bytes: bytes("<svg/>") }]);
  const revision = core.info().revision;
  core.changed([{ path: "figures", bytes: null }]);
  assert.equal(core.info().revision, revision + 1);
  assert.deepEqual(FakeEditor.changed, ["figures/a.svg", "figures/b/c.svg"]);
});

test("a store keeps its files and reports writes and removals", () => {
  const sent = [];
  const store = new FileStore((m) => sent.push(m));
  store.write("a.fol", bytes("a"));
  assert.deepEqual(store.paths(), ["a.fol"]);
  assert.deepEqual(store.read("a.fol"), bytes("a"));
  assert.equal(store.read("b.fol"), null);
  assert.equal(store.remove("a.fol"), true);
  assert.equal(store.remove("a.fol"), false);
  assert.deepEqual(sent.map((m) => m.type), ["write", "remove"]);
});

test("a renderer reaches only the calls meant for it", () => {
  const { core } = opened();
  const api = rendererApi(core);
  assert.equal(Object.getPrototypeOf(api), null);
  assert.equal(api.toString, undefined);
  assert.equal(api.open, undefined, "opening a project is the main process's");
  assert.equal(api.changed, undefined);
  assert.deepEqual(Object.keys(api).sort(), [
    "changes", "document", "figure", "font", "glyphs", "info", "page", "redo", "save", "text", "transact", "undo",
  ]);
  assert.equal(api.info().name, "paper");
});
