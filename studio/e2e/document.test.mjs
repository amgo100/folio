// The document's properties and the paper's total (#160, SPEC §15), end
// to end on the acceptance exam: File > Document Properties… changes the
// `#doc` call's title and removes its subject, and the insert menu offers
// the exam's total marks, an aggregate content calls. No source is
// touched by hand.

import { after, before, test } from "node:test";
import assert from "node:assert/strict";

import { launch, missing } from "./harness.mjs";

const skip = missing() ?? false;
if (skip) console.log(`# skipped: ${skip}`);

let studio;
before(async () => { if (!skip) studio = await launch("acceptance"); });
after(async () => { await studio?.close(); });

test("the document's title and subject are set in a dialog", { skip }, async () => {
  const { window, until, state } = studio;
  await until("the pages are laid out", (s) => s.laidOut, 60_000);
  void window.evaluate(() => window.folioStudio.command("document-properties"));
  const dialog = window.locator("#document-properties");
  await dialog.waitFor({ state: "visible" });
  assert.equal(await dialog.getByLabel("Title").inputValue(), "Physics: Paper 1");
  assert.equal(await dialog.getByLabel("Subject").inputValue(),
    "A-level Physics practice paper: mechanics, electricity and waves");
  await dialog.getByLabel("Title").fill("Physics: Paper 2 [mechanics]");
  await dialog.getByLabel("Subject").fill("");
  await dialog.getByLabel("Title").press("Enter");
  const s = await until("the call is changed and laid out",
    (s) => s.text.startsWith("#doc(title: [Physics: Paper 2 \\[mechanics\\]])") && s.laidOut, 60_000);
  assert.equal(s.diagnostics, 0);
  // Shown again as the reader sees it, and cancelled with nothing written.
  void window.evaluate(() => window.folioStudio.command("document-properties"));
  await dialog.waitFor({ state: "visible" });
  assert.equal(await dialog.getByLabel("Title").inputValue(), "Physics: Paper 2 [mechanics]");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  assert.ok((await state()).text.startsWith("#doc(title: [Physics: Paper 2 \\[mechanics\\]])\n"));
  assert.deepEqual((await state()).touches, [], "no source was touched");
});

test("the paper's total marks are inserted from the insert menu", { skip }, async () => {
  const { window, until, caretBefore, state } = studio;
  await caretBefore("Answer *all*");
  const inserted = await window.evaluate(async () => {
    const insert = window.folioStudio.panels.insert;
    await insert.refresh();
    const item = insert.items.find((i) => i.name === "total-marks" || i.name === "exam.total-marks");
    return item ? insert.insert(item) : "not offered";
  });
  assert.equal(inserted, true);
  const s = await until("the total is inserted and laid out",
    (s) => /#(exam\.)?total-marks\(\)Answer \*all\*/u.test(s.text) && s.laidOut, 60_000);
  assert.equal(s.diagnostics, 0, "the total builds");
  assert.deepEqual((await state()).touches, [], "no source was touched");
});
