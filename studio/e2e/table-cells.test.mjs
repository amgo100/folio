// Typing in table cells on the page (#2040, SPEC §12.4): spaces are kept
// as they are typed, at the ends of a cell's text too, Tab and Shift+Tab
// go from cell to cell and never leave the page, Escape and then Tab does,
// and undo gives back the source as it was. Enter goes to the cell below
// and never breaks a row (#2066).

import { after, before, test } from "node:test";
import assert from "node:assert/strict";

import { launch, missing } from "./harness.mjs";

const skip = missing() ?? false;
if (skip) console.log(`# skipped: ${skip}`);

let studio;
before(async () => { if (!skip) studio = await launch("exam", { autosave: false }); });
after(async () => { await studio?.close(); });

test("a table is filled from the keyboard, its spaces kept", { skip }, async () => {
  const { window, until, caretBefore, state } = studio;
  const laid = (what, test) => until(what, (s) => test(s) && s.laidOut, 60_000);
  const focused = () => window.evaluate(() => document.activeElement?.id);
  await caretBefore("State Newton's third law");
  void window.evaluate(() => window.folioStudio.command("insert-table"));
  const dialog = window.locator("#insert-table");
  await dialog.waitFor({ state: "visible" });
  await dialog.getByLabel("Columns").fill("2");
  await dialog.getByLabel("Rows").fill("2");
  await dialog.getByRole("button", { name: "Insert" }).click();
  await laid("the table is inserted", (s) => /#grid\(column-tracks: \(auto, auto\)/u.test(s.text));
  await window.evaluate(() => window.folioStudio.session.settled());
  await window.locator("#editor").focus();
  const empty = (await state()).text;

  // The rows of the table, each cell's text trimmed.
  const rows = (s) => s.text.slice(s.text.indexOf("#grid(column-tracks: (auto, auto)")).split("\n")
    .filter((l) => /^\s*\|/u.test(l) && !/\|-/u.test(l)).slice(0, 2)
    .map((l) => l.split("|").slice(1, -1).map((c) => c.trim()));
  const holds = (...want) => (s) => JSON.stringify(rows(s)) === JSON.stringify(want);

  // Quick, slow and slower than the pause before a full layout.
  await window.keyboard.type("0 m/s", { delay: 30 });
  await laid("the first cell's spaces are kept", holds(["0 m/s", ""], ["", ""]));
  await window.keyboard.press("Tab");
  await window.keyboard.type("top speed now", { delay: 150 });
  await laid("the second cell's are", holds(["0 m/s", "top speed now"], ["", ""]));
  await window.keyboard.press("Tab");
  await window.keyboard.type("a b", { delay: 600 });
  await laid("Tab goes to the next row", holds(["0 m/s", "top speed now"], ["a b", ""]));
  await window.keyboard.press("Tab");
  await window.keyboard.type("c d", { delay: 30 });
  await laid("the last cell is filled", holds(["0 m/s", "top speed now"], ["a b", "c d"]));

  // In the last cell Tab stays, and Shift+Tab goes back, to the end of
  // the text, where a space, a deletion and more text go in.
  await window.keyboard.press("Tab");
  await window.keyboard.type(" e", { delay: 30 });
  await laid("Tab in the last cell stays there", holds(["0 m/s", "top speed now"], ["a b", "c d e"]));
  assert.equal(await focused(), "editor");
  await window.keyboard.press("Shift+Tab");
  await window.keyboard.press("Shift+Tab");
  await window.keyboard.type("  ", { delay: 30 });
  await window.keyboard.press("Backspace");
  await window.keyboard.type("here", { delay: 30 });
  await laid("Shift+Tab goes to the cells before", holds(["0 m/s", "top speed now here"], ["a b", "c d e"]));
  assert.equal(await focused(), "editor");

  // Escape lets the next Tab leave the page, as from a list item.
  await window.keyboard.press("Escape");
  await window.keyboard.press("Tab");
  assert.notEqual(await focused(), "editor", "the keyboard is not trapped in the table");

  await window.locator("#editor").focus();
  for (let i = 0; i < 40 && (await state()).text !== empty; i++) {
    await window.keyboard.press("ControlOrMeta+KeyZ");
    await window.evaluate(() => window.folioStudio.session.settled());
  }
  assert.equal((await state()).text, empty, "undo gives back the empty table");
});

test("Enter goes down a column and leaves the rows whole (#2066)", { skip }, async () => {
  const { app, window, until, state } = studio;
  const settle = () => window.evaluate(() => window.folioStudio.session.settled());
  const empty = (await state()).text;
  const table = (s) => s.text.slice(s.text.indexOf("#grid(column-tracks: (auto, auto)"));
  const rows = (s) => table(s).split("\n").filter((l) => /^\s*\|/u.test(l) && !/\|-/u.test(l)).slice(0, 2)
    .map((l) => l.split("|").slice(1, -1).map((c) => c.trim()));
  const holds = (...want) => (s) => s.laidOut && JSON.stringify(rows(s)) === JSON.stringify(want);
  // The first cell of the table the test before left empty.
  const first = Buffer.byteLength(empty.slice(0, empty.indexOf("|", empty.indexOf("#grid(column-tracks: (auto, auto)")) + 2));
  await window.evaluate(async (at) => {
    await window.folioStudio.session.select("main.fol", at, at);
    await window.folioStudio.session.settled();
  }, first);
  await window.locator("#editor").focus();

  await window.keyboard.type("ab", { delay: 30 });
  await window.keyboard.press("Enter");
  await window.keyboard.type("ef", { delay: 30 });
  await until("Enter goes to the cell below", holds(["ab", ""], ["ef", ""]), 60_000);
  await window.keyboard.press("ArrowLeft");
  await window.keyboard.press("Enter");
  await settle();
  await window.keyboard.type("g", { delay: 30 });
  await until("in the last row the caret stays", holds(["ab", ""], ["egf", ""]), 60_000);

  // Lines from the clipboard come in on one.
  await window.keyboard.press("Tab");
  await app.evaluate(({ clipboard }) => clipboard.writeText("one\ntwo\n"));
  await window.keyboard.press("ControlOrMeta+KeyV");
  await until("pasted lines come in on one", holds(["ab", ""], ["egf", "one two"]), 60_000);
  assert.equal((await state()).text.split("\n").length, empty.split("\n").length, "no line was added");

  for (let i = 0; i < 20 && (await state()).text !== empty; i++) {
    await window.keyboard.press("ControlOrMeta+KeyZ");
    await settle();
  }
  assert.equal((await state()).text, empty, "undo gives back the empty table");
});

test("the arrow keys go up and down a column (#2027)", { skip }, async () => {
  const { window, until, state } = studio;
  const settle = () => window.evaluate(() => window.folioStudio.session.settled());
  const empty = (await state()).text;
  const table = (text) => text.slice(text.indexOf("#grid(column-tracks: (auto, auto)"));
  const rows = (s) => table(s.text).split("\n").filter((l) => /^\s*\|/u.test(l) && !/\|-/u.test(l)).slice(0, 2)
    .map((l) => l.split("|").slice(1, -1).map((c) => c.trim()));
  const holds = (...want) => (s) => s.laidOut && JSON.stringify(rows(s)) === JSON.stringify(want);
  const first = Buffer.byteLength(empty.slice(0, empty.indexOf("|", empty.indexOf("#grid(column-tracks: (auto, auto)")) + 2));
  await window.evaluate(async (at) => {
    await window.folioStudio.session.select("main.fol", at, at);
    await window.folioStudio.session.settled();
  }, first);
  await window.locator("#editor").focus();

  for (const [i, text] of ["a", "b", "c", "d"].entries()) {
    if (i > 0) await window.keyboard.press("Tab");
    await window.keyboard.type(text, { delay: 30 });
  }
  await until("the table is filled", holds(["a", "b"], ["c", "d"]), 60_000);
  await window.keyboard.press("ArrowUp");
  await settle();
  await window.keyboard.type("1", { delay: 30 });
  await until("Up goes to the cell above", holds(["a", "b1"], ["c", "d"]), 60_000);
  await window.keyboard.press("Shift+Tab");
  await window.keyboard.press("ArrowDown");
  await settle();
  await window.keyboard.type("2", { delay: 30 });
  await until("Down goes to the cell below", holds(["a", "b1"], ["c2", "d"]), 60_000);
  // Out of the last row, past the cell beside.
  await window.keyboard.press("ArrowDown");
  await settle();
  const { offset, text } = await window.evaluate(() => {
    const { session } = window.folioStudio;
    return { offset: session.focus.offset, text: session.text("main.fol") };
  });
  assert.ok(offset > Buffer.byteLength(text.slice(0, text.indexOf("| d |") + 5)), "Down leaves the table from its last row");

  for (let i = 0; i < 20 && (await state()).text !== empty; i++) {
    await window.keyboard.press("ControlOrMeta+KeyZ");
    await settle();
  }
  assert.equal((await state()).text, empty, "undo gives back the empty table");
});
