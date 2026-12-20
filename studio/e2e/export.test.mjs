// The export dialog, end to end (#1571): Export in the title bar lists the
// acceptance exam's builds as a checklist; the files ticked are exported
// one at a time in the core, each written where the manifest puts it,
// with the leak check's answer and the Word and PowerPoint reports; the
// choice is kept for the project, and the status bar shows the last leak
// check.

import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { join } from "node:path";

import { launch, missing } from "./harness.mjs";

const skip = missing() ?? false;
if (skip) console.log(`# skipped: ${skip}`);

let studio;
before(async () => { if (!skip) studio = await launch("acceptance"); });
after(async () => { await studio?.close(); });

test("the dialog exports the builds ticked and says what their checks found", { skip }, async () => {
  const { window, root, until } = studio;
  await window.getByRole("button", { name: "Export", exact: true }).click();
  const dialog = window.getByRole("dialog", { name: "Export" });
  await dialog.waitFor({ state: "visible" });
  const chip = (name) => dialog.getByRole("button", { name, exact: true });
  // Every target of each variant, ticked at first.
  for (const name of ["Exam PDF", "Exam Word", "Markscheme PDF", "Markscheme PowerPoint", "Markscheme Word"]) {
    assert.equal(await chip(name).getAttribute("aria-pressed"), "true", name);
  }
  await until("the dialog lists five files", (s) => s.exportDialog.chosen.length === 5);
  // Two unticked: three files left.
  await chip("Markscheme PDF").click();
  await chip("Markscheme Word").click();
  assert.equal(await chip("Markscheme Word").getAttribute("aria-pressed"), "false");
  const go = dialog.getByRole("button", { name: "Export 3 files" });
  await go.click();
  const s = await until("the three files are written",
    (s) => !s.exportDialog.busy && s.exportDialog.states.filter((b) => b.state === "written").length === 3, 180_000);
  const written = s.exportDialog.states.filter((b) => b.state === "written");
  assert.deepEqual(written.map((b) => `${b.build.variant} ${b.build.target}`).sort(),
    ["exam docx", "exam pdf", "markscheme pptx"]);
  for (const b of written) assert.ok(existsSync(join(root, b.path)), b.path);
  // The unticked builds were left alone.
  assert.ok(s.exportDialog.states.filter((b) => b.state === "idle").length === 2);
  // The paper and its mark scheme are a numbering group: each file was
  // checked for leaks, and none leaked.
  assert.equal(s.exportDialog.leaks.state, "passed");
  assert.match(s.exportDialog.notes[0], /^Leak check passed/u);
  assert.equal(await window.locator(".export-leaks").textContent(), "Leak check passed");
  assert.match(s.status, /^Exported /u);
  // Each written file says when; a report opens under its row.
  const files = dialog.getByRole("list", { name: "Files" });
  assert.match(await files.locator(".export-file").first().locator(".export-state").textContent(), /^written at /u);
  const more = files.getByRole("button", { name: /^See the report of / }).first();
  if (await more.count() > 0) {
    await more.click();
    assert.ok(await files.locator(".export-report li").count() > 0);
  }

  // Closed and opened again: the choice is kept.
  await window.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
  await window.locator(".export-leaks").click();
  await dialog.waitFor({ state: "visible" });
  assert.equal(await chip("Markscheme Word").getAttribute("aria-pressed"), "false");
  assert.equal(await chip("Exam PDF").getAttribute("aria-pressed"), "true");
  await dialog.getByRole("button", { name: "Close", exact: true }).first().click();
  await dialog.waitFor({ state: "hidden" });
});
