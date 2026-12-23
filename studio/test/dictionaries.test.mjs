// Spell checking's dictionaries (`src/core/dictionaries.ts`, D-1587-1):
// the core finds the folder beside the addon or above it, or the one
// FOLIO_DICTIONARIES names, and loads each language it holds.
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";

import { dictionaryFolder, loadDictionaries } from "../dist/core/dictionaries.js";

test("the dictionaries beside the addon or above it are loaded, each language once", () => {
  const root = mkdtempSync(join(tmpdir(), "folio-dictionaries-"));
  const folder = join(root, "dictionaries");
  mkdirSync(folder);
  mkdirSync(join(root, "target", "debug"), { recursive: true });
  writeFileSync(join(folder, "en-GB.aff"), "SET UTF-8\n");
  writeFileSync(join(folder, "en-GB.dic.zz"), "zz");
  writeFileSync(join(folder, "pl.aff"), "SET UTF-8\n");
  writeFileSync(join(folder, "pl.dic"), "1\nfizyka\n");
  // An affix file without a word list is left out.
  writeFileSync(join(folder, "de.aff"), "SET UTF-8\n");
  writeFileSync(join(folder, "README.md"), "");

  const addon = join(root, "target", "debug", "folio.node");
  assert.equal(dictionaryFolder(addon, undefined), folder);
  assert.equal(dictionaryFolder(addon, "/elsewhere"), resolve("/elsewhere"));
  assert.equal(dictionaryFolder(join(tmpdir(), "folio.node"), undefined), null);

  const calls = [];
  const loaded = loadDictionaries({ loadDictionary: (name, aff, dic) => calls.push([name, aff.length, dic.length]) }, folder);
  assert.deepEqual(loaded, ["en-GB", "pl"]);
  assert.deepEqual(calls, [["en-GB", 10, 2], ["pl", 10, 9]]);
  // An addon older than API 0.2.47 loads nothing.
  assert.deepEqual(loadDictionaries({}, folder), []);
  assert.deepEqual(loadDictionaries({ loadDictionary() {} }, null), []);
});
