// A table inserted as a grid of empty pipe rows (#160).

import assert from "node:assert/strict";
import { test } from "node:test";

import { tableItem } from "../dist/renderer/table.js";

test("a table is a grid of empty rows, its first a header where asked", () => {
  assert.deepEqual(tableItem({ columns: 2, rows: 2, header: true }), {
    fields: [["column-tracks", "(auto, auto)"], ["header-rows", "1"]],
    text: "\n|   |   |\n|   |   |\n",
    caret: 3,
  });
  // One column is a one-item array; one row has no header.
  assert.deepEqual(tableItem({ columns: 1, rows: 1, header: true }), {
    fields: [["column-tracks", "(auto,)"]],
    text: "\n|   |\n",
    caret: 3,
  });
  assert.equal(tableItem({ columns: 99, rows: 0, header: false }).fields[0][1].split(",").length, 20);
});
