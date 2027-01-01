// A project in the host's own store, and packages the host serves (SPEC
// §12.4, §3.2; #1386, #1387): `node store.mjs <folio.node>`.
//
// The store is a JavaScript object over a Map, as a host's database would
// be: the project opens from it, saves go through it, an editor's buffers
// autosave through it and take in changes made outside, a snapshot opens
// as the same project, and a package the host serves builds, reports what
// a new version changes and is locked in `folio.lock`.
import assert from "node:assert/strict";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const { Project, Editor, MemoryStore } = require(process.argv[2]);

class MapStore {
  constructor(files) {
    this.files = new Map(Object.entries(files).map(([p, t]) => [p, Buffer.from(t)]));
    this.writes = [];
  }
  paths() {
    return [...this.files.keys()];
  }
  read(path) {
    return this.files.get(path) ?? null;
  }
  write(path, bytes) {
    this.writes.push(path);
    this.files.set(path, Buffer.from(bytes));
  }
  remove(path) {
    return this.files.delete(path);
  }
}

const manifest =
  '[project]\nentry = "main.fol"\nedition = "2027"\ncompiler = "0.1.0-alpha.10"\nlang = "en-GB"\n' +
  'styles = ["main.fsty"]\n\n[variants.notes]\ntargets = ["pdf", "pptx", "docx"]\n\n' +
  '[components]\n"@school/house" = { version = "1.2" }\n';
let main = "";
for (let p = 0; p < 30; p++) main += `Paragraph ${p} says a good deal about very little, at length.\n\n`;
main += "#callout(title: [Units])[Force is measured in newtons.]\n";
const store = new MapStore({
  "folio.toml": manifest,
  "main.fol": main,
  "main.fsty": "page { page-size: A5; }\n",
  ".hidden.fol": "not read",
});

const house = (version, colour) => [
  {
    path: "folio-package.toml",
    bytes: Buffer.from(
      `[package]\nname = "@school/house"\nversion = "${version}"\n` +
        'folio-component = "1"\nedition = "2027"\nstyle = "house.fsty"\n',
    ),
  },
  { path: "lib.fol", bytes: Buffer.from("#element callout(title: content = none) {\n  kind: block\n}\n") },
  { path: "house.fsty", bytes: Buffer.from(`callout { color: ${colour}; }\n`) },
];

// Opened from the store; the hidden file is not a source.
const project = Project.open(store);
assert.deepEqual(project.sources().sort(), ["main.fol", "main.fsty"]);
const errors = (p) => JSON.parse(p.compile("pdf", "notes").diagnostics).filter((d) => d.severity === "error");
assert.ok(errors(project).length > 0, "the package is not served yet");

// A served package builds.
assert.ok(project.serve("@school/house", house("1.2.0", "#c00000")).includes("@school/house/lib.fol"));
assert.deepEqual(errors(project), []);
assert.equal(project.served("@school/house").length, 3);
// A full load keeps what the host serves.
project.load(store);
assert.deepEqual(errors(project), []);

// The report of a style edit, then the world serves what it served.
const pdfBefore = project.compile("pdf", "notes").output;
const report = project.updateReport("@school/house", house("1.2.1", "#0000c0"));
const pdf = report.find((r) => r.target === "pdf");
assert.equal(pdf.unit, "page");
assert.deepEqual(pdf.changed, [pdf.before], "only the last page, where the callout is");
const docx = report.find((r) => r.target === "docx");
assert.equal(docx.unit, "document");
assert.deepEqual(docx.changed, [1]);
assert.ok(docx.parts.length > 0);
assert.ok(project.compile("pdf", "notes").output.equals(pdfBefore));

// Locking the served package: the host saves the lockfile to its store.
const locked = project.lockComponents();
assert.match(locked.lockfile, /@school\/house/);
assert.ok(locked.notes.some((n) => n.includes("locked `@school/house` at version 1.2.0")));
assert.deepEqual(project.save(store, "folio.lock", Buffer.from(locked.lockfile)), { changed: [], errors: null });
assert.equal(project.lockComponents().lockfile, null, "nothing left to lock");

// A save through the store, and one of the same bytes.
assert.deepEqual(project.save(store, "main.fsty", Buffer.from("page { page-size: A4; }\n")).changed, ["main.fsty"]);
assert.deepEqual(project.save(store, "main.fsty", Buffer.from("page { page-size: A4; }\n")).changed, []);
// A broken manifest is reported beside what else changed; the project keeps the last valid one.
store.write("folio.toml", Buffer.from("[project\n"));
store.write("main.fsty", Buffer.from("page { page-size: A5; }\n"));
const broken = project.update(store, [""]);
assert.deepEqual(broken.changed, ["main.fsty"]);
assert.ok(broken.errors);
assert.deepEqual(project.save(store, "folio.toml", Buffer.from(manifest)).errors, null);

// An editor saving and autosaving through the store.
const editor = new Editor();
editor.open(project, "main.fol");
editor.transact(project, "main.fol", "Typing", [{ op: "insertText", at: 0, text: "Hello. " }]);
assert.deepEqual(editor.autosave(project, store, 200), { saved: [], failed: [] }, "not idle long enough");
assert.deepEqual(editor.autosave(project, store, 1000), { saved: ["main.fol"], failed: [] });
assert.ok(store.read("main.fol").toString().startsWith("Hello. "));
// Its own write coming back changes nothing.
let event = editor.storeChanged(project, store, ["main.fol"]);
assert.equal(event.buffers[0].change, "unchanged");
// A change made outside reloads the unmodified buffer.
store.write("main.fol", Buffer.from("Changed elsewhere.\n"));
event = editor.storeChanged(project, store, ["main.fol"]);
assert.equal(event.buffers[0].change, "reloaded");
assert.equal(editor.text("main.fol"), "Changed elsewhere.\n");
// With unsaved edits it is a conflict, and the buffer and project keep them.
editor.transact(project, "main.fol", "Typing", [{ op: "insertText", at: 0, text: "Mine. " }]);
store.write("main.fol", Buffer.from("Theirs.\n"));
event = editor.storeChanged(project, store, ["main.fol"]);
assert.equal(event.buffers[0].change, "conflict");
assert.equal(editor.text("main.fol"), "Mine. Changed elsewhere.\n");
assert.equal(editor.save(project, store, "main.fol").modified, false);
assert.equal(store.read("main.fol").toString(), "Mine. Changed elsewhere.\n");

// A buffer autosave cannot save is reported, and the others are saved.
store.write("notes.fol", Buffer.from("Notes.\n"));
project.update(store, ["notes.fol"]);
editor.open(project, "notes.fol");
editor.transact(project, "notes.fol", "Typing", [{ op: "insertText", at: 0, text: "More. " }]);
editor.transact(project, "main.fol", "Typing", [{ op: "insertText", at: 0, text: "Again. " }]);
const write = store.write;
store.write = function (path, bytes) {
  if (path === "main.fol") throw new Error("read-only");
  return write.call(this, path, bytes);
};
const partly = editor.autosave(project, store, 1000);
store.write = write;
assert.deepEqual(partly.saved, ["notes.fol"]);
assert.equal(partly.failed.length, 1);
assert.equal(partly.failed[0].path, "main.fol");
assert.match(partly.failed[0].message, /read-only/);
assert.equal(editor.state("main.fol").modified, true);
assert.deepEqual(editor.autosave(project, store, 1000), { saved: ["main.fol"], failed: [] });

// A snapshot opens as the same project; served packages are the host's.
const snapshot = MemoryStore.snapshot(store);
assert.equal(snapshot.files().length, store.files.size);
const reopened = Project.open(snapshot);
reopened.serve("@school/house", house("1.2.0", "#c00000"));
assert.ok(reopened.compile("pdf", "notes").output.equals(project.compile("pdf", "notes").output));

// A store function that throws fails the call with its error.
assert.throws(() => Project.open({ paths: () => { throw new Error("offline"); }, read: (p) => (p === "folio.toml" ? manifest : null) }), /offline/);
console.log("stores and served packages through the addon: ok");
