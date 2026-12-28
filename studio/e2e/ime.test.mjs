// Input methods in Folio Studio, end to end (#159, SPEC §14.2): text
// composed through an input method editor, as the Chrome DevTools
// protocol drives one (`Input.imeSetComposition`, then `Input.insertText`
// to commit), reaches the source once, as committed, the text composed so
// far standing in the buffer only as a provisional edit: Polish letters with diacritics as a Polish keyboard's dead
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
  // A window that loses the focus ends its composition, and windows that
  // share a virtual display take it from each other: one that never has it
  // loses none. The keyboard here comes through the DevTools protocol.
  if (process.platform === "linux") {
    await studio.app.evaluate(({ BrowserWindow }) => {
      const [window] = BrowserWindow.getAllWindows();
      window.setFocusable(false);
      window.blur();
    });
  }
  cdp = await studio.window.context().newCDPSession(studio.window);
});
after(async () => { await studio?.close(); });

const MARK = "Answer *all*";
const shows = (text) => (s) => s.text === text && s.source === text && s.laidOut;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/** Composes `steps` one after another, as the input method shows them, without committing. */
async function composing(steps) {
  for (const step of steps) {
    await cdp.send("Input.imeSetComposition", { text: step, selectionStart: step.length, selectionEnd: step.length });
    await sleep(40);
  }
}

/** Composes `steps`, then commits `text`. */
async function compose(steps, text) {
  await composing(steps);
  await cdp.send("Input.insertText", { text });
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

test("Chinese by pinyin: the reading is replaced by the candidate chosen, and undo takes it back", { skip }, async () => {
  const { window, until, caretBefore, state } = studio;
  const start = await caretBefore(MARK);
  // While it is composed, the reading stands in the text as the input
  // method shows it (a provisional edit); cancelled, it goes.
  await composing(["n", "ni", "ni'h", "ni'ha", "ni'hao"]);
  await until("the reading is shown while composing", (s) => s.text === start.replace(MARK, `ni'hao${MARK}`));
  await cdp.send("Input.imeSetComposition", { text: "", selectionStart: 0, selectionEnd: 0 });
  await until("a cancelled composition leaves the source", shows(start));
  await compose(["n", "ni", "ni'h", "ni'ha", "ni'hao", "你好"], "你好");
  const typed = start.replace(MARK, `你好${MARK}`);
  await until("the chosen candidate reaches the source", shows(typed));
  assert.ok(!(await state()).text.includes("ni'hao"), "the pinyin reading is not left behind");
  await window.keyboard.press("ControlOrMeta+KeyZ");
  await until("undo takes the composition back", shows(start));
});
