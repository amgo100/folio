// Data-file fields of the inspector (#160): a plot's `data:` picked from
// the project's data files, written as the reader its extension takes.

import { test } from "node:test";
import assert from "node:assert/strict";

import { dataFileSource, isDataFile, readerFor, showable } from "../src/index.ts";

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
