// The caret's line stays where it is in the window when the full layout
// after a pause in typing ends the pages before it elsewhere (#2103, SPEC
// §12.4): pages are broken by looking at the pages after them, so typing on
// one page can move the end of the page before.

import { after, before, test } from "node:test";
import assert from "node:assert/strict";

import { launch, missing } from "./harness.mjs";

const skip = missing() ?? false;
if (skip) console.log(`# skipped: ${skip}`);

let studio;
before(async () => { if (!skip) studio = await launch("lookahead", { autosave: false }); });
after(async () => { await studio?.close(); });

/** The caret: its page, how far down the page in points, and where it stands in the window. */
const caret = () => studio.window.evaluate(() => {
  const { session } = window.folioStudio;
  const { page, y } = session.view().caret;
  return { page, y, top: document.getElementById("editor").caretRect().top };
});

/** Types at the caret, once its line is in the middle of the window; the caret before and after the full layout. */
async function typeAt(text, typed) {
  const { window, until, caretBefore } = studio;
  await caretBefore(text);
  await window.evaluate(() => {
    const pages = document.getElementById("pages");
    const box = pages.getBoundingClientRect();
    pages.scrollTop += document.getElementById("editor").caretRect().top - box.top - box.height / 2;
    // Every place the caret's line is drawn at from here on, a frame each.
    const seen = [];
    window.caretTops = seen;
    const look = () => {
      if (window.caretTops !== seen) return;
      const drawn = document.getElementById("editor").shadowRoot.querySelector(".caret");
      if (drawn) seen.push(drawn.getBoundingClientRect().top);
      requestAnimationFrame(look);
    };
    requestAnimationFrame(look);
  });
  const start = await caret();
  await window.keyboard.insertText(typed);
  const shown = await caret();
  await until("the full layout is shown", (s) => s.laidOut && s.text.includes(typed));
  await window.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
  const settled = await caret();
  const tops = await window.evaluate(() => {
    const seen = window.caretTops;
    window.caretTops = null;
    return seen;
  });
  // Back to the text as it was, for the next.
  await window.keyboard.press("ControlOrMeta+KeyZ");
  await until("undo takes it back", (s) => s.laidOut && !s.text.includes(typed));
  return { start, shown, settled, tops };
}

test("a layout that moves the caret's line on its page leaves it where it is in the window", { skip }, async () => {
  const { start, shown, settled, tops } = await typeAt("takes.\n\n#exercise", "force ".repeat(20));
  assert.equal(settled.page, start.page);
  assert.ok(settled.y > shown.y + 20, `the line moves on its page: ${JSON.stringify({ shown, settled })}`);
  assert.ok(Math.abs(settled.top - shown.top) < 2, JSON.stringify({ shown, settled }));
  // Nor was it drawn anywhere else for a frame between.
  const last = tops.slice(tops.findLastIndex((top) => Math.abs(top - shown.top) >= 2) + 1);
  assert.ok(last.length > 1, `the line stands still: ${tops}`);
});

test("so does one that moves the line to another page", { skip }, async () => {
  const { start, shown, settled } = await typeAt("free fall.\n\n#figure", "force ".repeat(20));
  assert.notEqual(settled.page, start.page, "the line moves to the next page");
  assert.ok(Math.abs(settled.top - shown.top) < 2, JSON.stringify({ shown, settled }));
});
