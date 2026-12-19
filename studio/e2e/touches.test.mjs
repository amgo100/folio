// The log of touches of source (#160, SPEC §15), end to end: typing on the
// page touches no source; typing in the source pane is one touch per visit;
// *Edit source* from the pages is one; the toolbar counts them, and the
// log can be cleared.

import { after, before, test } from "node:test";
import assert from "node:assert/strict";

import { launch, missing } from "./harness.mjs";

const skip = missing() ?? false;
if (skip) console.log(`# skipped: ${skip}`);

let studio;
before(async () => { if (!skip) studio = await launch("acceptance"); });
after(async () => { await studio?.close(); });

const MARK = "Answer *all*";

test("source touched in the pane and by Edit source is logged, the page is not", { skip }, async () => {
  const { window, until, caretBefore, state } = studio;
  await caretBefore(MARK);
  await window.keyboard.type("On", { delay: 30 });
  await until("the typing reaches the buffer", (s) => s.text.includes(`On${MARK}`) && s.laidOut);
  assert.deepEqual((await state()).touches, [], "typing on the page touches no source");
  assert.ok(await window.locator("#touches").isHidden());

  // Typing in the source pane: one run, one touch.
  const pane = window.locator("#source .cm-content");
  await pane.click();
  await window.keyboard.press("End");
  await window.keyboard.type("xy", { delay: 30 });
  let s = await until("the pane's typing reaches the buffer", (s) => s.touches.length > 0);
  assert.equal(s.touches.length, 1, "a run of typing is one touch");
  assert.equal(s.touches[0].kind, "source-pane");
  assert.equal(s.touches[0].path, "main.fol");
  assert.ok(await window.locator("#touches").isVisible());
  assert.match(await window.locator("#touches").textContent(), /1×/u);

  // Leaving the pane and typing there again: another visit, another touch.
  await caretBefore(MARK);
  await pane.click();
  await window.keyboard.type("z", { delay: 30 });
  s = await until("a second visit to the pane is logged", (s) => s.touches.length === 2);
  assert.equal(s.touches[1].kind, "source-pane");

  // *Edit source* at the caret on the pages: another touch.
  await caretBefore(MARK);
  assert.equal(await window.evaluate(() => window.folioStudio.editSourceAtCaret()), true);
  s = await until("Edit source is logged", (s) => s.touches.length === 3);
  assert.equal(s.touches[2].kind, "edit-source");

  // Cleared, as the palette's command clears it.
  await window.evaluate(() => window.folioStudio.touches.clear());
  s = await state();
  assert.deepEqual(s.touches, []);
  assert.ok(await window.locator("#touches").isHidden());
});
