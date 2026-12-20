// Data-file fields of the inspector (#160): a plot's `data:` picked from
// the project's data files, written as the reader its extension takes.

import { test } from "node:test";
import assert from "node:assert/strict";

import { dataFileSource, importedSource, isDataFile, pathFrom, readerFor, resolvedPath, showable } from "../src/index.ts";

test("a data file is read by the reader its extension takes", () => {
  assert.equal(readerFor("assets/ranges.csv"), "csv");
  assert.equal(readerFor("a/B.YML"), "yaml");
  assert.equal(readerFor("notes.txt"), "read");
  assert.equal(dataFileSource("assets/ranges.csv"), 'csv("assets/ranges.csv")');
  // What the call wrote after the path stays where the reader does.
  assert.equal(dataFileSource("b.dat", { reader: "read", rest: ', format: "dat"' }), 'read("b.dat", format: "dat")');
  assert.equal(dataFileSource("b.json", { reader: "read", rest: ', format: "dat"' }), 'json("b.json")');
  assert.equal(dataFileSource('odd "name".csv'), 'csv("odd \\"name\\".csv")');
  assert.equal(isDataFile("assets/ranges.csv"), true);
  assert.equal(isDataFile("assets/photo.png"), false);
  assert.equal(isDataFile("folio.toml"), false);
  assert.equal(isDataFile("assets/ranges.tsv"), false);
  // A line comment after the path keeps the closing parenthesis out of it.
  assert.equal(dataFileSource("b.csv", { reader: "csv", rest: " // old data" }), 'csv("b.csv" // old data\n)');
});

test("a field written otherwise than as a reader's call is source", () => {
  const field = (other) => ({
    name: "data", label: "data", help: null, type: "any", default: null, required: false,
    widget: { kind: "data-file", path: null, reader: null, rest: "", other, fixed: false },
    written: { text: "rows", range: { start: 0, end: 4 }, positional: false },
  });
  assert.equal(showable(field(true)), false);
  assert.equal(showable(field(false)), true);
});

test("paths are the project's, written from the file that reads them", () => {
  assert.equal(resolvedPath("main.fol", "assets/a.csv"), "assets/a.csv");
  assert.equal(resolvedPath("chapters/forces.fol", "../assets/a.csv"), "assets/a.csv");
  assert.equal(resolvedPath("chapters/forces.fol", "/assets/a.csv"), "assets/a.csv");
  assert.equal(resolvedPath("chapters/forces.fol", "data.json"), "chapters/data.json");
  assert.equal(pathFrom("main.fol", "assets/b.csv"), "assets/b.csv");
  assert.equal(pathFrom("chapters/forces.fol", "assets/b.csv"), "/assets/b.csv");
});

test("an import is read where the field's reader takes it", () => {
  const field = { file: "main.fol", reader: "json", rest: "", fixed: false };
  assert.deepEqual(importedSource("assets/b.csv", field), { source: 'csv("assets/b.csv")' });
  assert.ok("error" in importedSource("assets/notes.txt", field));
  assert.ok("error" in importedSource("assets/b.csv", { ...field, fixed: true }));
  assert.deepEqual(importedSource("assets/c.json", { ...field, fixed: true, rest: " // x" }),
    { source: 'json("assets/c.json" // x\n)' });
});
