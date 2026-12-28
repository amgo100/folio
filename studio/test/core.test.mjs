// The core process's state (`src/core/studio-core.ts`) against a stand-in
// addon: a project opens from the main process's files with its entry,
// windows edit its buffers and hear of each other's edits but not their
// own, changes on disk reload buffers or keep unsaved ones, saves go to the
// main process, and a window reaches only the calls meant for it.
import assert from "node:assert/strict";
import { test } from "node:test";

import { assetPath, FileStore, projectFilePath, StudioCore } from "../dist/core/studio-core.js";
import { windowApi } from "../dist/core/window-api.js";

const bytes = (text) => new TextEncoder().encode(text);
const decode = (b) => new TextDecoder().decode(b);

// A stand-in for folio-node: a project whose pages are its main.fol's
// lines, and an editor of buffers that inserts text.
class FakePages {
  constructor(lines) {
    this.lists = lines.map(bytes);
    this.caret = JSON.stringify({ pages: lines.length });
  }
  glyphs(font) { return font === 0 ? bytes("glyphs") : null; }
}

class FakeProject {
  constructor(store) {
    if (!store.read("folio.toml")) throw new Error("no folio.toml");
    this.store = store;
  }
  get compilerVersion() { return "0.0.0"; }
  sources() { return this.store.paths().filter((p) => p.endsWith(".fol")).sort(); }
  builds() {
    return [
      { variant: "exam", version: null, target: "pdf" },
      { variant: "slides", version: null, target: "pptx" },
    ];
  }
  text(path) { return FakeEditor.buffers.get(path) ?? decode(this.store.read(path) ?? new Uint8Array()); }
  pages(target, variant) {
    this.laidOut = { target, variant };
    return new FakePages(this.text("main.fol").split("\n").filter(Boolean));
  }
  check(target, variant) {
    const bad = this.text("main.fol").includes("fail");
    return { hasErrors: bad, diagnostics: bad ? `[{"severity":"error","message":"bad in ${variant}"}]` : "[]" };
  }
  complete(path, byte) { return { range: { start: byte, end: byte }, items: [] }; }
  hover() { return null; }
  inspect(target, variant, path, byte, end) { return { target, variant, path, byte, end }; }
  styles() { return null; }
  insertable() { return []; }
  deckManifest() { return null; }
  // Style editing (API 0.2.11): what each call was asked, and a change of the sheet.
  stylesheets() { return ["styles/main.fsty"]; }
  styleRules(path) { return [{ path }]; }
  setDeclaration(rule, property, value) { return { files: [{ path: rule.path, text: `${property}: ${value};` }], label: null }; }
  elementStyle(target, variant, path, byte, end) { return { target, variant, path, byte, end }; }
  formatElement(target, variant, path, byte, end, property, value) {
    return { asked: [target, variant, path, byte, end, property, value] };
  }
  promote(path, byte, to) { return { asked: [path, byte, to] }; }
  masters() { return { pages: [], slides: [], layouts: [] }; }
  setMasterProperty(sheet, target, property, value) { return { asked: [sheet, target, property, value] }; }
  inspectorForm(target, variant, path, byte, end, lang) { return { asked: [target, variant, path, byte, end, lang] }; }
  insertMenu(lang) { return [{ label: `question (${lang})` }]; }
  docxOutline(variant, version) { return { paragraphs: [], styles: [], asked: [variant, version] }; }
  definition(path, byte) { return [{ kind: "source", path, range: { start: byte, end: byte } }]; }
  rename(path, byte, to) { return { from: "a", to, files: [], asked: [path, byte] }; }
  sourceAt(target, variant, version, page, x, y) { return { asked: [target, variant, version, page, x, y] }; }
  // Accessibility and export (API 0.2.20).
  pageMirror(target, variant, version, page) {
    return page > 0 ? null : [{ role: "paragraph", level: null, kind: null, text: `${target} ${variant}`, children: [] }];
  }
  outputPath(target, variant) {
    if (target === "live") return null;
    if (!this.builds().some((b) => b.target === target && b.variant === variant)) throw new Error("undeclared");
    return `out/main-${variant}.${target}`;
  }
  pin() { return { pinned: "0.1.0", compiler: "0.0.0", matches: false }; }
  // Whether every build runs the leak check (API 0.2.41).
  checksLeaks() { return true; }
  // What evaluating every build reads (API 0.2.52).
  filesRead() { return [{ path: "main.fol", kind: "content" }, { path: "marks.csv", kind: "data" }]; }
  async compileAsync(target, variant) {
    const text = this.text("main.fol");
    const bad = text.includes("fail") || text.includes("long");
    const leak = text.includes("leak");
    const diagnostics = leak
      ? [{ severity: "error", code: "leak", message: "the answer reaches the paper",
        location: { path: "main.fol", bytes: { start: 0, end: 4 }, start: { line: 1, column: 1 }, end: { line: 1, column: 5 } },
        hints: ["allow it in [leaks]"] }]
      : text.includes("unread")
        ? [{ severity: "warning", code: "leak-unsearched", message: "its text was not read" }]
      : text.includes("long")
        ? [{ severity: "error", code: "leak-unsearched", message: "page 3 was not read" }]
        : [{ severity: bad ? "error" : "warning", code: null, message: bad ? "broken" : "careful" }];
    const report = target === "pptx" && !bad && !leak
      ? JSON.stringify({ variant, version: null, target, items: [{ kind: "font", family: "Inter", embedded: false }] })
      : null;
    return { target, variant, version: null, output: bad || leak ? null : bytes(`${target}:${text}`),
      hasErrors: bad || leak, diagnostics: JSON.stringify(diagnostics), report,
      files: [{ path: "main.fol", kind: "content" }, { path: "school.potx", kind: "template" }] };
  }
  // The step editor (API 0.2.17).
  deckSteps(target, variant) { return target === "pptx" ? [{ index: 0, asked: [target, variant] }] : null; }
  moveStep(...args) { return { asked: ["moveStep", ...args] }; }
  setSteps(...args) { return { asked: ["setSteps", ...args] }; }
  liveSamples(...args) { return { asked: ["liveSamples", ...args] }; }
  setSamples(...args) { return { asked: ["setSamples", ...args] }; }
  graphic(target, variant, path, at) { return { asked: [target, variant, path, at] }; }
  graphicLabel(target, variant, path, at, part, x, y) { return { asked: [target, variant, path, at, part, x, y] }; }
}

class FakeEditor {
  static buffers = new Map();
  static changed = null;
  constructor() { FakeEditor.buffers = new Map(); this.revisions = new Map(); this.saved = new Map();
    // What the store held when each buffer was opened, saved or reloaded.
    this.held = new Map(); }
  state(path) {
    const revision = this.revisions.get(path) ?? 0;
    return { revision, modified: revision !== (this.saved.get(path) ?? 0), undoLabel: null, redoLabel: null };
  }
  open(project, path) {
    if (!FakeEditor.buffers.has(path)) {
      const b = project.store.read(path);
      if (!b) throw new Error(`no source ${path}`);
      FakeEditor.buffers.set(path, decode(b));
      this.held.set(path, decode(b));
    }
    return this.state(path);
  }
  text(path) {
    if (!FakeEditor.buffers.has(path)) throw new Error("not open");
    return FakeEditor.buffers.get(path);
  }
  transact(project, path, label, ops) {
    let text = FakeEditor.buffers.get(path);
    const changes = [];
    for (const op of ops) {
      const [start, end] = op.range ? [op.range.start, op.range.end] : [op.at, op.at];
      text = text.slice(0, start) + op.text + text.slice(end);
      changes.push({ start, end, text: op.text });
    }
    FakeEditor.buffers.set(path, text);
    this.revisions.set(path, (this.revisions.get(path) ?? 0) + 1);
    return { path, changes: [changes], state: this.state(path) };
  }
  // The maths editor (API 0.2.13): a formula around an offset, and an operation typing text.
  mathFormula(path, at) { return { path, at }; }
  mathEdit(project, path, label, op, group) {
    return { event: this.transact(project, path, label, [{ op: "insertText", at: op.at, text: op.text }]), caret: null };
  }
  // A drag of a drawing's point (API 0.2.16): its coordinates written over the range.
  graphicEdit(project, path, label, op, group) {
    return this.transact(project, path, label, [{ op: "editSource", range: op.point, text: `(${op.x}, ${op.y})` }]);
  }
  undo() { throw new Error("nothing to undo"); }
  redo() { throw new Error("nothing to redo"); }
  save(project, store, path) {
    store.write(path, bytes(FakeEditor.buffers.get(path)));
    this.saved.set(path, this.revisions.get(path) ?? 0);
    this.held.set(path, FakeEditor.buffers.get(path));
    return this.state(path);
  }
  storeChanged(project, store, changed) {
    FakeEditor.changed = changed;
    const buffers = [];
    for (const path of changed) {
      if (!FakeEditor.buffers.has(path)) continue;
      const b = store.read(path);
      if (!b && !this.state(path).modified) {
        FakeEditor.buffers.delete(path);
        buffers.push({ path, change: "removed", event: null });
      } else if (b && decode(b) === this.held.get(path)) {
        buffers.push({ path, change: "unchanged", event: null });
      } else if (this.state(path).modified) {
        buffers.push({ path, change: "conflict", event: { path, changes: [], state: this.state(path) } });
      } else {
        const text = decode(b);
        const before = FakeEditor.buffers.get(path);
        FakeEditor.buffers.set(path, text);
        this.held.set(path, text);
        this.revisions.set(path, (this.revisions.get(path) ?? 0) + 1);
        this.saved.set(path, this.revisions.get(path));
        const changes = [[{ start: 0, end: new TextEncoder().encode(before).length, text }]];
        buffers.push({ path, change: "reloaded", event: { path, changes, state: this.state(path) } });
      }
    }
    return { changed, buffers, errors: null };
  }
}

const addon = { version: () => ({ api: "0.2.7", compiler: "0.0.0" }), Project: { open: (s) => new FakeProject(s) }, Editor: FakeEditor };

/** A core whose disk steps the main process answers at once, `refuse` naming paths it refuses. */
function answering(sent, refuse = new Set()) {
  let core = null;
  core = new StudioCore(addon, (m) => {
    sent.push(m);
    if (m.type === "create" || m.type === "rename" || m.type === "export") {
      const path = m.type === "rename" ? m.to : m.path;
      queueMicrotask(() => core.done(m.id, refuse.has(path) ? `${path} is there already` : null));
    }
  });
  return core;
}

function opened() {
  const sent = [];
  const core = answering(sent);
  const error = core.open("paper", [
    { path: "folio.toml", bytes: bytes('[project]\nentry = "paper.fol"\n\n[variants.exam]\nentry = "other.fol"\n') },
    { path: "paper.fol", bytes: bytes("") },
    { path: "main.fol", bytes: bytes("one\ntwo\n") },
  ]);
  assert.equal(error, null);
  return { core, sent, a: windowApi(core, 1), b: windowApi(core, 2) };
}

test("a project opens with its entry", () => {
  const { core } = opened();
  const info = core.info();
  assert.equal(info.name, "paper");
  assert.equal(info.entry, "paper.fol", "the [project] table's, not a variant's");
  assert.equal(info.api, "0.2.7");
  assert.equal(info.revision, 1);
  assert.equal(info.epoch, 1);
});

test("a project that does not open reports why", () => {
  const core = new StudioCore(addon, () => {});
  assert.equal(core.open("empty", []), "no folio.toml");
  assert.equal(core.info().error, "no folio.toml");
  assert.equal(core.info().entry, null);
  assert.throws(() => windowApi(core, 1).open("main.fol"), /no project is open/);
});

test("a window edits a buffer and lays out the build it names", async () => {
  const { a } = opened();
  assert.deepEqual(a.open("main.fol"), { text: "one\ntwo\n", state: { revision: 0, modified: false, undoLabel: null, redoLabel: null }, revision: 1 });
  const event = a.transact("main.fol", "Typing", [{ op: "insertText", at: 0, text: "zero\n" }], 1);
  assert.equal(event.state.revision, 1);
  const layout = a.layout({ target: "pdf", variant: "exam", version: null });
  assert.equal(layout.lists.length, 3);
  assert.deepEqual(layout.caret, { pages: 3 }, "the caret map as an object");
  assert.deepEqual(a.glyphs(0, 16, ["3.0"]), bytes("glyphs"));
  assert.deepEqual(a.check({ target: "pdf", variant: "exam", version: null }), []);
  assert.deepEqual(a.inspect({ target: "pdf", variant: "exam", version: null }, "main.fol", 3),
    { target: "pdf", variant: "exam", path: "main.fol", byte: 3, end: null });
});

test("windows hear of each other's edits, not their own", async () => {
  const { core, a, b } = opened();
  a.open("main.fol");
  const since = core.info().revision;
  const waiting = b.changes(since, 1);
  a.transact("main.fol", "Typing", [{ op: "insertText", at: 0, text: "x" }], 1);
  const heard = await waiting;
  assert.equal(heard.changes.length, 1);
  assert.equal(heard.changes[0].kind, "edit");
  assert.equal(heard.changes[0].event.changes[0][0].text, "x");
  const own = await a.changes(since, 1);
  assert.deepEqual(own.changes, [], "a window is not told of its own edit");
  assert.equal(own.revision, heard.revision);
});

test("a window that fell behind the kept changes is told it lost some", async () => {
  const { core, a, b } = opened();
  a.open("main.fol");
  const since = core.info().revision;
  a.save("main.fol");
  b.transact("main.fol", "Typing", [{ op: "insertText", at: 0, text: "x" }], 1);
  assert.equal((await a.changes(since, 1)).lost, false, "a save between changes loses none");
  for (let i = 0; i < 600; i++) b.transact("main.fol", "Typing", [{ op: "insertText", at: 0, text: "x" }], 1);
  assert.equal((await a.changes(since, 1)).lost, true);
  assert.equal((await a.changes(core.info().revision - 1, 1)).lost, false);
});

test("another project wakes a waiting window", async () => {
  const { core, a } = opened();
  const waiting = a.changes(core.info().revision, 1);
  core.open("other", [{ path: "folio.toml", bytes: bytes("[project]") }, { path: "main.fol", bytes: bytes("") }]);
  assert.equal((await waiting).epoch, 2);
  assert.equal(core.info().entry, "main.fol", "the first source without an entry");
});

test("a file changed on disk reloads a saved buffer and keeps an unsaved one", async () => {
  const { core, a, sent } = opened();
  a.open("main.fol");
  const since = core.info().revision;
  core.changed([{ path: "main.fol", bytes: bytes("disk\n") }]);
  const reloaded = await a.changes(since, 1);
  assert.deepEqual(reloaded.changes.map((c) => c.kind), ["reload"]);
  assert.equal(a.open("main.fol").text, "disk\n");

  a.transact("main.fol", "Typing", [{ op: "insertText", at: 0, text: "mine " }], 1);
  const before = core.info().revision;
  core.changed([{ path: "main.fol", bytes: bytes("disk again\n") }]);
  const conflict = await a.changes(before, 1);
  assert.deepEqual(conflict.changes.map((c) => c.kind), ["conflict"]);
  assert.equal(a.open("main.fol").text, "mine disk\n", "the unsaved text is kept");

  // Saving writes it, and every window hears of the save, the saver too;
  // the same bytes coming back from disk change nothing.
  const beforeSave = core.info().revision;
  const state = a.save("main.fol");
  assert.deepEqual((await a.changes(beforeSave, 1)).changes.map((c) => [c.kind, c.event.state.modified]), [["saved", false]]);
  assert.equal(state.modified, false);
  const write = sent.find((m) => m.type === "write");
  assert.equal(decode(write.bytes), "mine disk\n");
  const revision = core.info().revision;
  core.changed([{ path: "main.fol", bytes: bytes("mine disk\n") }]);
  assert.equal(core.info().revision, revision, "its own write");
});

test("what the watcher read before a write is not taken for a change on disk (#1968)", () => {
  const { core, a, sent } = opened();
  a.open("main.fol");
  const save = (text) => {
    a.transact("main.fol", "Typing", [{ op: "insertText", at: 0, text }], 1);
    a.save("main.fol");
    return a.open("main.fol").text;
  };
  const at = a.open("main.fol").text;
  const first = save("1");
  const second = save("2");
  const writes = sent.filter((m) => m.type === "write");
  const revision = core.info().revision;
  // Read before the first write, and between the two.
  core.changed([{ path: "main.fol", bytes: bytes(at) }]);
  core.wrote("main.fol", writes[0].id);
  core.changed([{ path: "main.fol", bytes: bytes(first) }]);
  core.changed([{ path: "main.fol", bytes: null }]);
  assert.equal(core.info().revision, revision, "older than its own writes");
  assert.equal(a.open("main.fol").text, second);
  // Once the last is on disk, the older text is a change like any other.
  core.wrote("main.fol", writes[1].id);
  core.changed([{ path: "main.fol", bytes: bytes(first) }]);
  assert.equal(a.open("main.fol").text, first);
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

test("a window reaches only its calls", () => {
  const { a } = opened();
  assert.equal(Object.getPrototypeOf(a), null);
  for (const name of Object.keys(a)) assert.equal(typeof a[name], "function", name);
  assert.equal(a.constructor, undefined);
  assert.equal(a.toString, undefined);
  assert.deepEqual(Object.keys(a).sort(), [
    "addFile", "addNote", "blockAt", "builds", "canShowHidden", "carets", "changes", "check", "commentAreas", "commentEdits", "comments", "complete", "composing", "contributions", "copyMarkup",
    "deckManifest", "deckSteps", "definition", "definitionEdit", "definitions", "deleteFile", "docxOutline",
    "dropBlock", "editSettings", "elementStyle", "exportBuilds", "exportPlan", "filePaths", "floatTargets", "formatElement", "formatFloat", "formulaSpeech", "glyphs",
    "graphic",
    "graphicEdit", "graphicLabel", "handles", "hover", "info", "insertMenu", "insertable", "inspect", "inspectorForm", "labels",
    "layout", "liveSamples", "marginColumn", "marginNotes", "masters", "mathEdit", "mathFormula", "mathText", "moveNote", "moveStep",
    "newFile", "noteAnchor", "open", "outline", "outlineDrop", "pageMirror", "pageOf",
    "promote", "redo", "rename", "renameFile", "resizeColumn", "resizeObject", "save", "saved", "selectableAt", "setDeclaration", "setMasterProperty", "setSamples",
    "setSteps", "settings", "sourceAreas", "sourceAt", "spelling", "squiggles", "styleRules", "styles", "stylesheets", "suggest", "tableColumns", "transact",
    "typedCaret", "undo",
  ]);
});

test("a window reaches the project's style editing, builds filled in", () => {
  const { a } = opened();
  assert.deepEqual(a.stylesheets(), ["styles/main.fsty"]);
  assert.deepEqual(a.styleRules("styles/main.fsty"), [{ path: "styles/main.fsty" }]);
  assert.deepEqual(a.setDeclaration({ path: "styles/main.fsty", start: 0 }, "color", "red").files[0].text, "color: red;");
  assert.deepEqual(a.elementStyle({ variant: "exam" }, "main.fol", 3),
    { target: "pdf", variant: "exam", path: "main.fol", byte: 3, end: null });
  assert.deepEqual(a.formatElement({ target: "pptx", variant: "slides" }, "main.fol", 3, undefined, "color", null).asked,
    ["pptx", "slides", "main.fol", 3, null, "color", null]);
  assert.deepEqual(a.promote("main.fol", 5, { kind: "id" }).asked, ["main.fol", 5, { kind: "id" }]);
  assert.deepEqual(a.masters(), { pages: [], slides: [], layouts: [] });
  assert.deepEqual(a.setMasterProperty(null, { kind: "layout", name: "x" }, "margin", "1cm").asked,
    [null, { kind: "layout", name: "x" }, "margin", "1cm"]);
});

test("a window reaches inspector forms, the insert menu and the DOCX outline", () => {
  const { a, core } = opened();
  assert.deepEqual(a.inspectorForm({ variant: "exam" }, "main.fol", 3, undefined, "pl").asked,
    ["pdf", "exam", "main.fol", 3, null, "pl"]);
  assert.deepEqual(a.insertMenu("pl"), [{ label: "question (pl)" }]);
  assert.deepEqual(a.docxOutline("exam", null).asked, ["exam", null]);
  // An older addon: no form (the panels make one of the fields' types),
  // no menu (they offer `insertable`) and no outline.
  const project = core.panels;
  const had = [project.inspectorForm, project.insertMenu, project.docxOutline];
  project.inspectorForm = undefined;
  project.insertMenu = undefined;
  project.docxOutline = undefined;
  try {
    assert.equal(a.inspectorForm({}, "main.fol", 3), null);
    assert.deepEqual(a.insertMenu("en"), []);
    assert.throws(() => a.docxOutline(null, null), /no DOCX outline/);
  } finally {
    [project.inspectorForm, project.insertMenu, project.docxOutline] = had;
  }
});

test("a window reaches definitions, renames and Edit source", () => {
  const { a, core } = opened();
  assert.deepEqual(a.definition("main.fol", 4), [{ kind: "source", path: "main.fol", range: { start: 4, end: 4 } }]);
  assert.deepEqual(a.rename("main.fol", 4, "b").asked, ["main.fol", 4]);
  assert.deepEqual(a.sourceAt({ variant: "exam" }, 0, 10, 20).asked, ["pdf", "exam", null, 0, 10, 20]);
  // An addon before API 0.2.14: nothing found, and a rename says why not.
  const project = core.panels;
  const had = [project.definition, project.rename, project.sourceAt];
  project.definition = undefined;
  project.rename = undefined;
  project.sourceAt = undefined;
  try {
    assert.deepEqual(a.definition("main.fol", 4), []);
    assert.throws(() => a.rename("main.fol", 4, "b"), /cannot rename/);
    assert.equal(a.sourceAt({}, 0, 1, 1), null);
  } finally {
    [project.definition, project.rename, project.sourceAt] = had;
  }
});

test("an addon before style editing says so", () => {
  const { a, core } = opened();
  const project = core.panels;
  const had = project.masters;
  project.masters = undefined;
  try {
    assert.throws(() => a.stylesheets(), /does not edit styles/);
  } finally {
    project.masters = had;
  }
});

// A stand-in for folio-node's `Typing`: a keystroke into a settled
// layout sets page 0 again, as long as the text is the layout's.
class FakeTyping {
  static made = [];
  constructor(target, variant) {
    this.build = [target, variant];
    this.settled = null;
    this.pending = null;
    this.settles = 0;
    FakeTyping.made.push(this);
  }
  settle(project) {
    this.settles += 1;
    this.pending = null;
    this.settled = project.text("main.fol");
    return true;
  }
  typeText(project, path, start, end, text) {
    if (this.pending) throw new Error("the last keystroke is not in the project");
    const now = project.text(path);
    this.pending = now.slice(0, start) + text + now.slice(end);
    if (this.settled !== now) return { page: null, list: null, optimal: false, slow: "stale" };
    this.settled = this.pending;
    return { page: 0, list: bytes(`fast ${text}`), optimal: true, slow: null };
  }
  discard() { this.pending = null; this.settled = null; }
  caret(project) {
    return this.pending !== null && project.text("main.fol") === this.pending ? JSON.stringify({ typed: true }) : null;
  }
}

test("a window's keystrokes take the typing fast path of the build it lays out", async () => {
  FakeTyping.made = [];
  const typingAddon = { ...addon, Typing: FakeTyping };
  const core = new StudioCore(typingAddon, () => {});
  core.open("paper", [
    { path: "folio.toml", bytes: bytes('[project]\nentry = "main.fol"\n') },
    { path: "main.fol", bytes: bytes("one\ntwo\n") },
  ]);
  const a = windowApi(core, 1);
  const b = windowApi(core, 2);
  a.open("main.fol");
  // Before a layout there is no fast path.
  let event = a.transact("main.fol", "Typing", [{ op: "insertText", at: 0, text: "x" }], 1);
  assert.equal(event.page, undefined);
  assert.equal(FakeTyping.made.length, 0);
  a.layout({ target: "pdf", variant: "exam", version: null });
  assert.equal(FakeTyping.made.length, 1);
  assert.deepEqual(FakeTyping.made[0].build, ["pdf", "exam"]);
  event = a.transact("main.fol", "Typing", [{ op: "insertText", at: 1, text: "y" }], 1);
  assert.deepEqual(event.page, { index: 0, list: bytes("fast y") });
  assert.deepEqual(a.typedCaret(), { typed: true }, "the typed page's caret stops, as an object");
  // Another window hears of the edit without the page of a's build.
  const heard = await b.changes(0, 1);
  const edit = heard.changes.find((c) => c.kind === "edit" && c.event.changes[0][0].text === "y");
  assert.ok(edit);
  assert.equal(edit.event.page, undefined);
  // Another window's edit leaves a's layout behind: the full path.
  b.transact("main.fol", "Typing", [{ op: "insertText", at: 0, text: "z" }], 2);
  event = a.transact("main.fol", "Typing", [{ op: "insertText", at: 0, text: "w" }], 1);
  assert.equal(event.page, undefined);
  // A layout of the same build settles the same typist; another build makes a new one.
  a.layout({ target: "pdf", variant: "exam", version: null });
  assert.equal(FakeTyping.made.length, 1);
  assert.equal(FakeTyping.made[0].settles, 2);
  a.layout({ target: "pdf", variant: "markscheme", version: null });
  assert.equal(FakeTyping.made.length, 2);
  // Builds that are not laid out page by page have none.
  a.layout({ target: "pdf", variant: "exam", version: "2" });
  event = a.transact("main.fol", "Typing", [{ op: "insertText", at: 0, text: "v" }], 1);
  assert.equal(event.page, undefined);
  assert.equal(a.typedCaret(), null);
  // A project opened again needs a layout of its own first.
  a.layout({ target: "pdf", variant: "exam", version: null });
  core.open("paper", [
    { path: "folio.toml", bytes: bytes('[project]\nentry = "main.fol"\n') },
    { path: "main.fol", bytes: bytes("one\ntwo\n") },
  ]);
  a.open("main.fol");
  event = a.transact("main.fol", "Typing", [{ op: "insertText", at: 0, text: "u" }], 1);
  assert.equal(event.page, undefined);
  assert.equal(a.typedCaret(), null);
});

test("a window's comments are drawn where the pages it laid out last show them", () => {
  const found = [];
  class FindPages extends FakePages {
    find(path, start, end) {
      found.push([path, start, end]);
      return [{ page: 0, x: start, y: 0, width: end - start, height: 10, glyphs: true }];
    }
  }
  class CommentProject extends FakeProject {
    pages(target, variant) {
      this.laidOut = { target, variant };
      return new FindPages(this.text("main.fol").split("\n").filter(Boolean));
    }
    comments(path) {
      const at = this.text(path).indexOf("/*?");
      return at < 0 ? [] : [{ id: "c1", start: 0, end: 3, resolved: false, text: "why?", quote: "one" }];
    }
    commentEdits(path, change) { return [{ start: 3, end: 3, text: ` /*? ${change.text} */`, asked: path }]; }
  }
  const core = new StudioCore({ ...addon, Project: { open: (s) => new CommentProject(s) } }, () => {});
  core.open("paper", [
    { path: "folio.toml", bytes: bytes('[project]\nentry = "main.fol"\n') },
    { path: "main.fol", bytes: bytes("one/*? why? */\ntwo\n") },
  ]);
  const a = windowApi(core, 1);
  a.open("main.fol");
  assert.equal(a.comments("main.fol")[0].text, "why?");
  assert.deepEqual(a.commentEdits("main.fol", { kind: "add", start: 0, end: 3, author: "", text: "how?" }),
    [{ start: 3, end: 3, text: " /*? how? */", asked: "main.fol" }]);
  assert.equal(a.commentAreas(0, "main.fol"), null, "nothing laid out yet");
  const { token } = a.layout({ target: "pdf", variant: "exam", version: null });
  assert.deepEqual(a.commentAreas(token, "main.fol"),
    [{ start: 0, end: 3, resolved: false, areas: [{ page: 0, x: 0, y: 0, width: 3, height: 10, glyphs: true }] }]);
  assert.deepEqual(found, [["main.fol", 0, 3]]);
  assert.equal(a.commentAreas(token + 1, "main.fol"), null, "another layout's");
  // Any bytes, as the floating toolbar asks for an object's (#1569).
  assert.deepEqual(a.sourceAreas(token, "main.fol", 0, 3), [{ page: 0, x: 0, y: 0, width: 3, height: 10, glyphs: true }]);
  assert.equal(a.sourceAreas(token + 1, "main.fol", 0, 3), null, "another layout's");
  // An edit since leaves the pages behind the comments' bytes.
  a.transact("main.fol", "Typing", [{ op: "insertText", at: 0, text: "z" }], 1);
  assert.equal(a.commentAreas(token, "main.fol"), null);
  assert.equal(a.sourceAreas(token, "main.fol", 0, 3), null);
  // An addon before API 0.2.23 reads none.
  const old = new StudioCore(addon, () => {});
  old.open("paper", [
    { path: "folio.toml", bytes: bytes('[project]\nentry = "main.fol"\n') },
    { path: "main.fol", bytes: bytes("one\n") },
  ]);
  const w = windowApi(old, 1);
  assert.throws(() => w.comments("main.fol"), /0\.2\.23/);
  w.layout({ target: "pdf", variant: "exam", version: null });
  assert.equal(w.commentAreas(1, "main.fol"), null);
});

test("a window lays out what the variant hides on request, without the typing fast path", () => {
  FakeTyping.made = [];
  class GhostProject extends FakeProject {
    ghostPages(target, variant, version) {
      this.ghosted = [target, variant, version];
      return new FakePages(["faded"]);
    }
  }
  const ghostAddon = { ...addon, Typing: FakeTyping, Project: { open: (s) => new GhostProject(s) } };
  const core = new StudioCore(ghostAddon, () => {});
  core.open("paper", [
    { path: "folio.toml", bytes: bytes('[project]\nentry = "main.fol"\n') },
    { path: "main.fol", bytes: bytes("one\ntwo\n") },
  ]);
  const a = windowApi(core, 1);
  a.open("main.fol");
  assert.equal(a.canShowHidden(), true);
  const layout = a.layout({ target: "pdf", variant: "exam", version: null, ghosts: true });
  assert.deepEqual(layout.lists, [bytes("faded")]);
  assert.deepEqual(core.panels.ghosted, ["pdf", "exam", null]);
  // Keystrokes take the full path: the fast path lays out the variant's own pages.
  assert.equal(FakeTyping.made.length, 0);
  const event = a.transact("main.fol", "Typing", [{ op: "insertText", at: 0, text: "x" }], 1);
  assert.equal(event.page, undefined);
  // Without the box, the variant's own pages and the fast path again.
  assert.deepEqual(a.layout({ target: "pdf", variant: "exam", version: null }).lists, [bytes("xone"), bytes("two")]);
  assert.equal(FakeTyping.made.length, 1);

  // A point of the faded pages is looked up on them, and of the own pages on those.
  core.panels.ghostSourceAt = (...args) => ({ ghost: args });
  a.layout({ target: "pdf", variant: "exam", version: null, ghosts: true });
  assert.deepEqual(a.sourceAt({ target: "pdf", variant: "exam" }, 0, 1, 2), { ghost: ["pdf", "exam", null, 0, 1, 2] });
  a.layout({ target: "pdf", variant: "exam", version: null });
  assert.deepEqual(a.sourceAt({ target: "pdf", variant: "exam" }, 0, 1, 2).asked, ["pdf", "exam", null, 0, 1, 2]);

  // An addon before API 0.2.25 cannot.
  const { a: old } = opened();
  assert.equal(old.canShowHidden(), false);
  assert.throws(() => old.layout({ target: "pdf", variant: "exam", version: null, ghosts: true }), /0\.2\.25/u);
});

test("a window's spelling is of the pages it laid out last, while the sources are theirs", async () => {
  const overlays = [];
  class SpellPages extends FakePages {
    overlay(page, request) { overlays.push([page, request]); return bytes(`overlay ${page}`); }
  }
  class SpellProject extends FakeProject {
    pages(target, variant) {
      this.laidOut = { target, variant };
      return new SpellPages(this.text("main.fol").split("\n").filter(Boolean));
    }
    spelling(target, variant, version) {
      this.spelled = [target, variant, version];
      const text = this.text("main.fol");
      const at = text.indexOf("teh");
      return at < 0 ? [] : [{ path: "main.fol", start: at, end: at + 3, word: "teh", lang: "en" }];
    }
    spellingAsync(target, variant, version) {
      // The first is cancelled, as by a save meanwhile.
      this.asyncCalls = (this.asyncCalls ?? 0) + 1;
      if (this.asyncCalls === 1) return Promise.reject(new Error("cancelled"));
      return new Promise((resolve) => setTimeout(() => resolve(this.spelling(target, variant, version)), 5));
    }
    suggest(lang, word) { return word === "teh" ? ["the", "ten"] : []; }
    correction(m, s) {
      if (this.text(m.path).slice(m.start, m.end) !== m.word) throw new Error(`${m.word} is no longer there`);
      return [{ op: "editSource", range: { start: m.start, end: m.end }, text: s }];
    }
  }
  const core = new StudioCore({ ...addon, Project: { open: (s) => new SpellProject(s) } }, () => {});
  core.open("paper", [
    { path: "folio.toml", bytes: bytes('[project]\nentry = "main.fol"\n') },
    { path: "main.fol", bytes: bytes("one teh\ntwo\n") },
  ]);
  const a = windowApi(core, 1);
  const b = windowApi(core, 2);
  a.open("main.fol");
  assert.equal((await a.spelling()), null, "nothing laid out yet");
  const layout = a.layout({ target: "pdf", variant: "exam", version: null });
  const answer = await a.spelling();
  assert.equal(answer.token, layout.token);
  assert.deepEqual(core.panels.spelled, ["pdf", "exam", null], "the laid-out build");
  assert.deepEqual(answer.misspellings.map((m) => m.word), ["teh"]);
  assert.deepEqual(a.squiggles(answer.token, 1), bytes("overlay 1"), "a page a call");
  assert.deepEqual(overlays, [[1, { misspellings: [{ path: "main.fol", start: 4, end: 7 }] }]]);
  assert.equal(a.squiggles(answer.token, 2), null, "no such page");
  assert.equal(a.squiggles(answer.token + 1, 0), null, "another layout's");
  // A save changes no source: the pages are still the text's.
  a.save("main.fol");
  assert.notEqual((await a.spelling()), null);
  assert.deepEqual(a.suggest("en", "teh"), ["the", "ten"]);

  // An edit since, from any window, leaves the pages behind the sources.
  b.transact("main.fol", "Typing", [{ op: "insertText", at: 0, text: "z" }], 1);
  assert.equal((await a.spelling()), null);
  assert.equal(a.squiggles(answer.token, 0), null, "the pages are behind the sources");
  // A correction is checked against the source as it stands, not as the
  // window last saw it, and made in one step.
  const correct = (m, suggestion) =>
    a.transact("main.fol", "Correct spelling", [{ op: "correctSpelling", misspelling: m, suggestion }], 3);
  assert.throws(() => correct(answer.misspellings[0], "the"), /no longer there/);
  assert.throws(() => a.transact("paper.fol", "Correct spelling",
    [{ op: "correctSpelling", misspelling: answer.misspellings[0], suggestion: "the" }], 3),
  /misspelling of the file it edits/, "a misspelling of another file");
  const corrected = correct({ ...answer.misspellings[0], start: 5, end: 8 }, "the");
  assert.deepEqual(corrected.changes, [[{ start: 5, end: 8, text: "the" }]]);
  assert.equal(FakeEditor.buffers.get("main.fol"), "zone the\ntwo\n");
  const heard = await b.changes(0, 1);
  assert.ok(heard.changes.some((c) => c.kind === "edit" && c.event.changes[0][0].text === "the"), "other windows hear of it");
  a.layout({ target: "pdf", variant: "exam", version: null });
  assert.notEqual((await a.spelling()), null);
  // An edit while the check runs makes its answer out of date.
  const pending = a.spelling();
  b.transact("main.fol", "Typing", [{ op: "insertText", at: 0, text: "y" }], 1);
  assert.equal(await pending, null);
  // An addon before spell checking answers none.
  const old = new StudioCore(addon, () => {});
  old.open("paper", [
    { path: "folio.toml", bytes: bytes('[project]\nentry = "main.fol"\n') },
    { path: "main.fol", bytes: bytes("one\n") },
  ]);
  const c = windowApi(old, 1);
  c.layout({ target: "pdf", variant: null, version: null });
  assert.equal((await c.spelling()), null);
  assert.deepEqual(c.suggest("en", "teh"), []);
  c.open("main.fol");
  assert.throws(() => c.transact("main.fol", "Correct spelling",
    [{ op: "correctSpelling", misspelling: { path: "main.fol", start: 0, end: 1, word: "o", lang: "en" }, suggestion: "a" }],
    1), /does not correct/);
});

test("a window exports the builds where the manifest puts them, and says which compiler built them", async () => {
  const { core, a, sent } = opened();
  assert.deepEqual(core.info().pin, { pinned: "0.1.0", compiler: "0.0.0", matches: false });
  const exported = await a.exportBuilds(null);
  assert.deepEqual(exported.pin, { pinned: "0.1.0", compiler: "0.0.0", matches: false });
  assert.deepEqual(exported.files.map((f) => f.path), ["out/main-exam.pdf", "out/main-slides.pptx"]);
  assert.equal(exported.files[0].warnings, 1);
  // What the export dialog shows of each (#1571): the leak check, the
  // warnings and a Word or PowerPoint file's export report.
  assert.equal(exported.files[0].leaks, "passed");
  assert.deepEqual(exported.files[0].diagnostics, [{ severity: "warning", code: null, message: "careful", at: null, hints: [] }]);
  assert.equal(exported.files[0].report, null);
  assert.deepEqual(exported.files[1].report, [{ kind: "font", family: "Inter", embedded: false }]);
  const writes = sent.filter((m) => m.type === "export");
  assert.deepEqual(writes.map((m) => m.path), ["out/main-exam.pdf", "out/main-slides.pptx"]);
  assert.equal(new TextDecoder().decode(writes[0].bytes), "pdf:one\ntwo\n");
  // With what it must not replace: the files this build read, and those any
  // other build reads (#1826).
  assert.deepEqual([...new Set(writes[0].read.map((f) => f.path))], ["main.fol", "school.potx", "marks.csv"]);
  // An output is no source: the project's files do not keep it.
  assert.equal(core.panels.store.read("out/main-exam.pdf"), null);
  // One build; an undeclared one says why.
  const one = await a.exportBuilds([{ target: "docx", variant: "exam", version: null }]);
  assert.equal(one.files[0].path, null);
  assert.match(one.files[0].problem, /undeclared/);
});

test("an export the folder refuses says so, and is not listed as written", async () => {
  const sent = [];
  const core = answering(sent, new Set(["out/main-exam.pdf"]));
  assert.equal(core.open("paper", [
    { path: "folio.toml", bytes: bytes("[project]\nentry = \"main.fol\"\n") },
    { path: "main.fol", bytes: bytes("one\n") },
  ]), null);
  const exported = await windowApi(core, 1).exportBuilds(null);
  assert.deepEqual(exported.files.map((f) => f.path), [null, "out/main-slides.pptx"]);
  assert.match(exported.files[0].problem, /is there already/);
});

test("the export dialog's plan lists every build but the live one with where it writes", () => {
  const { a, core } = opened();
  assert.deepEqual(a.exportPlan(), {
    pin: { pinned: "0.1.0", compiler: "0.0.0", matches: false },
    checksLeaks: true,
    builds: [
      { build: { variant: "exam", version: null, target: "pdf" }, path: "out/main-exam.pdf" },
      { build: { variant: "slides", version: null, target: "pptx" }, path: "out/main-slides.pptx" },
    ],
  });
  // An addon before 0.2.41 cannot say whether builds are checked.
  const project = core.panels;
  const had = project.checksLeaks;
  project.checksLeaks = undefined;
  try {
    assert.equal(a.exportPlan().checksLeaks, null);
  } finally {
    project.checksLeaks = had;
  }
});

test("a build that leaks is written nowhere and says what leaked", async () => {
  const { a, sent } = opened();
  a.transact("main.fol", "Type", [{ op: "editSource", range: { start: 0, end: 0 }, text: "leak " }], null);
  const exported = await a.exportBuilds([{ target: "pdf", variant: "exam", version: null }]);
  assert.equal(exported.files[0].path, null);
  assert.equal(exported.files[0].leaks, "leaked");
  assert.deepEqual(exported.files[0].leakMessages, ["the answer reaches the paper (main.fol, line 1)"]);
  assert.equal(sent.filter((m) => m.type === "export").length, 0);
  // A file whose text the check could not search is written, and not passed.
  a.transact("main.fol", "Type", [{ op: "editSource", range: { start: 0, end: 5 }, text: "unread " }], null);
  const unread = await a.exportBuilds([{ target: "pdf", variant: "exam", version: null }]);
  assert.equal(unread.files[0].path, "out/main-exam.pdf");
  assert.equal(unread.files[0].leaks, "incomplete");
  assert.deepEqual(unread.files[0].leakMessages, ["its text was not read"]);
  // One that could not be read back whole is an error: nothing is written,
  // and the leak check is not passed (#1841).
  const before = sent.filter((m) => m.type === "export").length;
  a.transact("main.fol", "Type", [{ op: "editSource", range: { start: 0, end: 7 }, text: "long " }], null);
  const long = await a.exportBuilds([{ target: "pdf", variant: "exam", version: null }]);
  assert.equal(long.files[0].path, null);
  assert.equal(long.files[0].leaks, "incomplete");
  assert.deepEqual(long.files[0].leakMessages, ["page 3 was not read"]);
  assert.equal(sent.filter((m) => m.type === "export").length, before);
});

test("a build with errors exports nothing", async () => {
  const { a, sent } = opened();
  a.transact("main.fol", "Type", [{ op: "editSource", range: { start: 0, end: 0 }, text: "fail " }], null);
  const exported = await a.exportBuilds([{ target: "pdf", variant: "exam", version: null }]);
  assert.equal(exported.files[0].path, null);
  assert.equal(exported.files[0].errors, 1);
  // Not checked for leaks: it failed before its file was written.
  assert.equal(exported.files[0].leaks, null);
  assert.equal(sent.filter((m) => m.type === "export").length, 0);
});

test("a window reaches the mirror of a page", () => {
  const { a, core } = opened();
  assert.equal(a.pageMirror({ variant: "exam" }, 0)[0].text, "pdf exam");
  assert.equal(a.pageMirror({ variant: "exam" }, 3), null);
  const project = core.panels;
  const had = project.pageMirror;
  project.pageMirror = undefined;
  try {
    assert.equal(a.pageMirror({}, 0), null);
  } finally {
    project.pageMirror = had;
  }
});

test("a build an edit cancels is reported, and the others are still exported", async () => {
  const { a, core, sent } = opened();
  const project = core.panels;
  const had = project.compileAsync;
  project.compileAsync = async function (target, variant, version) {
    if (variant === "exam") throw Object.assign(new Error("cancelled"), { code: "Cancelled" });
    return had.call(this, target, variant, version);
  };
  try {
    const exported = await a.exportBuilds(null);
    assert.equal(exported.files[0].path, null);
    assert.equal(exported.files[0].problem, "cancelled");
    assert.equal(exported.files[1].path, "out/main-slides.pptx");
    assert.deepEqual(sent.filter((m) => m.type === "export").map((m) => m.path), ["out/main-slides.pptx"]);
  } finally {
    project.compileAsync = had;
  }
});

test("a window reaches the step editor's core, which changes nothing itself", () => {
  const { a, core } = opened();
  assert.equal(a.deckSteps({ variant: "exam" }), null);
  assert.deepEqual(a.deckSteps({ target: "pptx", variant: "exam" })[0].asked, ["pptx", "exam"]);
  assert.deepEqual(a.moveStep({}, "main.fol", 3, undefined, 2).asked, ["moveStep", "pdf", null, "main.fol", 3, null, 2]);
  assert.deepEqual(a.setSteps({}, "main.fol", 3, 9, "2-").asked, ["setSteps", "pdf", null, "main.fol", 3, 9, "2-"]);
  assert.deepEqual(a.liveSamples({}, "main.fol", 3).asked, ["liveSamples", "pdf", null, "main.fol", 3, null]);
  assert.deepEqual(a.setSamples({}, "main.fol", 3, 9, [[["x", "1"]]]).asked,
    ["setSamples", "pdf", null, "main.fol", 3, 9, [[["x", "1"]]]]);
  assert.equal(FakeEditor.buffers.get("main.fol") ?? core.panels.text("main.fol"), "one\ntwo\n");
  // An addon before API 0.2.17 says why.
  const had = core.panels.moveStep;
  core.panels.moveStep = undefined;
  try {
    assert.throws(() => a.deckSteps({}), /0\.2\.17/u);
  } finally {
    core.panels.moveStep = had;
  }
});

test("a window reads drawings and drags them, its drags shared with other windows", async () => {
  const { a, b } = opened();
  assert.deepEqual(a.graphic({ variant: "exam" }, "main.fol", 3).asked, ["pdf", "exam", "main.fol", 3]);
  assert.deepEqual(a.graphicLabel({}, "main.fol", 3, 1, 10, 20).asked, ["pdf", null, "main.fol", 3, 1, 10, 20]);
  a.open("main.fol");
  const event = a.graphicEdit("main.fol", "Drag point", { op: "setPoint", point: { start: 0, end: 3 }, x: 1, y: 2 }, 7);
  assert.equal(FakeEditor.buffers.get("main.fol"), "(1, 2)\ntwo\n");
  const seen = await b.changes(0, 1);
  assert.ok(seen.changes.some((c) => c.kind === "edit" && c.event.path === "main.fol"), "the other window is told");
  assert.equal(event.path, "main.fol");
});

test("a window reads formulas and edits them, its edits shared with other windows", async () => {
  const { a, b } = opened();
  a.open("main.fol");
  assert.deepEqual(a.mathFormula("main.fol", 2), { path: "main.fol", at: 2 });
  assert.equal(a.mathText("main.fol"), "one\ntwo\n");
  const made = a.mathEdit("main.fol", "Type", { op: "insertText", at: 0, text: "x" }, 3);
  assert.equal(FakeEditor.buffers.get("main.fol"), "xone\ntwo\n");
  assert.equal(made.event.path, "main.fol");
  const seen = await b.changes(0, 1);
  assert.ok(seen.changes.some((c) => c.kind === "edit" && c.event.path === "main.fol"), "the other window is told");
});

test("a file brought in goes under assets/, by a safe name not taken (#160)", () => {
  const taken = new Set(["assets/wave.png", "assets/wave-2.png"]);
  assert.equal(assetPath("wave.PNG", new Set()), "assets/wave.png");
  assert.equal(assetPath("wave.png", taken), "assets/wave-3.png");
  // A file system that folds case would replace `photo.PNG`.
  assert.equal(assetPath("photo.PNG", new Set(["assets/photo.PNG"])), "assets/photo-2.png");
  assert.equal(assetPath("My photo (1).jpg", new Set()), "assets/My-photo-1.jpg");
  assert.equal(assetPath("C:\\Users\\a\\Wykres siły.csv", new Set()), "assets/Wykres-siły.csv");
  assert.equal(assetPath("..", new Set()), "assets/file");
  assert.equal(assetPath(".hidden", new Set()), "assets/hidden");
});

test("a path typed for a project file is checked (#1568)", () => {
  assert.equal(projectFilePath(" styles/extra.fsty ", new Set()), "styles/extra.fsty");
  for (const bad of ["", "/abs.fol", "a//b.fol", "../out.fol", "./a.fol", "a\\b.fol", "c:x.fol", "dot.", "a /b.fol"]) {
    assert.throws(() => projectFilePath(bad, new Set()), /not a path in the project/, bad);
  }
  assert.throws(() => projectFilePath("Main.fol", new Set(["main.fol"])), /taken/);
  assert.throws(() => projectFilePath(".git/config.fol", new Set()), /not a path in the project/);
  assert.throws(() => projectFilePath("assets", new Set(["assets/"])), /taken/);
  assert.throws(() => projectFilePath("main.fol/x.fol", new Set(["main.fol"])), /a file, not a folder/);
});

test("a window makes, renames and deletes files, never the project's own (#1568)", async () => {
  const { a, core, sent } = opened();
  assert.equal(await a.newFile("notes.fol", "= Notes\n"), "notes.fol");
  await assert.rejects(a.newFile("data.csv", ""), /source \(.fol\) or a stylesheet/);
  await assert.rejects(a.newFile("main.fol", ""), /taken/);
  assert.equal(await a.renameFile("notes.fol", "parts/notes.fol"), "parts/notes.fol");
  assert.deepEqual(core.filePaths(), ["folio.toml", "main.fol", "paper.fol", "parts/notes.fol"]);
  // A rename is one step on disk, a change of case alone too.
  sent.length = 0;
  assert.equal(await a.renameFile("parts/notes.fol", "parts/Notes.fol"), "parts/Notes.fol");
  assert.deepEqual(sent.filter((m) => m.type === "write" || m.type === "remove" || m.type === "rename")
    .map(({ id: _, ...m }) => m), [{ type: "rename", from: "parts/notes.fol", to: "parts/Notes.fol" }]);
  assert.equal(await a.renameFile("parts/Notes.fol", "parts/Notes.fol"), "parts/Notes.fol");
  assert.ok(core.filePaths().includes("parts/Notes.fol"), "renaming to itself keeps the file");
  await assert.rejects(a.renameFile("parts/Notes.fol", "folio.lock"), /project's own/);
  await assert.rejects(a.renameFile("parts/Notes.fol", "parts/notes.csv"), /keeps its extension/);
  a.deleteFile("parts/Notes.fol");
  assert.deepEqual(core.filePaths(), ["folio.toml", "main.fol", "paper.fol"]);
  assert.throws(() => a.deleteFile("folio.toml"), /project's own/);
  await assert.rejects(a.renameFile("paper.fol", "x.fol"), /entry file/);
  assert.throws(() => a.deleteFile("gone.fol"), /not a file of the project/);
});

test("a new or renamed file never replaces one the project's read left out (#1568)", async () => {
  const core = answering([]);
  assert.equal(core.open("paper", [
    { path: "folio.toml", bytes: bytes('[project]\nentry = "paper.fol"\n') },
    { path: "paper.fol", bytes: bytes("") },
    { path: "other.fol", bytes: bytes("") },
  ], ["huge.fol"]), null);
  const a = windowApi(core, 1);
  await assert.rejects(a.newFile("Huge.fol", ""), /taken/);
  await assert.rejects(a.renameFile("other.fol", "huge.fol"), /taken/);
});

test("a rename never takes a name another file has in another case (#1568)", async () => {
  const core = answering([]);
  assert.equal(core.open("paper", [
    { path: "folio.toml", bytes: bytes('[project]\nentry = "paper.fol"\n') },
    { path: "paper.fol", bytes: bytes("") },
    { path: "A.fol", bytes: bytes("") },
    { path: "a.fol", bytes: bytes("") },
  ]), null);
  await assert.rejects(windowApi(core, 1).renameFile("A.fol", "a.fol"), /taken/);
});

test("a file the disk refuses to make or move is not taken (#1568)", async () => {
  const core = answering([], new Set(["late.fol", "moved.fol"]));
  assert.equal(core.open("paper", [
    { path: "folio.toml", bytes: bytes('[project]\nentry = "paper.fol"\n') },
    { path: "paper.fol", bytes: bytes("") },
    { path: "other.fol", bytes: bytes("x") },
  ]), null);
  const a = windowApi(core, 1);
  await assert.rejects(a.newFile("late.fol", ""), /there already/);
  await assert.rejects(a.renameFile("other.fol", "moved.fol"), /there already/);
  assert.deepEqual(core.filePaths(), ["folio.toml", "other.fol", "paper.fol"]);
});

test("while a file is renamed, it is not saved and the watcher's word on it waits (#1568)", async () => {
  let core = null;
  let during = null;
  core = new StudioCore(addon, (m) => {
    if (m.type === "rename") {
      const refused = (f) => { try { f(); return null; } catch (e) { return e.message; } };
      during = {
        save: refused(() => core.save("other.fol")),
        remove: refused(() => core.deleteFile("other.fol")),
      };
      // The watcher sees the old name go before the main process answers.
      core.changed([{ path: "other.fol", bytes: null }, { path: "moved.fol", bytes: bytes("x") }]);
      queueMicrotask(() => core.done(m.id, null));
    }
  });
  assert.equal(core.open("paper", [
    { path: "folio.toml", bytes: bytes('[project]\nentry = "paper.fol"\n') },
    { path: "paper.fol", bytes: bytes("") },
    { path: "other.fol", bytes: bytes("x") },
  ]), null);
  assert.equal(await windowApi(core, 1).renameFile("other.fol", "moved.fol"), "moved.fol");
  assert.match(during.save, /being renamed/);
  assert.match(during.remove, /being renamed/);
  assert.deepEqual(core.filePaths(), ["folio.toml", "moved.fol", "paper.fol"]);
});

test("windows hear of files that come and go, a deleted file the watcher read late among them (#1859)", async () => {
  const { core, a, b } = opened();
  let since = core.info().revision;
  // Whether each window hears that the list changed since the last look, and the list.
  const look = async () => {
    const heard = [];
    for (const w of [a, b]) heard.push((await w.changes(since, 1)).changes.some((c) => c.kind === "files"));
    since = core.info().revision;
    return [...heard, core.filePaths().includes("main.fol")];
  };
  a.deleteFile("main.fol");
  assert.deepEqual(await look(), [true, true, false]);
  // The watcher read the file before it went from the disk; a window that
  // lists the files now has it again.
  core.changed([{ path: "main.fol", bytes: bytes("one\ntwo\n") }]);
  assert.deepEqual(await look(), [true, true, true]);
  // Then it reports the removal, of a file no buffer holds.
  core.changed([{ path: "main.fol", bytes: null }]);
  assert.deepEqual(await look(), [true, true, false]);
  // Other bytes in a file there already change no list.
  core.changed([{ path: "paper.fol", bytes: bytes("three\n") }]);
  assert.deepEqual(await look(), [false, false, false]);
});

test("a file deleted on disk under its unsaved edits is listed again once saved (#1859)", async () => {
  const { core, a, b } = opened();
  a.open("main.fol");
  a.transact("main.fol", "Typing", [{ op: "insertText", at: 0, text: "x" }], 1);
  const kinds = async (since) => (await b.changes(since, 1)).changes.map((c) => c.kind);
  let since = core.info().revision;
  core.changed([{ path: "main.fol", bytes: null }]);
  assert.ok((await kinds(since)).includes("files"));
  since = core.info().revision;
  a.save("main.fol");
  assert.deepEqual(await kinds(since), ["saved", "files"]);
  assert.ok(core.filePaths().includes("main.fol"));
});

test("a new file goes into the project's folder of that name, whatever its case (#1568)", async () => {
  const core = answering([]);
  assert.equal(core.open("paper", [
    { path: "folio.toml", bytes: bytes('[project]\nentry = "paper.fol"\n') },
    { path: "paper.fol", bytes: bytes("") },
    { path: "chapters/two.fol", bytes: bytes("") },
  ]), null);
  const a = windowApi(core, 1);
  assert.equal(await a.newFile("Chapters/one.fol", ""), "chapters/one.fol");
  assert.equal(await a.renameFile("chapters/two.fol", "CHAPTERS/two.fol"), "chapters/two.fol", "nothing to move");
});

// ---- Autosave, and saving before the session ends (#2033) ----

/** A core that saves by itself after 20 ms, whose writes reach `disk` as the main process makes them. */
function autosaving() {
  const sent = [];
  const disk = new Map([["folio.toml", "[project]\n"], ["main.fol", "one\n"], ["b.fol", "two\n"]]);
  const failing = new Map();
  const core = new StudioCore(addon, (m) => {
    sent.push(m);
    if (m.type !== "write") return;
    queueMicrotask(() => {
      const held = disk.get(m.path);
      const over = m.over === undefined ? undefined : m.over === null ? undefined : decode(m.over);
      if (failing.has(m.path)) core.wrote(m.path, m.id, failing.get(m.path));
      else if (m.over !== undefined && held !== over) core.wrote(m.path, m.id, "changed on disk", true);
      else {
        disk.set(m.path, decode(m.bytes));
        core.wrote(m.path, m.id);
      }
    });
  }, 20);
  assert.equal(core.open("paper", [...disk].map(([path, text]) => ({ path, bytes: bytes(text) }))), null);
  const a = windowApi(core, 1);
  const type = (text, path = "main.fol") => {
    a.open(path);
    return a.transact(path, "Typing", [{ op: "insertText", at: 0, text }], 1);
  };
  return { core, a, disk, failing, type, writes: () => sent.filter((m) => m.type === "write").length };
}
const pause = (ms) => new Promise((r) => setTimeout(r, ms));

test("files are saved by themselves once typing stops, and windows hear of it", async () => {
  const { a, disk, type, writes } = autosaving();
  const since = a.info().revision;
  for (const letter of "abc") {
    type(letter);
    await pause(5);
  }
  assert.equal(writes(), 0, "not while typing goes on");
  await pause(80);
  assert.equal(disk.get("main.fol"), "cbaone\n");
  assert.equal(writes(), 1);
  assert.equal(a.open("main.fol").state.modified, false);
  assert.deepEqual((await a.changes(since, 1)).changes.map((c) => c.kind), ["saved"]);
});

test("nothing is saved by itself while an input method composes, in a window that is still there", async () => {
  const { core, a, disk, type } = autosaving();
  a.composing(true);
  type("ni");
  await pause(80);
  assert.equal(disk.get("main.fol"), "one\n");
  a.composing(false);
  await pause(80);
  assert.equal(disk.get("main.fol"), "nione\n");
  a.composing(true);
  type("ha");
  core.left(1);
  await pause(80);
  assert.equal(disk.get("main.fol"), "hanione\n");
});

test("a file changed on disk is never saved over by itself, told by the watcher or not", async () => {
  for (const told of [true, false]) {
    const { core, a, disk, type } = autosaving();
    type("mine ");
    type("too ", "b.fol");
    disk.set("main.fol", "theirs\n");
    if (told) core.changed([{ path: "main.fol", bytes: bytes("theirs\n") }]);
    await pause(80);
    assert.equal(disk.get("main.fol"), "theirs\n");
    assert.equal(disk.get("b.fol"), "too two\n", "the others are saved");
    assert.deepEqual(a.open("main.fol"), { ...a.open("main.fol"), text: "mine one\n" });
    assert.equal(a.open("main.fol").state.modified, true);
    // The watcher tells of it late: the text here still stays.
    core.changed([{ path: "main.fol", bytes: bytes("theirs\n") }]);
    core.changed([{ path: "main.fol", bytes: bytes("theirs again\n") }]);
    assert.equal(a.open("main.fol").text, "mine one\n");
    // Before the session ends it is asked about, and saved where the answer says so.
    assert.deepEqual((await core.saveAll([])).map((u) => [u.path, u.reason]), [["main.fol", "changed"]]);
    assert.equal(disk.get("main.fol"), "theirs\n");
    assert.deepEqual(await core.saveAll(["main.fol"]), []);
    assert.equal(disk.get("main.fol"), "mine one\n");
    assert.equal(a.open("main.fol").state.modified, false);
  }
});

test("a file that could not be written is unsaved again, and is saved once it can be", async () => {
  const { core, a, disk, failing, type } = autosaving();
  failing.set("main.fol", "no space left");
  type("mine ");
  const since = a.info().revision;
  await pause(80);
  assert.equal(a.open("main.fol").state.modified, true);
  assert.deepEqual((await a.changes(since, 1)).changes.map((c) => c.kind), ["saved", "unsaved"]);
  assert.deepEqual(await core.saveAll([]), [{ path: "main.fol", reason: "failed", message: "no space left" }]);
  // What the disk still holds is no reason to give the text up.
  core.changed([{ path: "main.fol", bytes: bytes("one\n") }]);
  assert.equal(a.open("main.fol").text, "mine one\n");
  failing.clear();
  assert.deepEqual(await core.saveAll([]), []);
  assert.equal(disk.get("main.fol"), "mine one\n");
});

test("a save tells whether it reached the disk, once that is known", async () => {
  const sent = [];
  const core = new StudioCore(addon, (m) => { if (m.type === "write") sent.push(m); });
  core.open("paper", ["folio.toml", "main.fol", "b.fol"].map((path) => ({ path, bytes: bytes("") })));
  const a = windowApi(core, 1);
  assert.deepEqual(await a.saved([]), [], "nothing on its way");
  a.save("main.fol");
  a.save("b.fol");
  const answers = [];
  const answer = a.saved(["main.fol"]).then((files) => answers.push(...files));
  core.wrote("main.fol", sent[0].id, "the disk is full");
  await pause(5);
  assert.deepEqual(answers, [], "the other file is still on its way");
  core.wrote("b.fol", sent[1].id);
  await answer;
  assert.deepEqual(answers, [{ path: "main.fol", why: "the disk is full" }, { path: "b.fol", why: null }]);
  // Written again before the first write ends: the last one tells.
  a.save("main.fol");
  const again = a.saved(["main.fol"]);
  a.save("main.fol");
  core.wrote("main.fol", sent[2].id, "the disk is full");
  core.wrote("main.fol", sent[3].id);
  assert.deepEqual(await again, [{ path: "main.fol", why: null }]);
});

test("a file the question did not name is not saved over, though it changes meanwhile", async () => {
  const { core, a, disk, type } = autosaving();
  a.composing(true);
  type("mine ");
  type("too ", "b.fol");
  disk.set("main.fol", "theirs\n");
  assert.deepEqual((await core.saveAll([])).map((u) => u.path), ["main.fol"]);
  type("again ", "b.fol");
  disk.set("b.fol", "theirs too\n");
  assert.deepEqual((await core.saveAll(["main.fol"])).map((u) => [u.path, u.reason]), [["b.fol", "changed"]]);
  assert.equal(disk.get("main.fol"), "mine one\n");
  assert.equal(disk.get("b.fol"), "theirs too\n");
});

test("a failed write does not put off the save of another file, and a conflict undone on disk is saved", async () => {
  const { core, disk, failing, type } = autosaving();
  failing.set("main.fol", "no space left");
  type("mine ");
  core.save("main.fol");
  type("too ", "b.fol");
  await pause(80);
  assert.equal(disk.get("b.fol"), "too two\n");
  // No more tries.
  assert.deepEqual((await core.saveAll([])).map((u) => u.path), ["main.fol"]);
  core.open("other", []);
  const other = autosaving();
  other.type("mine ");
  other.core.changed([{ path: "main.fol", bytes: bytes("theirs\n") }]);
  await pause(80);
  assert.equal(other.disk.get("main.fol"), "one\n");
  other.core.changed([{ path: "main.fol", bytes: bytes("one\n") }]);
  await pause(80);
  assert.equal(other.disk.get("main.fol"), "mine one\n");
});

test("a project opened drops what was not saved of the one before, and its autosave", async () => {
  const { core, type, writes } = autosaving();
  type("mine ");
  core.open("other", [{ path: "folio.toml", bytes: bytes("") }, { path: "main.fol", bytes: bytes("x") }]);
  await pause(80);
  assert.equal(writes(), 0);
  assert.deepEqual(await core.saveAll([]), []);
});
