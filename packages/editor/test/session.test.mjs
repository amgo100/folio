// The headless editor on a stand-in core (`toy.mjs`): byte offsets,
// the caret map's moves against `folio::caret`'s rules, and the session's
// typing, deleting, undo groups and IME composition as transactions.

import { afterEach, test } from "node:test";
import assert from "node:assert/strict";

import {
  addonCore, applyReplacements, byteAt, byteLength, CaretMap, closers, EditorSession, endOfEdit, graphemeAfter, graphemeBefore, insertedAt, mapOffset, mapThrough, REFUSALS, utf16At,
  writtenAt,
} from "../src/index.ts";
import { blankList, caretData, PAGE, toyCore } from "./toy.mjs";

test("byte offsets and UTF-16 offsets agree", () => {
  const text = "zażółć 你好 🙂!";
  assert.equal(byteLength(text), new TextEncoder().encode(text).length);
  for (let i = 0; i <= text.length; i++) {
    if (/[\udc00-\udfff]/u.test(text[i] ?? "")) continue;
    assert.equal(utf16At(text, byteAt(text, i)), i);
  }
  assert.equal(graphemeBefore("ae\u0301x", 4), 1);
  assert.equal(graphemeAfter("ae\u0301x", 1), 4);
  assert.equal(graphemeBefore("", 0), null);
});

test("offsets move through replacements as a caret does", () => {
  const r = [{ start: 2, end: 2, text: "ab" }, { start: 5, end: 7, text: "" }];
  assert.equal(mapOffset(1, r), 1);
  assert.equal(mapOffset(2, r), 4); // At an insertion: after it.
  assert.equal(mapOffset(4, r), 6);
  assert.equal(mapOffset(6, r), 7); // Inside a deletion: its end.
  assert.equal(mapOffset(9, r), 9);
  assert.equal(endOfEdit(r), 7);
  // The sides callers choose, at an insertion, at the start of replaced text and inside it.
  const sides = (...side) => [2, 5, 6].map((at) => mapOffset(at, [{ start: 2, end: 2, text: "ab" }, { start: 5, end: 7, text: "xyz" }], ...side));
  assert.deepEqual(sides(), [4, 10, 10]);
  assert.deepEqual(sides("before"), [2, 7, 10]);
  assert.deepEqual(sides("insertion"), [4, 7, 10]); // The maths editor's.
  assert.deepEqual(sides("insertion", "start"), [4, 7, 7]); // The graphic editor's and Studio's.
  assert.equal(mapThrough(9, [[{ start: 2, end: 8, text: "x" }], [{ start: 0, end: 1, text: "" }]]), 3);
  // Typed before a star that is escaped with it, and after one.
  const at = (start, text, end = start) => ({ start, end, text });
  assert.deepEqual(insertedAt([[at(1, "x"), at(1, "\\")]], 1), { start: 1, end: 2, aside: 0 });
  assert.deepEqual(insertedAt([[at(1, "\\"), at(2, "x")]], 2), { start: 3, end: 4, aside: 0 });
  // Inside bold text the caret stood behind, and after a deletion.
  assert.deepEqual(insertedAt([[at(2, "x")]], 3), { start: 2, end: 3, aside: 1 });
  assert.deepEqual(insertedAt([[at(1, "", 3)], [at(1, "x")]], 1), { start: 1, end: 2, aside: 0 });
  assert.equal(insertedAt([], 1), null);
  assert.equal(writtenAt([[at(1, "\\"), at(2, "#q[]")], [at(0, "é")]], "#q["), 5);
  assert.equal(writtenAt([[at(1, "x")]], "#q["), null);
  // An insertion and a replacement at one offset: the insertion goes first.
  assert.equal(applyReplacements("0123456789", [{ start: 2, end: 2, text: "x" }, { start: 2, end: 4, text: "y" }]),
    "01xy456789");
});

test("the caret map moves as folio::caret does", () => {
  const map = new CaretMap(caretData(new Map([["main.fol", "abc\n\nde\nfghij"]])));
  // Lines: "abc" (stops 0–3), "de" (4–6), "fghij" (7–12).
  assert.equal(map.length, 13);
  assert.equal(map.at("main.fol", 5), 4);
  assert.equal(map.next(3), 4);
  assert.equal(map.prev(0), null);
  assert.equal(map.down(2, map.stops[2].x), 6); // From "ab|c" to "de|".
  assert.equal(map.down(6, map.stops[2].x), 9);
  assert.equal(map.up(9, map.stops[9].x), 6);
  assert.equal(map.up(1, 0), null);
  assert.equal(map.lineStart(9), 7);
  assert.equal(map.lineEnd(9), 12);
  assert.equal(map.hit(0, 22, 30), 6); // Past the end of "de", on its band.
  assert.equal(map.hit(0, 0, 1000), 7); // Below everything: the last line's start.
  assert.deepEqual(map.selection("main.fol", 1, 6), [
    { page: 0, x: 16, y: 10, width: 12, height: 14 },
    { page: 0, x: 10, y: 24, width: 6, height: 14 },
  ]);
  assert.equal(map.near("main.fol", 4), 4); // The blank line: the next stop.
  assert.equal(map.shows("main.fol", "abc\n\nde\nfghij", 0, 2), true);
  assert.equal(map.shows("main.fol", "abc\n\nde\nfghij", 2, 6), false); // Across the blank line.
  assert.deepEqual(map.caret(4), { page: 0, x: 10, y: 24, height: 14 });
  // Across as the eye sees it: from a line's right end to the next line's left end.
  assert.equal(map.right(3), 4);
  assert.equal(map.left(4), 3);
  assert.equal(map.right(1), 2);
  assert.equal(map.left(0), null);
});

// The failures the sessions of a test reported: none, unless it expects them.
const failures = [];
afterEach(() => assert.deepEqual(failures.splice(0), []));

async function opened(text) {
  const core = toyCore({ "main.fol": text });
  const session = new EditorSession(core);
  session.onError = (e) => failures.push(e);
  await session.open("main.fol");
  return { core, session, text: () => core.files.get("main.fol") };
}

test("a page the core's typing fast path set is shown at once, and laid out in full once typing pauses", async () => {
  const core = toyCore({ "main.fol": "Hello\n" });
  // The core's fast path sets page 0 again for each insertion: here a
  // blank page one point taller, so that it can be told apart.
  const transact = core.transact.bind(core);
  core.transact = (path, label, ops, group) => {
    const event = transact(path, label, ops, group);
    if (ops[0].op === "insertText") {
      event.page = { index: 0, list: blankList(PAGE.width, PAGE.height + 1) };
    }
    return event;
  };
  // Its caret stops, asked for once the page is shown.
  core.typedCaret = () => caretData(core.files);
  const session = new EditorSession(core, { reflowPause: 50 });
  session.onError = (e) => failures.push(e);
  await session.open("main.fol");
  await session.move("lineEnd");
  const layouts = () => core.calls.filter((c) => c[0] === "layout").length;
  const before = layouts();
  await session.insertText("!");
  await session.drained();
  // Shown at once, without a layout, the caret after the new text.
  assert.equal(session.view().lists[0].height, PAGE.height + 1);
  assert.equal(session.view().caret.x, PAGE.left + 6 * PAGE.advance);
  assert.equal(layouts(), before);
  // Typing goes on: still no layout.
  await session.insertText("?");
  await session.drained();
  assert.equal(layouts(), before);
  assert.equal(session.view().caret.x, PAGE.left + 7 * PAGE.advance);
  // Once typing pauses, the full layout replaces the fast page.
  await new Promise((resolve) => setTimeout(resolve, 120));
  await session.drained();
  assert.equal(layouts(), before + 1);
  assert.equal(session.view().lists[0].height, PAGE.height);
  assert.equal(core.files.get("main.fol"), "Hello!?\n");
});

test("an edit the fast path does not take while typing is laid out at once", async () => {
  const core = toyCore({ "main.fol": "Hello\n" });
  const transact = core.transact.bind(core);
  core.transact = (path, label, ops, group) => {
    const event = transact(path, label, ops, group);
    // Letters take the fast path; anything else the full one.
    if (ops[0].op === "insertText" && /^[a-z!]$/i.test(ops[0].text)) {
      event.page = { index: 0, list: blankList(PAGE.width, PAGE.height + 1) };
    }
    return event;
  };
  const session = new EditorSession(core, { reflowPause: 60_000 });
  session.onError = (e) => failures.push(e);
  await session.open("main.fol");
  await session.move("lineEnd");
  const layouts = () => core.calls.filter((c) => c[0] === "layout").length;
  const before = layouts();
  await session.insertText("!");
  await session.drained();
  assert.equal(layouts(), before);
  await session.insertText("1");
  await session.drained();
  // Laid out without waiting for the pause.
  assert.equal(layouts(), before + 1);
  assert.equal(session.view().lists[0].height, PAGE.height);
});

test("typing makes one undo step per word, escaped as the core writes it", async () => {
  const { core, session, text } = await opened("Hello\n");
  await session.move("lineEnd");
  for (const ch of " big *world*") session.insertText(ch);
  await session.settled();
  assert.equal(text(), "Hello big \\*world\\*\n");
  assert.equal(session.text("main.fol"), text());
  assert.equal(session.focus.offset, byteLength("Hello big \\*world\\*"));
  const steps = new Set(core.calls.filter((c) => c[0] === "transact").map((c) => c[4]));
  assert.equal(steps.size, 2); // " big" and " *world*".
  await session.undo();
  assert.equal(text(), "Hello big\n");
  assert.equal(session.focus.offset, byteLength("Hello big"));
  await session.redo();
  assert.equal(text(), "Hello big \\*world\\*\n");
});

test("Ctrl+B and Ctrl+I toggle emphasis and keep the selection on its text", async () => {
  const { core, session, text } = await opened("A quick fox\n");
  await session.select("main.fol", 2, 7);
  assert.equal(await session.toggleEmphasis("strong"), true);
  assert.equal(text(), "A *quick* fox\n");
  assert.equal(session.selectedText(), "quick");
  assert.equal(session.state("main.fol").undoLabel, "Strong");
  assert.equal(await session.toggleEmphasis("strong"), true);
  assert.equal(text(), "A quick fox\n");
  assert.equal(session.selectedText(), "quick");
  const ops = core.calls.filter((c) => c[0] === "transact").map((c) => c[3][0]);
  assert.deepEqual(ops[0], { op: "toggleEmphasis", range: { start: 2, end: 7 }, style: "strong" });
  // A refusal changes nothing and reports nothing.
  let reported = null;
  session.onError = (e) => { reported = e; };
  await session.select("main.fol", 2, 2);
  assert.equal(await session.toggleEmphasis("emph"), false);
  assert.equal(text(), "A quick fox\n");
  assert.equal(reported, null);
  await session.undo();
  assert.equal(text(), "A *quick* fox\n");
});

test("block kinds and Tab in list items go to the core's operations", async () => {
  const { core, session, text } = await opened("Intro\n- one\n- two\n");
  await session.select("main.fol", 2, 2);
  assert.equal(session.inListItem(), false);
  assert.equal(await session.setBlockKind("heading", 2), true);
  assert.equal(text(), "== Intro\n- one\n- two\n");
  assert.equal(session.focus.offset, 5);
  const two = byteLength("== Intro\n- one\n- t");
  await session.select("main.fol", two, two);
  assert.equal(session.inListItem(), true);
  assert.equal(await session.indentItem(), true);
  assert.equal(text(), "== Intro\n- one\n  - two\n");
  assert.equal(session.focus.offset, two + 2);
  assert.equal(await session.indentItem(true), true);
  assert.equal(text(), "== Intro\n- one\n- two\n");
  const ops = core.calls.filter((c) => c[0] === "transact").map((c) => c[3][0]);
  assert.deepEqual(ops[0], { op: "setBlockKind", at: 2, kind: "heading", level: 2 });
  assert.deepEqual(ops[2], { op: "indentItem", at: two + 2, outdent: true });
});

test("arrows, Backspace and Delete move and delete by graphemes the pages show", async () => {
  const { session, text } = await opened("zażółć\n\ngęślą\n");
  await session.move("documentEnd");
  await session.deleteBackward();
  assert.equal(text(), "zażółć\n\ngęśl\n");
  await session.move("up");
  await session.move("lineStart");
  await session.deleteBackward(); // At the start of the document: nothing.
  await session.deleteForward();
  assert.equal(text(), "ażółć\n\ngęśl\n");
  await session.move("lineEnd");
  await session.deleteForward(); // Would join the blocks: not yet.
  assert.equal(text(), "ażółć\n\ngęśl\n");
  await session.move("left", true);
  await session.move("left", true);
  assert.equal(session.selectedText(), "łć");
  session.insertText("x\ny");
  await session.settled();
  assert.equal(text(), "ażóx\n\ny\n\ngęśl\n");
});

test("a composition is provisional: committed as one step, or undone", async () => {
  const { core, session, text } = await opened("ab\n");
  await session.move("right");
  await session.compositionStart();
  for (const t of ["n", "ni", "nih", "niha", "nihao"]) await session.compositionUpdate(t);
  assert.equal(text(), "anihaob\n");
  await session.compositionCommit("你好");
  assert.equal(text(), "a你好b\n");
  assert.equal(session.focus.offset, byteLength("a你好"));
  assert.equal(core.files.size, 1);
  await session.compositionStart();
  await session.compositionUpdate("zh");
  await session.compositionCancel();
  assert.equal(text(), "a你好b\n");
  assert.equal(session.state("main.fol").redoLabel, "Type");
  await session.undo();
  assert.equal(text(), "ab\n");
});

test("clicks and drags select by the caret map", async () => {
  const { session } = await opened("abcdef\nghij\n");
  await session.click(0, 10 + 6 * 2, 15);
  await session.click(0, 10 + 6 * 2, 29, true);
  assert.equal(session.selectedText(), "cdef\ngh");
  const view = session.view();
  assert.equal(view.selection.length, 2);
  assert.equal(view.caret.y, 24);
});

test("a double click selects the word, and a drag on from it whole words (#2118)", async () => {
  const { session, text } = await opened("The café don't stop, a_b 你好世界 $x$\nlast one\n");
  const at = (column) => 10 + 6 * column;
  const word = async (column, y = 15, extend = false) => {
    if (!extend) await session.click(0, at(column), y);
    await session.clickWord(0, at(column), y, extend);
    return session.selectedText();
  };
  assert.equal(await word(5.5), "café");
  assert.equal(session.focus.offset, 9, "the caret is at its end");
  assert.equal(await word(7.9), "café", "on its last letter's right half");
  assert.equal(await word(8.2), "café", "on the space, by the nearer word");
  assert.equal(await word(8.8), "don't");
  assert.equal(await word(19.5), ",", "a mark by itself");
  assert.equal(await word(60, 29), "", "away from any text, the caret alone, as the click put it");
  assert.equal(await word(4, 70), "", "below the text, as on an image");
  // On to the next word, back over the first, and home again.
  await word(5.5);
  assert.equal(await word(10, 15, true), "café don't");
  assert.equal(await word(1, 15, true), "The café");
  assert.equal(session.focus.offset, 0);
  assert.equal(await word(2, 29, true), "café don't stop, a_b 你好世界 $x$\nlast");
  assert.equal(await word(6, 15, true), "café");
  await session.typeOverSelection("tea");
  await session.settled();
  assert.equal(text(), "The tea don't stop, a_b 你好世界 $x$\nlast one\n");
  // Typed at once, on pages laid out before the edit.
  session.insertText("s ");
  session.clickWord(0, at(9.5), 15);
  session.insertText("do");
  await session.settled();
  assert.equal(text(), "The teas  do stop, a_b 你好世界 $x$\nlast one\n");
});

/** A map of `text` on one line, each part of it a glyph per character, or one for the whole (`one`). */
function glyphsOf(text, parts) {
  const segments = [];
  const stops = [];
  for (const [part, { one = false, stop = true } = {}] of parts) {
    const from = text.indexOf(part);
    for (let i = from; i < from + part.length; i += one ? part.length : 1) {
      const end = one ? from + part.length : i + 1;
      segments.push({ line: 0, file: 0, start: i, end, left: i, right: end });
      if (stop) for (const at of [i, end]) stops.push({ page: 0, line: 0, x: at, file: 0, offset: at, rtl: false });
    }
  }
  const map = new CaretMap({ paths: ["m"], lines: [{ page: 0, top: 0, bottom: 1, left: 0, right: 99, size: 1 }], stops, segments });
  return (part, beside = 0) => {
    const from = text.indexOf(part);
    const glyph = map.segments.find((s) => s.start === from);
    const found = map.word("m", text, glyph, beside);
    return found && text.slice(found.start, found.end);
  };
}

test("a word is text the pages show as written, across the glyphs that hold it (#2118)", () => {
  const one = { one: true };
  let word = glyphsOf("a *bold*er snake\\_case $xy$ -- #f() ex", [["a "], ["bold"], ["er snake"], ["\\_", one], ["case "],
    ["xy", { stop: false }], ["--", one], ["#f()", one], ["ex"]]);
  assert.equal(word("old"), "bold", "not the delimiters");
  assert.equal(word("nake"), "snake\\_case", "over an escape");
  assert.equal(word("xy"), null, "a formula's symbols");
  assert.equal(word("--"), null);
  assert.equal(word("#f"), null, "text a call writes");
  assert.equal(word("ex"), "ex");
  // Spaces of one glyph: a line break, two blanks and `~`.
  word = glyphsOf("one\ntwo  six 5~km", [["one"], ["\n", one], ["two"], ["  ", one], ["six 5"], ["~", one], ["km"]]);
  assert.equal(word("\n", 3), "one");
  assert.equal(word("\n", 4), "two");
  assert.equal(word("  ", 7), "two");
  assert.equal(word("  ", 9), "six");
  assert.equal(word("~", 15), "km");
  // A hyphen a break may insert, shown or not.
  word = glyphsOf("photo-?synthesis now", [["photo"], ["synthesis now"]]);
  assert.equal(word("synth"), "photo-?synthesis");
  word = glyphsOf("photo-?synthesis now", [["photo"], ["-?", one], ["synthesis now"]]);
  assert.equal(word("photo"), "photo-?synthesis");
});

test("of text shown twice, the caret stays in the copy double clicked (#2118)", () => {
  const line = (page, top) => ({ page, top, bottom: top + 10, left: 0, right: 40, size: 10 });
  const stop = (page, l, offset) => ({ page, line: l, x: offset * 10, file: 0, offset, rtl: false });
  const map = new CaretMap({ paths: ["m"], lines: [line(0, 0), line(2, 0), line(2, 50)], segments: [],
    stops: [stop(0, 0, 4), stop(2, 1, 4), stop(2, 2, 4)] });
  assert.equal(map.copyAt("m", 4, 2, 5), 1);
  assert.equal(map.copyAt("m", 4, 2, 48), 2);
  assert.equal(map.copyAt("m", 4, 1, 5), 0);
  assert.equal(map.copyAt("m", 5, 2, 5), null);
});

test("a click in the space of content left out takes the caret away", async () => {
  const core = toyCore({ "main.fol": "abcdef\nghij\n" });
  const layout = core.layout.bind(core);
  core.layout = () => {
    const laid = layout();
    return { ...laid, caret: { ...laid.caret, spaces: [{ page: 0, box: [10, 60, 200, 90] }] } };
  };
  const session = new EditorSession(core);
  session.onError = (e) => failures.push(e);
  await session.open("main.fol");
  await session.click(0, 10 + 6 * 2, 15);
  // Not where a selection is drawn into it.
  await session.click(0, 50, 70, true);
  assert.equal(session.focus.offset, 2);
  await session.click(0, 50, 70);
  assert.equal(session.focus, null);
  assert.equal(session.view().caret, null);
  await session.insertText("x");
  assert.equal(core.files.get("main.fol"), "abcdef\nghij\n");
  // Nor is a selection replaced that an input method names before the click's turn.
  await session.select("main.fol", 0, 3);
  void session.click(0, 50, 70);
  assert.equal(await session.replaceAgainst("main.fol", "abcdef\nghij\n", 0, 3, "x"), false);
  assert.equal(core.files.get("main.fol"), "abcdef\nghij\n");
  assert.equal(session.focus, null);
  // Undo and redo go on where the caret was, and put it back.
  await session.click(0, 10 + 6 * 2, 15);
  await session.insertText("x");
  await session.click(0, 50, 70);
  await session.undo();
  assert.equal(core.files.get("main.fol"), "abcdef\nghij\n");
  assert.equal(session.focus.offset, 2);
  await session.click(0, 50, 70);
  await session.redo();
  assert.equal(core.files.get("main.fol"), "abxcdef\nghij\n");
  await session.undo();
  await session.click(0, 50, 70);
  await session.selectAll();
  assert.equal(session.selectedText(), "abcdef\nghij");
  // Below it, the nearest line as before.
  await session.click(0, 10, 95);
  assert.equal(session.focus.offset, 7);
});

test("Backspace takes back a space or a break typed first in an empty body", async () => {
  for (const [before, after] of [["[ ]", "[]"], ["[\n\n]", "[]"], ["[\n\n\n\n]", "[\n\n]"], ["[\n  ]", "[]"], ["[\u00a0]", "[]"], ["[\u2003]", "[]"], ["[]", "[]"]]) {
    const source = (body) => `ab #c${body}\n`;
    const core = toyCore({ "main.fol": source(before) });
    // The pages show "ab" and the empty body's box, with one stop.
    core.layout = () => {
      const text = core.files.get("main.fol");
      const line = (top, right, cell) => ({ page: 0, top, bottom: top + 12, left: 10, right, size: 10, ...(cell ? { cell } : {}) });
      const stop = (line, x, offset) => ({ page: 0, line, x, file: 0, offset, rtl: false });
      return {
        lists: [blankList(PAGE.width, PAGE.height)],
        caret: {
          paths: ["main.fol"],
          lines: [line(10, 22), line(30, 15, [10, 28, 200, 44])],
          stops: [stop(0, 10, 0), stop(0, 16, 1), stop(0, 22, 2), stop(1, 15, Buffer.byteLength(text.slice(0, text.indexOf("]"))))],
          segments: [
            { line: 0, file: 0, start: 0, end: 1, left: 10, right: 16 },
            { line: 0, file: 0, start: 1, end: 2, left: 16, right: 22 },
            // The number of the element around both stands for its call.
            { line: 0, file: 0, start: 0, end: Buffer.byteLength(text), left: 4, right: 10 },
          ],
        },
      };
    };
    const session = new EditorSession(core);
    session.onError = (e) => failures.push(e);
    await session.open("main.fol");
    await session.click(0, 100, 35);
    await session.deleteBackward();
    assert.equal(core.files.get("main.fol"), source(after), JSON.stringify(before));
    assert.equal(session.focus.offset, source(after).indexOf("]"));
  }
});

test("the glyph at a point is one of the line that holds it", async () => {
  const core = toyCore({ "main.fol": "abcdef\n" });
  const line = (top) => ({ page: 0, top, bottom: top + 12, left: 10, right: 40, size: 10 });
  core.layout = () => ({
    lists: [blankList(PAGE.width, PAGE.height)],
    caret: {
      paths: ["main.fol"],
      lines: [line(10), line(21)],
      stops: [{ page: 0, line: 0, x: 10, file: 0, offset: 0, rtl: false }],
      segments: [
        { line: 0, file: 0, start: 0, end: 3, left: 10, right: 40 },
        { line: 1, file: 0, start: 3, end: 6, left: 12, right: 40 },
      ],
    },
  });
  const session = new EditorSession(core);
  await session.open("main.fol");
  // Just below the first line, inside the second, though beside its glyph.
  assert.equal((await session.glyphAt(0, 11, 23)()).offset, 3);
  assert.equal((await session.glyphAt(0, 20, 15)()).offset, 0);
  assert.equal(await session.glyphAt(0, 60, 15)(), null);
  assert.equal(await session.glyphAt(0, 20, 60)(), null);
});

test("a point is on the pages drawn last, not on a layout whose frame is still to come", async () => {
  const session = new EditorSession(toyCore({ "main.fol": "abcdef\n" }), { autoLayout: false });
  await session.open("main.fol");
  session.drew();
  await session.edit("main.fol", "Edit", [{ op: "editSource", range: { start: 0, end: 0 }, text: "xy" }]);
  await session.settled();
  // The "c" as drawn, where the new pages have the "a".
  const c = [0, 10 + 6 * 2.4, 15];
  assert.equal((await session.glyphAt(...c)()).offset, 4);
  await session.click(...c);
  assert.equal(session.focus.offset, 4);
  await session.clickWord(...c);
  assert.equal(session.selectedText(), "xyabcdef");
  session.drew();
  assert.equal((await session.glyphAt(...c)()).offset, 2);
  // Without a view, the pages are those laid out last.
  session.drew(false);
  await session.edit("main.fol", "Edit", [{ op: "editSource", range: { start: 0, end: 0 }, text: "z" }]);
  await session.settled();
  assert.equal((await session.glyphAt(...c)()).offset, 2);
});

test("a point on a page the typing fast path set waits for the page's caret stops", async () => {
  const core = toyCore({ "main.fol": "abcdef\n" });
  const transact = core.transact.bind(core);
  core.transact = (...args) => ({ ...transact(...args), page: { index: 0, list: blankList(PAGE.width, PAGE.height) } });
  core.typedCaret = () => caretData(new Map([["main.fol", "xabcdef\n"]]));
  const session = new EditorSession(core, { autoLayout: false });
  await session.open("main.fol");
  session.drew();
  const c = [0, 10 + 6 * 2.4, 15];
  let found = null;
  const stop = session.subscribe((change) => {
    if (change.kind !== "text") return;
    stop();
    // The page with the letter is drawn, and then pressed.
    session.drew();
    found = session.glyphAt(...c)();
  });
  await session.insertText("x");
  assert.equal((await found).offset, 2);
});

test("a point on a typed page is found on it, though the pages are laid out before its turn", async () => {
  const core = toyCore({ "main.fol": "abcdef\n" });
  const transact = core.transact.bind(core);
  core.transact = (...args) => ({ ...transact(...args), page: { index: 0, list: blankList(PAGE.width, PAGE.height) } });
  core.typedCaret = () => caretData(new Map([["main.fol", "xabcdef\n"]]));
  const session = new EditorSession(core, { autoLayout: false });
  await session.open("main.fol");
  session.drew();
  await session.select("main.fol", 0, 0);
  let glyph = null;
  const stop = session.subscribe((change) => {
    if (change.kind !== "text") return;
    stop();
    session.drew();
    glyph = session.glyphAt(0, 10 + 6 * 2.4, 15);
  });
  await session.insertText("x");
  await session.drained();
  // The full layout puts the text a line down.
  const layout = core.layout.bind(core);
  core.layout = (...args) => {
    const { caret, ...rest } = layout(...args);
    return { ...rest, caret: { ...caret, lines: caret.lines.map((l) => ({ ...l, top: l.top + 40, bottom: l.bottom + 40 })) } };
  };
  await session.settled();
  assert.equal((await glyph()).offset, 2);
});

test("in a table cell with an empty body, a click anywhere is the body's", () => {
  const line = (left, top, extra) => ({ page: 0, top, bottom: top + 12, left, right: left + 40, size: 10, ...extra });
  const stop = (line, x, offset) => ({ page: 0, line, x, file: 0, offset, rtl: false });
  const map = new CaretMap({
    paths: ["main.fol"],
    lines: [line(10, 10), line(10, 60), line(105, 10, { cell: [100, 8, 200, 24] })],
    stops: [stop(0, 10, 1), stop(1, 10, 9), stop(2, 105, 30)],
    segments: [],
    cells: [{ page: 0, box: [0, 0, 100, 80] }, { page: 0, box: [100, 0, 200, 80] }],
  });
  assert.equal(map.hit(0, 150, 65), 2);
  assert.equal(map.hit(0, 90, 65), 1);
  // The cell's own text keeps its clicks, also where a word is wider than the cell.
  const wide = new CaretMap({
    paths: ["main.fol"],
    lines: [{ ...line(105, 10), right: 230 }, line(105, 30, { cell: [100, 28, 200, 44] })],
    stops: [stop(0, 105, 20), stop(0, 230, 29), stop(1, 105, 40)],
    segments: [],
    cells: [{ page: 0, box: [100, 0, 200, 80] }],
  });
  assert.equal(wide.hit(0, 120, 15), 0);
  assert.equal(wide.hit(0, 120, 70), 2);
  // Tab goes to the end of a cell's text, not to an empty note's box in the margin.
  const noted = new CaretMap({
    paths: ["main.fol"],
    lines: [line(10, 10), line(105, 10), line(305, 10, { cell: [300, 8, 380, 24] })],
    stops: [stop(0, 10, 5), stop(1, 105, 20), stop(1, 145, 24), stop(2, 305, 35)],
    segments: [],
    cells: [{ page: 0, box: [0, 0, 100, 80] }, { page: 0, box: [100, 0, 200, 80] }],
  });
  assert.equal(noted.lastIn({ page: 0, file: 0, start: 19, end: 36, grid: 0 }, 0), 2);
});

test("a composition cancelled after an autosave split it leaves nothing", async () => {
  const { core, session, text } = await opened("ab\n");
  await session.move("right");
  await session.compositionStart();
  await session.compositionUpdate("n");
  await session.compositionUpdate("ni");
  core.save("main.fol");
  await session.compositionUpdate("nih");
  await session.compositionCancel();
  assert.equal(text(), "ab\n");
  assert.equal(session.focus.offset, 1);
});

test("typing lays the pages out again by itself, and a failing layout is not retried forever", async () => {
  const { core, session } = await opened("ab\n");
  const layouts = () => core.calls.filter((c) => c[0] === "layout").length;
  const before = layouts();
  session.insertText("x");
  session.insertText("y");
  await session.settled();
  assert.equal(layouts(), before + 1);
  assert.equal(session.caretMap.length, 5);
  const errors = [];
  session.onError = (e) => errors.push(e);
  core.fail = true;
  session.insertText("z");
  await session.settled();
  assert.equal(errors.length, 1);
  assert.equal(session.text("main.fol"), "xyzab\n");
  // Backspace still takes out what broke the build, on the last pages.
  await session.deleteBackward();
  assert.equal(core.files.get("main.fol"), "xyab\n");
  // Arrows move by the last pages, through the edits made since.
  await session.move("right");
  assert.equal(session.focus.offset, 3);
  core.fail = false;
  await session.settled();
  assert.equal(session.caretMap.length, 5);
});

test("text typed while a composition is open commits it first", async () => {
  const { session, text } = await opened("ab\n");
  await session.move("right");
  await session.compositionStart();
  await session.compositionUpdate("ó");
  await session.paste("!");
  assert.equal(text(), "aó!b\n");
  assert.equal(session.composition, null);
});

test("an input method's replacement is made only against the text it saw", async () => {
  const { session, text } = await opened("teh cat\n");
  assert.equal(await session.replaceAgainst("main.fol", "teh cat\n", 0, 3, "the"), true);
  assert.equal(text(), "the cat\n");
  // Moved through an edit before it, made otherwise than the input method saw.
  assert.equal(await session.replaceAgainst("main.fol", "teh cat\n", 4, 7, "dog"), true);
  assert.equal(text(), "the dog\n");
  await session.replaceAgainst("main.fol", "the dog\n", 0, 0, "*");
  assert.equal(text(), "\\*the dog\n");
  assert.equal(await session.replaceAgainst("main.fol", "*the dog\n", 5, 8, "cow"), true);
  assert.equal(text(), "\\*the cow\n");
  // A range the difference touches is left alone.
  await session.replaceAgainst("main.fol", "\\*the cow\n", 6, 6, "*");
  assert.equal(text(), "\\*the \\*cow\n");
  assert.equal(await session.replaceAgainst("main.fol", "\\*the *cow\n", 5, 7, "A"), false);
  assert.equal(text(), "\\*the \\*cow\n");
});

test("a click in text of a file the host did not open opens its buffer", async () => {
  const core = toyCore({ "main.fol": "ab\n", "chapter.fol": "cd\n" });
  const session = new EditorSession(core);
  session.onError = (e) => failures.push(e);
  await session.open("main.fol");
  await session.click(0, 10, 30); // The second line: chapter.fol's "cd".
  assert.deepEqual(session.focus, { path: "chapter.fol", offset: 0 });
  session.insertText("x");
  await session.settled();
  assert.equal(core.files.get("chapter.fol"), "xcd\n");
  assert.equal(core.files.get("main.fol"), "ab\n");
});

test("a first layout that fails leaves a caret to type with", async () => {
  const core = toyCore({ "main.fol": "ab\n" });
  core.fail = true;
  const session = new EditorSession(core);
  session.onError = () => {};
  await session.open("main.fol");
  assert.deepEqual(session.focus, { path: "main.fol", offset: 0 });
  core.fail = false;
  session.insertText("x");
  await session.settled();
  assert.equal(core.files.get("main.fol"), "xab\n");
  assert.equal(session.caretMap.length, 4);
});

test("deleting keeps to text and the breaks between lines, never across blocks", async () => {
  const { session, text } = await opened("first\nsecond\n\nthird\n");
  await session.click(0, 10, 30); // The start of "second".
  await session.deleteBackward(); // The line break inside the block, shown as a space.
  assert.equal(text(), "firstsecond\n\nthird\n");
  await session.move("documentEnd");
  await session.move("up", true);
  await session.settled();
  assert.ok(session.selectedText().includes("\n\n"));
  session.insertText("x"); // Across the blank line: not deleted, typed at the caret.
  await session.settled();
  assert.equal(text().replace("x", ""), "firstsecond\n\nthird\n");
});

test("a heading's line break is no space to delete", async () => {
  const { session, text } = await opened("= Title\nSome text\n");
  await session.click(0, 10 + 6 * 7, 15); // The end of "= Title".
  await session.deleteForward();
  await session.click(0, 10, 30); // The start of "Some".
  await session.deleteBackward();
  assert.equal(text(), "= Title\nSome text\n");
});

test("redo does not bring back a cancelled composition", async () => {
  const { session, text } = await opened("ab\n");
  session.insertText("c");
  await session.compositionStart();
  await session.compositionUpdate("zh");
  await session.compositionCancel();
  await session.redo();
  assert.equal(text(), "cab\n");
  await session.undo();
  await session.redo();
  await session.redo();
  assert.equal(text(), "cab\n");
});

test("an IME's text with a line break splits the block, and events from elsewhere are followed", async () => {
  const { core, session, text } = await opened("ab\n");
  await session.move("right");
  await session.compositionStart();
  await session.compositionUpdate("x");
  await session.compositionCommit("x\ny");
  assert.equal(text(), "ax\n\nyb\n");
  const caret = session.focus.offset;
  // Another view types at the start of the file.
  const event = core.transact("main.fol", "Type", [{ op: "insertText", at: 0, text: "12" }], null);
  await session.receive(event);
  assert.equal(session.text("main.fol"), text());
  assert.equal(session.focus.offset, caret + 2);
});

test("a cancelled composition undoes only its own step", async () => {
  const { core, session, text } = await opened("ab\n");
  await session.move("documentEnd");
  await session.compositionStart();
  await session.compositionUpdate("zh");
  // Another view types at the start and right after the composition, its
  // steps now the buffer's last.
  await session.receive(core.transact("main.fol", "Type", [{ op: "insertText", at: 0, text: "Q" }], null));
  await session.receive(core.transact("main.fol", "Type", [{ op: "insertText", at: 5, text: "R" }], null));
  assert.equal(text(), "QabzhR\n");
  await session.compositionCancel();
  assert.equal(text(), "QabR\n");
});

test("a caret placed at the start of a line keeps to that line where the line before ends at its offset", async () => {
  const core = toyCore({ "main.fol": "abcdef\n" });
  // Two lines whose end and start share offset 3, as after a hyphen.
  core.layout = () => {
    const line = (n) => ({ page: 0, top: 10 + 14 * n, bottom: 24 + 14 * n, left: 10, right: 28, size: 11 });
    const stops = [];
    const segments = [];
    for (const [l, from] of [[0, 0], [1, 3]]) {
      for (let k = 0; k <= 3; k++) stops.push({ page: 0, line: l, x: 10 + 6 * k, file: 0, offset: from + k, rtl: false });
      for (let k = 0; k < 3; k++) segments.push({ line: l, file: 0, start: from + k, end: from + k + 1, left: 10 + 6 * k, right: 16 + 6 * k });
    }
    return { lists: [], caret: { paths: ["main.fol"], lines: [line(0), line(1)], stops, segments } };
  };
  const session = new EditorSession(core);
  session.onError = (e) => failures.push(e);
  await session.open("main.fol");
  await session.move("documentEnd");
  await session.move("lineStart");
  assert.equal(session.focus.offset, 3);
  assert.equal(session.view().caret.y, 24, "drawn on the second line");
  await session.move("up");
  assert.equal(session.focus.offset, 0);
});

test("inline markup is skipped by deleting and left out of copied text", () => {
  const text = "A *bold* claim.\n\nNext";
  // Segments for the characters the pages show, none for the asterisks.
  const shown = [...text].map((c, i) => [c, i]).filter(([c, i]) => c !== "*" && c !== "\n" && !(i === 1 || i === 8));
  const segments = shown.map(([, i]) => ({ line: i < 16 ? 0 : 1, file: 0, start: i, end: i + 1, left: i * 6, right: i * 6 + 6 }));
  const map = new CaretMap({
    paths: ["main.fol"],
    lines: [{ page: 0, top: 0, bottom: 14, left: 0, right: 100, size: 11 }, { page: 0, top: 14, bottom: 28, left: 0, right: 100, size: 11 }],
    stops: [], segments,
  });
  assert.deepEqual(map.beside("main.fol", 3, 0, false), { start: 0, end: 1 }); // Before "b": "A", past "*" and the space.
  assert.deepEqual(map.beside("main.fol", 7, 0, true), { start: 9, end: 10 }); // After "d": past "* ", "c".
  assert.equal(map.shown("main.fol", text, 0, text.length), "A bold claim.\nNext");
});

test("text typed where an undo left the caret in no text goes in where the caret is drawn (#2042)", async () => {
  const { core, session, text } = await opened("abc\n\n\nde\n");
  const said = [];
  session.onRefused = (why) => said.push(why);
  // Bytes 4 to 5, between the lines, stand for a formula's: no stop of the
  // pages is there and the core takes no text.
  const transact = core.transact.bind(core);
  core.transact = (path, label, ops, group) => {
    if (ops[0].op === "insertText" && ops[0].at === 4) throw new Error("byte 4 is not in the text of markup");
    return transact(path, label, ops, group);
  };
  await session.select("main.fol", 4, 4);
  assert.equal(await session.insertText("x"), true);
  assert.equal(await session.insertText("y"), true);
  assert.equal(text(), "abc\n\n\nxyde\n");
  assert.deepEqual(said, []);
  await session.undo();
  assert.equal(text(), "abc\n\n\nde\n");
});

test("an edit that is not made is told, once", async () => {
  const { core, session, text } = await opened("abc\n\nde\n");
  const said = [];
  session.onRefused = (why) => said.push(why);
  await session.undo();
  assert.deepEqual(said.splice(0), [REFUSALS.undo]);
  // At the file's start there is nothing to delete, which is no refusal.
  await session.move("documentStart");
  await session.deleteBackward();
  assert.deepEqual(said.splice(0), []);
  // Across blocks nothing is deleted.
  await session.move("documentEnd");
  await session.move("lineStart");
  assert.equal(await session.deleteBackward(), false);
  assert.deepEqual(said.splice(0), [REFUSALS.delete]);
  // Text the core refuses where the caret is drawn is told, as no failure.
  core.refuse = true;
  assert.equal(await session.insertText("x"), false);
  assert.deepEqual(said.splice(0), [REFUSALS.type]);
  assert.equal(failures.splice(0).length, 0);
  assert.equal(text(), "abc\n\nde\n");
  // An edit that failed is told as the failure it is, and as nothing else.
  core.refuse = false;
  const transact = core.transact.bind(core);
  core.transact = async () => { throw new Error("the core is gone"); };
  assert.equal(await session.insertText("x"), false);
  core.transact = transact;
  assert.deepEqual(said.splice(0), []);
  assert.deepEqual(failures.splice(0).map((e) => e.message), ["the core is gone"]);
});

test("lines refused after the first are told as such, and a failure is not typed again elsewhere", async () => {
  const { core, session, text } = await opened("abc\n\nde\n");
  const said = [];
  session.onRefused = (why) => said.push(why);
  const transact = core.transact.bind(core);
  core.transact = (path, label, ops, group) => {
    if (ops[0].op === "splitBlock") throw new Error("the edit would break the file's syntax");
    return transact(path, label, ops, group);
  };
  await session.select("main.fol", 1, 1);
  assert.equal(await session.insertText("x\ny"), false);
  assert.equal(text(), "axbc\n\nde\n");
  assert.deepEqual(said, [REFUSALS.part]);
  let asked = 0;
  core.transact = async () => { asked++; throw new Error("the core is gone"); };
  await session.select("main.fol", 5, 5);
  assert.equal(await session.insertText("z"), false);
  assert.equal(asked, 1);
  assert.equal(failures.splice(0).length, 1);
});

test("the delimiters that close a block's text at the caret are found", () => {
  for (const [text, want] of [
    ["the *bo|* w", "*"], ["*one\ntw|* y", "*"], ["*a _b|_* c", "_*"], ["a*b c|* d", ""], ["*a* b|* c", ""], ["#emph[a|] b", "]"],
    ['#link("https://a.b/(x)")[tw|] y', "]"], ['#link("https://a.b", body: ")")[tw|] y', "]"], ["#note[a|] b", ""],
    ["`*` a|* b", ""], ["*$x_1$ a|* b", "*"], ["*open\n\na|* b", ""], ["\\*a|* b", ""], ["a|* b", ""],
  ]) {
    const at = text.indexOf("|");
    assert.equal(closers(text.replace("|", ""), at), want, text);
  }
});

test("a selection the core keeps is neither typed over nor beside, and that is told", async () => {
  const { session, text } = await opened("abc\n\nde\n");
  const said = [];
  session.onRefused = (why) => said.push(why);
  await session.select("main.fol", 1, 6);
  assert.equal(await session.typeOverSelection("x"), false);
  assert.equal(text(), "abc\n\nde\n");
  assert.equal(await session.typeOverSelection("y"), false, "the next letter is not typed beside it");
  assert.equal(text(), "abc\n\nde\n");
  assert.deepEqual(said.splice(0), [REFUSALS.replaceBlocks, REFUSALS.replaceBlocks]);
  assert.equal(await session.paste("x"), false);
  assert.equal(await session.deleteBackward(), false);
  assert.equal(await session.deleteForward(), false);
  assert.equal(await session.copy(true), "", "nothing goes on the clipboard");
  assert.deepEqual(said.splice(0), [REFUSALS.pasteBlocks, REFUSALS.deleteBlocks, REFUSALS.deleteBlocks, REFUSALS.cutBlocks]);
  assert.deepEqual([session.anchor.offset, session.focus.offset], [1, 6]);
  await session.select("main.fol", 1, 2);
  assert.equal(await session.typeOverSelection("x"), true);
  assert.equal(text(), "axc\n\nde\n");
  assert.deepEqual(said, []);
});

test("text the core refuses where the caret is leaves the source as it was", async () => {
  const { core, session, text } = await opened("abcd\n");
  const errors = [];
  session.onRefused = (why) => errors.push(why);
  await session.move("right");
  await session.move("right", true);
  core.refuse = true;
  session.insertText("x"); // The selection "b" comes back, selected.
  await session.settled();
  assert.equal(session.selectedText(), "b");
  await session.move("right");
  await session.compositionStart();
  await session.compositionUpdate("ni");
  await session.compositionCommit("你"); // The provisional "ni" goes.
  await session.settled();
  assert.equal(text(), "abcd\n");
  assert.deepEqual(errors, [REFUSALS.type, REFUSALS.type]);
});

test("copied text keeps the breaks between list items, and a selection spans what is between", () => {
  const text = "- first\n- second\n";
  const seg = (start, end, line, left) => ({ line, file: 0, start, end, left, right: left + (end - start) * 6 });
  const map = new CaretMap({
    paths: ["main.fol"],
    lines: [{ page: 0, top: 0, bottom: 14, left: 0, right: 100, size: 11 }, { page: 0, top: 14, bottom: 28, left: 0, right: 100, size: 11 }],
    stops: [],
    // Two words, and a symbol with space around it that no segment covers.
    segments: [seg(2, 7, 0, 10), seg(10, 16, 1, 10)],
  });
  assert.equal(map.shown("main.fol", text, 0, text.length), "first\nsecond");
  const gapped = new CaretMap({
    paths: ["main.fol"], lines: [{ page: 0, top: 0, bottom: 14, left: 0, right: 100, size: 11 }], stops: [],
    segments: [seg(0, 1, 0, 0), seg(2, 3, 0, 20), seg(4, 5, 0, 40)],
  });
  assert.equal(gapped.selection("main.fol", 0, 5).length, 1, "nothing unselected between: one rectangle");
  assert.equal(gapped.selection("main.fol", 0, 1).length + gapped.selection("main.fol", 4, 5).length, 2);
});

test("a click lands where it was made on the pages shown, through the edits made since", async () => {
  const { session, text } = await opened("ab\ncd\n");
  session.insertText("x\n");
  session.click(0, 10 + 6, 30); // After "c" on the pages before the edit.
  session.insertText("y");
  await session.settled();
  assert.equal(text(), "x\n\nab\ncyd\n");
});

test("the addon's core keeps a layout when its typist cannot settle", () => {
  const pages = { lists: [blankList(PAGE.width, PAGE.height)], caret: caretData(new Map()), glyphs: () => null };
  const project = { pages: () => pages };
  let settles = 0;
  const typing = {
    settle() { settles++; throw new Error("the typist's build is not this one"); },
    typeText() { throw new Error("unused"); },
    discard() {},
    caret: () => null,
  };
  const core = addonCore(project, {}, {}, typing);
  const layout = core.layout();
  assert.equal(layout.lists.length, 1);
  assert.equal(settles, 2);
  assert.equal(core.typedCaret(), null);
});

test("the addon's core answers glyphs from the pages a layout's token names", () => {
  let n = 0;
  let fonts = "a";
  const project = {
    pages: () => {
      const which = ++n;
      return { lists: [], caret: caretData(new Map()), fonts, glyphs: () => Uint8Array.of(which) };
    },
  };
  const core = addonCore(project, {}, {});
  const first = core.layout();
  fonts = "b";
  const second = core.layout();
  assert.notEqual(first.token, second.token);
  assert.deepEqual(core.glyphs(0, 10, ["a"], first.token), Uint8Array.of(1));
  assert.deepEqual(core.glyphs(0, 10, ["a"], second.token), Uint8Array.of(2));
  assert.deepEqual(core.glyphs(0, 10, ["a"]), Uint8Array.of(2));
  // Layouts of the same fonts answer for each other.
  for (let i = 0; i < 8; i++) core.layout();
  assert.deepEqual(core.glyphs(0, 10, ["a"], second.token), Uint8Array.of(10));
  // Fonts no longer kept fail, to be asked again, rather than answer
  // another face's glyphs.
  for (const f of ["c", "d", "e", "f"]) {
    fonts = f;
    core.layout();
  }
  assert.throws(() => core.glyphs(0, 10, ["a"], first.token));
  // Without font keys, each layout answers for itself.
  fonts = undefined;
  const third = core.layout();
  core.layout();
  assert.deepEqual(core.glyphs(0, 10, ["a"], third.token), Uint8Array.of(15));
});

test("a change made in two files is undone and redone in both as one step", async () => {
  const core = toyCore({ "main.fol": "#figure[A]\n", "overrides.fsty": "" });
  const session = new EditorSession(core);
  session.onError = (e) => failures.push(e);
  await session.open("main.fol");
  await session.changeFrom("Place float", async () => ({
    files: [
      { path: "main.fol", range: { start: 7, end: 7 }, text: "(id: <f>)" },
      { path: "overrides.fsty", range: { start: 0, end: 0 }, text: "#f { placement: top; }\n" },
    ],
    label: "f",
  }));
  assert.equal(core.files.get("main.fol"), "#figure(id: <f>)[A]\n");
  assert.equal(core.files.get("overrides.fsty"), "#f { placement: top; }\n");
  await session.undo();
  assert.equal(core.files.get("main.fol"), "#figure[A]\n");
  assert.equal(core.files.get("overrides.fsty"), "", "the other file's step goes with it");
  await session.redo();
  assert.equal(core.files.get("main.fol"), "#figure(id: <f>)[A]\n");
  assert.equal(core.files.get("overrides.fsty"), "#f { placement: top; }\n");
});

test("a linked change is not redone once one of its files is edited", async () => {
  const core = toyCore({ "main.fol": "#figure[A]\n", "overrides.fsty": "" });
  const session = new EditorSession(core);
  session.onError = (e) => failures.push(e);
  await session.open("main.fol");
  await session.changeFrom("Place float", async () => ({
    files: [
      { path: "main.fol", range: { start: 7, end: 7 }, text: "(id: <f>)" },
      { path: "overrides.fsty", range: { start: 0, end: 0 }, text: "#f {}\n" },
    ],
  }));
  await session.undo();
  await session.move("lineEnd");
  await session.insertText("x");
  await session.settled();
  await session.undo();
  await session.redo();
  assert.equal(core.files.get("overrides.fsty"), "", "the rule's step stays undone");
});

test("the caret after a space that ends a line stays on that line (#2040)", async () => {
  const { session } = await opened("ab \n\ncd");
  // The toy's pages show the space: a map without it, as real pages are.
  const data = caretData(new Map([["main.fol", "ab\n\ncd"]]));
  const next = data.stops.findIndex((s) => s.offset === 4);
  data.stops.forEach((s, i) => { if (i >= next) s.offset++; });
  data.segments.forEach((s) => { if (s.start >= 4) { s.start++; s.end++; } });
  session.map = new CaretMap(data);
  session.focus = { path: "main.fol", offset: 3 };
  session.anchor = { ...session.focus };
  const end = session.map.caret(session.map.at("main.fol", 2));
  const { caret } = session.view();
  assert.equal(caret.y, end.y);
  assert.ok(caret.x > end.x);
  await session.move("left");
  assert.equal(session.focus.offset, 2);
});

test("text an input method commits with no caret is refused, and told", async () => {
  const { session, text } = await opened("abc\n");
  const said = [];
  session.onRefused = (why) => said.push(why);
  session.focus = null;
  session.anchor = null;
  await session.compositionStart();
  await session.compositionUpdate("ni");
  assert.equal(await session.compositionCommit("你"), false);
  assert.equal(text(), "abc\n");
  assert.deepEqual(said, [REFUSALS.type]);
});

test("an input method's lines refused after the first are told as such", async () => {
  const { core, session, text } = await opened("abc\n");
  const said = [];
  session.onRefused = (why) => said.push(why);
  const transact = core.transact.bind(core);
  core.transact = (path, label, ops, group) => {
    if (ops[0].op === "splitBlock") throw new Error("the edit would break the file's syntax");
    return transact(path, label, ops, group);
  };
  await session.select("main.fol", 1, 1);
  await session.compositionStart();
  await session.compositionUpdate("x");
  assert.equal(await session.compositionCommit("x\ny"), false);
  assert.equal(text(), "axbc\n");
  assert.deepEqual(said.splice(0), [REFUSALS.part]);
  // Where the first line is empty, nothing went in.
  await session.compositionStart();
  await session.compositionUpdate("z");
  assert.equal(await session.compositionCommit("\nz"), false);
  assert.equal(text(), "axbc\n");
  assert.deepEqual(said, [REFUSALS.type]);
});
