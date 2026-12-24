// The step editor in Folio Studio, end to end (#154, #158; SPEC §10.7,
// §12.4): on the acceptance lesson, the step editor draws the steps of the
// slide the caret is on, and a control's badge,
// chosen and moved a step by the keyboard, rewrites its steps in the
// source through the window's session.

import { after, before, test } from "node:test";
import assert from "node:assert/strict";

import { launch, missing } from "./harness.mjs";

const skip = missing() ?? false;
if (skip) console.log(`# skipped: ${skip}`);

let studio;
before(async () => { if (!skip) studio = await launch("lesson", { autosave: false }); });
after(async () => { await studio?.close(); });

const CONTROL = '#uncover("2-")[The horizontal component';

test("a deck's step editor moves a control a step by the keyboard", { skip }, async () => {
  const { window, until, caretBefore } = studio;
  await until("the step editor reads the deck's slides", (s) => (s.stepEditor?.slides ?? 0) > 0);
  // A deck's panels offer the Steps tab (#1567).
  await window.getByRole("tab", { name: "Steps" }).click();
  const editor = window.locator("#step-editor");
  assert.ok(await editor.isVisible(), "the step editor is shown for a deck");
  // The caret on the control's slide: the editor draws that slide's steps.
  const disk = await caretBefore("Resolving the launch velocity");
  const badge = editor.locator("[part=badge]", { hasText: "#uncover 2-" });
  await badge.first().waitFor({ timeout: 30_000 });
  await badge.first().click();
  await badge.first().press("Alt+ArrowLeft");
  const moved = disk.replace(CONTROL, CONTROL.replace('"2-"', '"1-"'));
  const s = await until("the move is written to the source", (s) => s.text === moved && s.laidOut);
  assert.equal(s.stepEditor.error, null);
  assert.ok(s.modified.includes("main.fol"));
});
