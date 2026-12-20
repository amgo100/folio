// Images and data files brought into a project (#160, SPEC §15), end to
// end on the acceptance exam: Insert > Image asks for a file (the dialog
// stands in for the system's), its description and caption, writes it
// under assets/ and inserts a figure of it that builds; a data file is
// written beside it. No source is touched by hand.

import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";

import { launch, missing, repository } from "./harness.mjs";

const skip = missing() ?? false;
if (skip) console.log(`# skipped: ${skip}`);

let studio;
before(async () => { if (!skip) studio = await launch("acceptance"); });
after(async () => { await studio?.close(); });

/** Makes the file chooser answer `file` once. */
async function chooseFile(app, file) {
  await app.evaluate(({ dialog }, file) => {
    dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [file] });
  }, file);
}

test("an image is inserted as a described figure, a data file imported", { skip }, async () => {
  const { app, window, root, until, caretBefore, state } = studio;
  await caretBefore("Answer *all*");
  await chooseFile(app, join(repository, "tests/corpus/figures/assets/wave.png"));
  void window.evaluate(() => window.folioStudio.command("insert-image"));
  const dialog = window.locator("#insert-image");
  await dialog.waitFor({ state: "visible" });
  // Without a description the image is not inserted.
  await dialog.getByRole("button", { name: "Insert" }).click();
  assert.ok(await dialog.isVisible(), "a description is asked for");
  await dialog.getByLabel(/Description/u).fill("A sine wave over one and a half wavelengths");
  await dialog.getByLabel(/Caption/u).fill("A wave [drawn] *by hand*");
  await dialog.getByRole("button", { name: "Insert" }).click();
  const call = '#figure(caption: [A wave \\[drawn\\] \\*by hand\\*])[#image("assets/wave.png", alt: "A sine wave over one and a half wavelengths")]';
  // Its status too, which the insertion writes after its text: the
  // import's must come after it, not be written over by it.
  let s = await until("the figure is inserted and laid out",
    (s) => s.text.includes(call) && s.laidOut && /Inserted assets\/wave\.png/u.test(s.status), 60_000);
  assert.equal(s.diagnostics, 0, "the figure builds");
  assert.ok(existsSync(join(root, "assets/wave.png")));

  // A data file, written beside it.
  await chooseFile(app, join(repository, "tests/corpus/plots/assets/trolley.csv"));
  await window.evaluate(() => window.folioStudio.command("import-data"));
  // The status line is soon the layout's again: the file on disk tells.
  const end = Date.now() + 30_000;
  while (!existsSync(join(root, "assets/trolley.csv")) && Date.now() < end) await new Promise((r) => setTimeout(r, 50));
  assert.equal(readFileSync(join(root, "assets/trolley.csv"), "utf8"),
    readFileSync(join(repository, "tests/corpus/plots/assets/trolley.csv"), "utf8"));
  assert.deepEqual((await state()).touches, [], "no source was touched");
});
