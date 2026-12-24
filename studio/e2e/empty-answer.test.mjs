// An empty answer on the page (#2041, SPEC §12.4), end to end: in the mark
// scheme of a question just inserted, clicks in and below the answer's
// empty box and the arrow keys from the question put the caret in the
// answer, and what is typed is written there; on the paper, a click in the
// answer space writes nothing into the question.

import { after, before, test } from "node:test";
import assert from "node:assert/strict";

import { bytes, launch, missing } from "./harness.mjs";

const skip = missing() ?? false;
if (skip) console.log(`# skipped: ${skip}`);

let studio;
before(async () => { if (!skip) studio = await launch("paper"); });
after(async () => { await studio?.close(); });

const EMPTY = "Why does it fall?\n  #answer(lines: 2)[]";
const settled = () => studio.window.evaluate(() => window.folioStudio.session.settled());

/** Shows a variant on the pages: `role`, its name in the title bar. */
async function show(variant, role) {
  const { window, until } = studio;
  await window.evaluate((variant) => window.folioStudio.panels.builds.choose({ variant }), variant);
  await window.waitForFunction((role) => document.getElementById("variant-role")?.textContent === role, role);
  await settled();
  await until(`the ${variant} is laid out`, (s) => s.laidOut, 60_000);
}

/** Puts the caret at the end of the question's text, in view, and gives its line's box in the window. */
async function endOfQuestion() {
  const { window, until, caretBefore } = studio;
  await until("the pages are laid out", (s) => s.laidOut, 60_000);
  await caretBefore("\n  #answer(lines: 2)[]");
  return window.evaluate(async () => {
    const editor = document.getElementById("editor");
    const pages = document.getElementById("pages");
    const scroller = [editor, pages].find((e) => e.scrollHeight > e.clientHeight + 1);
    scroller.scrollTop += editor.selectionRect().top - pages.getBoundingClientRect().top - 200;
    await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
    const { left, top, bottom } = editor.selectionRect();
    return { left, top, bottom };
  });
}

/** Types on the page, and undoes it. */
async function typed(what, want, text = "Its weight.") {
  const { window, until, state } = studio;
  const start = (await state()).text;
  await window.keyboard.type(text, { delay: 30 });
  await settled();
  const now = await until(`${what}: the text is typed`, (s) => s.text !== start && s.laidOut);
  assert.ok(now.text.includes(want), `${what}: ${now.text.slice(now.text.indexOf("Why does"), start.length).slice(0, 120)}`);
  for (let i = 0; i < 4 && (await state()).text !== start; i++) {
    await window.keyboard.press("ControlOrMeta+KeyZ");
    await settled();
  }
  await until(`${what}: undo gives the source back`, (s) => s.text === start && s.laidOut);
}

test("a new question's empty answer is clicked, reached by keys and typed in", { skip }, async () => {
  const { window, until } = studio;
  const inserted = await window.evaluate(async () => {
    const { insert } = window.folioStudio.panels;
    const session = window.folioStudio.session;
    // Before the trolley's question, a block of its own.
    const text = session.text("main.fol");
    const at = new TextEncoder().encode(text.slice(0, text.indexOf("#question(marks: 4)["))).length;
    await session.select("main.fol", at, at);
    await insert.refresh();
    const item = insert.items.find((i) => i.entry === "question");
    return item ? insert.insert(item) : "not offered";
  });
  assert.equal(inserted, true, "the question is inserted");
  await until("the question is laid out", (s) => s.text.includes("Question text.\n  #answer(lines: 2)[]") && s.laidOut);
  await window.locator("#editor").focus();
  await window.keyboard.type("Why does it fall?", { delay: 30 });
  await settled();
  await until("the question's text is typed", (s) => s.text.includes(EMPTY) && s.laidOut);

  await show("markscheme", "Mark scheme");
  const want = "Why does it fall?\n  #answer(lines: 2)[Its weight.]";
  // The answer's box starts below the question's line, as wide as it.
  for (const below of [9, 12, 16]) {
    const line = await endOfQuestion();
    await window.mouse.click(line.left + 60, line.bottom + below);
    await settled();
    await typed(`a click ${below}px below the question's line`, want);
  }
  for (const key of ["ArrowDown", "ArrowRight"]) {
    await endOfQuestion();
    await window.keyboard.press(key);
    await settled();
    await typed(key, want);
  }
  // A space typed first shows nothing: the caret stays in the answer.
  await endOfQuestion();
  await window.keyboard.press("ArrowDown");
  await settled();
  await typed("a space first", "#answer(lines: 2)[ Its weight.]", " Its weight.");
  // Backspace takes a space, then a new line, back.
  for (const key of ["Space", "Enter"]) {
    const { text } = await studio.state();
    await endOfQuestion();
    await window.keyboard.press("ArrowDown");
    await settled();
    await window.keyboard.press(key);
    await settled();
    await until(`${key} is written`, (s) => s.text !== text && s.laidOut);
    await window.keyboard.press("Backspace");
    await settled();
    await until(`Backspace takes ${key} back`, (s) => s.text === text && s.laidOut);
  }
});

test("a click in the paper's answer space writes nothing into the question", { skip }, async () => {
  const { window, state } = studio;
  await show("exam", "Paper");
  const line = await endOfQuestion();
  const { text } = await state();
  assert.ok(text.includes(EMPTY));
  await window.mouse.click(line.left + 60, line.bottom + 25);
  await settled();
  await window.keyboard.type("Its weight.", { delay: 30 });
  await settled();
  assert.equal((await state()).text, text);
  assert.equal((await state()).status, "Nothing was typed: text cannot go there.");
  // Undo still takes back the last edit, and redo makes it again.
  await window.keyboard.press("ControlOrMeta+KeyZ");
  await settled();
  assert.notEqual((await state()).text, text);
  await window.keyboard.press("ControlOrMeta+Shift+KeyZ");
  await settled();
  assert.equal((await state()).text, text);
  // A click on the question's text takes the caret back to it.
  await window.mouse.click(line.left - 2, (line.top + line.bottom) / 2);
  await settled();
  const at = await window.evaluate(() => window.folioStudio.session.focus?.offset);
  assert.ok(at > bytes(text.slice(0, text.indexOf("Why does"))) && at <= bytes(text.slice(0, text.indexOf("\n  #answer(lines: 2)[]"))));
});
