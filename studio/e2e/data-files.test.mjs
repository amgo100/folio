// Data files picked in the inspector (#160, SPEC §15), end to end on the
// acceptance lesson: a plot series' `data:` is a menu of the project's
// data files and *Import…*, which brings a file in and reads it there,
// each written as the reader its extension takes. No source is touched.

import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { join } from "node:path";

import { launch, missing, repository } from "./harness.mjs";

const skip = missing() ?? false;
if (skip) console.log(`# skipped: ${skip}`);

let studio;
before(async () => { if (!skip) studio = await launch("lesson"); });
after(async () => { await studio?.close(); });

test("a series' data is picked from the project's data files", { skip }, async () => {
  const { app, window, root, until, caretBefore, state } = studio;
  const before = (await state()).diagnostics;
  await caretBefore("series(data: csv(");
  const picker = window.locator("#inspector [part~=field-data-file] select");
  await picker.waitFor({ state: "visible", timeout: 30_000 });
  assert.equal(await picker.inputValue(), "assets/ranges.csv");

  // Import… brings a file in and reads it in the field.
  await app.evaluate(({ dialog }, file) => {
    dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [file] });
  }, join(repository, "tests/corpus/plots/assets/trolley.csv"));
  await window.locator("#inspector [part~=field-data-file] button").click();
  await until("the series reads the file imported",
    (s) => s.text.includes('#series(data: csv("assets/trolley.csv"), x: "angle"'), 60_000);
  assert.ok(existsSync(join(root, "assets/trolley.csv")));

  // The menu lists the project's data files; picking one writes its reader.
  const end = Date.now() + 30_000;
  while (await picker.inputValue() !== "assets/trolley.csv") {
    assert.ok(Date.now() < end, `the menu shows the file imported, not ${await picker.inputValue()}`);
    await new Promise((r) => setTimeout(r, 50));
  }
  const options = await picker.locator("option").allTextContents();
  assert.ok(options.includes("assets/ranges.csv") && !options.includes("folio.toml"), options.join(", "));
  await picker.selectOption("assets/ranges.csv");
  const s = await until("the series reads its own file again",
    (s) => s.text.includes('#series(data: csv("assets/ranges.csv"), x: "angle"') && s.laidOut
      && s.diagnostics === before, 60_000);
  assert.equal(s.diagnostics, before, "the lesson builds as it did");
  assert.deepEqual((await state()).touches, [], "no source was touched");
});
