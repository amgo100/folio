// Input methods in Folio Studio, end to end (#159, SPEC §14.2): text
// composed through an input method editor, as the Chrome DevTools
// protocol drives one (`Input.imeSetComposition`, then `Input.insertText`
// to commit), reaches the source once, as committed, and not while it is
// composed: Polish letters with diacritics as a Polish keyboard's dead
// keys compose them, and Chinese by pinyin, with a candidate chosen. A
// composition cancelled leaves the source as it was, and an undo takes a
// committed composition back in one step.

import { after, before, test } from "node:test";
import assert from "node:assert/strict";

import { launch, missing } from "./harness.mjs";

const skip = missing() ?? false;
if (skip) console.log(`# skipped: ${skip}`);

let studio;
let cdp;
before(async () => {
  if (skip) return;
  studio = await launch("acceptance");
  cdp = await studio.window.context().newCDPSession(studio.window);
});
after(async () => { await studio?.close(); });

const MARK = "Answer *all*";
const shows = (text) => (s) => s.text === text && s.source === text && s.laidOut;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/** Composes `steps` one after another, as the input method shows them, then commits `text` (or cancels with null). */
async function compose(steps, text) {
  for (const step of steps) {
    await cdp.send("Input.imeSetComposition", { text: step, selectionStart: step.length, selectionEnd: step.length });
    await sleep(40);
  }
  if (text === null) await cdp.send("Input.imeSetComposition", { text: "", selectionStart: 0, selectionEnd: 0 });
  else await cdp.send("Input.insertText", { text });
}

test("Polish letters composed with dead keys reach the source once, as committed", { skip }, async () => {
  const { until, caretBefore, state } = studio;
  const disk = await caretBefore(MARK);
  // A dead key shows its accent, the next key makes the letter.
  await compose(["˙", "ż"], "ż");
  await compose(["´", "ó"], "ó");
  await compose(["ł"], "ł");
  await compose(["w"], "w");
  const typed = disk.replace(MARK, `żółw${MARK}`);
  await until("the composed word reaches the source", shows(typed));
  const s = await state();
  assert.equal(s.text.split("żółw").length, 2, "the word is written once");
  assert.ok(!s.text.includes("˙") && !s.text.includes("´"), "no dead key's accent is written");
});

test("Chinese by pinyin: the reading is not written, the candidate is, and undo takes it back", { skip }, async () => {
  const { window, until, caretBefore, state } = studio;
  const start = await caretBefore(MARK);
  await compose(["n", "ni", "ni'h", "ni'ha", "ni'hao"], null);
  await until("a cancelled composition leaves the source", shows(start));
  await compose(["n", "ni", "ni'h", "ni'ha", "ni'hao", "你好"], "你好");
  const typed = start.replace(MARK, `你好${MARK}`);
  await until("the chosen candidate reaches the source", shows(typed));
  assert.ok(!(await state()).text.includes("ni'hao"), "the pinyin reading is not written");
  await window.keyboard.press("Control+KeyZ");
  await until("undo takes the composition back", shows(start));
});
