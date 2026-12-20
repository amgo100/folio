// Formulas in the inspector (#160, SPEC §15), end to end on the acceptance
// lesson: a plot's axis is edited item by item, an animation's time in a
// formula box, and neither touches source.

import { after, before, test } from "node:test";
import assert from "node:assert/strict";

import { launch, missing } from "./harness.mjs";

const skip = missing() ?? false;
if (skip) console.log(`# skipped: ${skip}`);

let studio;
before(async () => { if (!skip) studio = await launch("lesson"); });
after(async () => { await studio?.close(); });

test("an axis and an animation's time are edited as formulas", { skip }, async () => {
  const { window, until, caretBefore, state } = studio;
  const inspector = window.locator("#inspector");

  // The axis `(0, 16, "x", "m")`, item by item.
  await caretBefore('plot(x: (0, 16, "x", "m")');
  const items = inspector.locator("[part~=field-items] input");
  await items.first().waitFor({ state: "visible", timeout: 30_000 });
  const upper = inspector.getByLabel("x 2", { exact: true });
  await upper.fill("18");
  await upper.press("Enter");
  await until("the axis is written again", (s) => s.text.includes('#plot(x: (0, 18, "x", "m")'), 60_000);

  // The animation's end, a duration, in a formula box.
  await caretBefore("animate(from: 0s, to: 1.87s, duration: 4s, start: on-step(1), class");
  const to = inspector.getByLabel("to", { exact: true });
  await to.waitFor({ state: "visible", timeout: 30_000 });
  await to.fill("2s");
  await to.press("Enter");
  await until("the time is written", (s) => s.text.includes("#animate(from: 0s, to: 2s, duration: 4s"), 60_000);
  assert.deepEqual((await state()).touches, [], "no source was touched");
});
