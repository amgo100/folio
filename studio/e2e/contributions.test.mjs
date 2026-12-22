// Components' Studio contributions, end to end (#1563): on the acceptance
// exam, the exam's total marks in the status bar, its outline of questions
// and parts as a navigator tab whose rows lead the pages to them, its
// commands in the palette, and the paper and the mark scheme named and
// coloured by the exam's variant roles. The window itself names no
// component: all of it comes from `Project.contributions`.

import { after, before, test } from "node:test";
import assert from "node:assert/strict";

import { launch, missing } from "./harness.mjs";

const skip = missing() ?? false;
if (skip) console.log(`# skipped: ${skip}`);

let studio;
before(async () => { if (!skip) studio = await launch("acceptance"); });
after(async () => { await studio?.close(); });

test("the exam's marks, outline and roles come from its contributions", { skip }, async () => {
  const { window, until } = studio;
  const s = await until("the contributions are read", (s) => (s.contributions?.status.length ?? 0) > 0);
  const marks = s.contributions.status[0];
  assert.equal(marks.label, "Marks");
  assert.match(marks.value, /^\d+$/u);

  // The status bar shows them.
  const item = window.locator("folio-status-item[item='exam/total-marks']");
  await item.waitFor();
  assert.equal(await item.locator(".label").textContent(), "Marks:");
  assert.equal(await item.locator(".value").textContent(), marks.value);

  // The paper's role beside the build switcher, in its colour.
  const chip = window.locator("#variant-role");
  assert.equal(await chip.textContent(), "Paper");
  const colour = await window.evaluate(() => document.documentElement.style.getPropertyValue("--variant-colour"));
  assert.equal(colour, "#2f5bd3");
});

test("a row of the questions' outline leads the pages to its part", { skip }, async () => {
  const { window, until, state } = studio;
  const tabs = window.getByRole("tablist", { name: "Document panels" });
  const tab = tabs.getByRole("tab", { name: "Questions" });
  await tab.click();
  const panel = window.locator("folio-summary-panel[panel='exam/questions']");
  await panel.waitFor();
  const rows = panel.locator("tr.row");
  assert.ok(await rows.count() > 3);
  // A question's parts stand a level deeper.
  assert.equal(await rows.nth(0).getAttribute("data-depth"), "0");
  assert.equal(await rows.nth(1).getAttribute("data-depth"), "1");
  const s = await state();
  const row = s.contributions.panels[0].rows[1];
  await rows.nth(1).click();
  const at = await until("the caret moves to the part", (s) => s.caret?.offset === row.location.bytes.start);
  assert.equal(at.caret.path, row.location.path);
  // The row's bytes start at its call, after the `#`.
  assert.ok(new TextDecoder().decode(Buffer.from(s.text).subarray(row.location.bytes.start)).startsWith("part"));
  // Choosing a row touches no source.
  assert.deepEqual((await state()).touches, []);
});

test("the exam's commands are in the palette and the mark scheme takes its role", { skip }, async () => {
  const { window, until } = studio;
  await window.keyboard.press("ControlOrMeta+Shift+P");
  await window.keyboard.type("Exam:", { delay: 20 });
  const s = await until("the palette lists the exam's commands",
    (s) => (s.palette ?? []).some((t) => t === "Exam: Question with parts"));
  assert.ok(s.palette.includes("Exam: Question"));
  await window.keyboard.press("Escape");

  // The mark scheme: its own word and colour.
  await window.evaluate(() => window.folioStudio.panels.builds.choose({ variant: "markscheme" }));
  await until("the mark scheme is shown", () => true);
  const chip = window.locator("#variant-role");
  await window.waitForFunction(() => document.getElementById("variant-role")?.textContent === "Mark scheme");
  assert.equal(await chip.textContent(), "Mark scheme");
  const colour = await window.evaluate(() => document.documentElement.style.getPropertyValue("--variant-colour"));
  assert.equal(colour, "#b4540a");
});
