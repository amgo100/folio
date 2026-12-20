// Labels and cross-references (#160, SPEC §15), end to end on the
// acceptance exam: Insert > Label names the element at the caret, and
// Insert > Cross-Reference lists the build's labels and writes a reference
// to the one chosen. No source is touched by hand.

import { after, before, test } from "node:test";
import assert from "node:assert/strict";

import { launch, missing } from "./harness.mjs";

const skip = missing() ?? false;
if (skip) console.log(`# skipped: ${skip}`);

let studio;
before(async () => { if (!skip) studio = await launch("acceptance"); });
after(async () => { await studio?.close(); });

test("an element is labelled and a reference to it inserted", { skip }, async () => {
  const { window, until, caretBefore, state } = studio;
  await until("the pages are laid out", (s) => s.laidOut, 60_000);

  // Label the question around the caret.
  await caretBefore("A ball is kicked");
  void window.evaluate(() => window.folioStudio.command("set-label"));
  const labelling = window.locator("#set-label");
  await labelling.waitFor({ state: "visible" });
  assert.match(await labelling.locator(".label-element").textContent(), /question/u);
  await labelling.getByLabel("Label").fill("q:ball");
  await labelling.getByRole("button", { name: "Set" }).click();
  let s = await until("the question is labelled", (s) => /\]\s*<q:ball>/u.test(s.text) && s.laidOut, 60_000);
  assert.equal(s.diagnostics, 0, "the label builds");

  // Refer to it from the instructions.
  await caretBefore("Answer *all*");
  void window.evaluate(() => window.folioStudio.command("insert-reference"));
  const dialog = window.locator("#insert-reference");
  await dialog.waitFor({ state: "visible" });
  await dialog.getByLabel("Find a label").fill("ball");
  const list = dialog.getByLabel("Labels");
  assert.match(await list.locator("option[value='q:ball']").textContent(), /Question 2/u);
  await list.selectOption("q:ball");
  await dialog.getByRole("button", { name: "Insert" }).click();
  // Before a word, `@q:ball` would read on into it: the call stands alone.
  s = await until("the reference is inserted and laid out", (s) => s.text.includes("#ref(<q:ball>)Answer *all*") && s.laidOut, 60_000);
  assert.equal(s.diagnostics, 0, "the reference resolves");

  // Renamed by Enter: the reference follows it.
  await caretBefore("A ball is kicked");
  void window.evaluate(() => window.folioStudio.command("set-label"));
  await labelling.waitFor({ state: "visible" });
  assert.equal(await labelling.getByLabel("Label").inputValue(), "q:ball");
  await labelling.getByLabel("Label").fill("q:kick");
  await labelling.getByLabel("Label").press("Enter");
  s = await until("the label and its reference are renamed",
    (s) => s.text.includes("#ref(<q:kick>)Answer") && /\]\s*<q:kick>/u.test(s.text) && !s.text.includes("q:ball") && s.laidOut, 60_000);
  assert.equal(s.diagnostics, 0, "the renamed reference resolves");

  // A label another element has is refused.
  await caretBefore("A cyclist rides");
  void window.evaluate(() => window.folioStudio.command("set-label"));
  await labelling.waitFor({ state: "visible" });
  assert.equal(await labelling.getByLabel("Label").inputValue(), "q:cyclist");
  await labelling.getByLabel("Label").fill("q:kick");
  await labelling.getByRole("button", { name: "Set" }).click();
  await until("the label is refused", (s) => /already names Question 2/u.test(s.status));
  assert.ok((await state()).text.includes("<q:cyclist>"));
  assert.deepEqual((await state()).touches, [], "no source was touched");
});
