// Caret maps page by page (#1906): a session on a core that answers only
// for the pages asked for behaves as one that is given the whole map with
// every layout, and asks for no more than it needs.

import { test } from "node:test";
import assert from "node:assert/strict";

import { addonCore, CaretMap, EditorSession } from "../src/index.ts";
import { blankList, PAGE, pagedCore } from "./toy.mjs";

const lines = (n) => Array.from({ length: n }, (_, i) => `line ${i} żółć${i % 3 === 0 ? "\n" : ""}`).join("\n") + "\n";

/** Sessions on the same files, one with whole maps and one with parts. */
async function pair(files, perPage, options = {}) {
  const sessions = [];
  for (const parts of [false, true]) {
    const core = pagedCore(files, perPage, parts);
    const session = new EditorSession(core, options);
    session.errors = [];
    session.onError = (e) => session.errors.push(String(e));
    await session.open("main.fol");
    sessions.push({ core, session });
  }
  return sessions;
}

/** A small generator of random numbers, the same on every run. */
function random(seed) {
  let x = seed;
  return (n) => {
    x = Math.imul(x ^ (x >>> 15), 0x2c1b3c6d) + 0x9e3779b9 | 0;
    return ((x ^ (x >>> 13)) >>> 0) % n;
  };
}

const state = ({ core, session }) => ({
  focus: session.focus, anchor: session.anchor, files: [...core.files],
  shown: session.shownText(), caret: session.view().caret, errors: session.errors.length,
});

test("a session with some pages' caret maps edits as one with them all", async () => {
  const motions = ["left", "right", "up", "down", "lineStart", "lineEnd", "documentStart", "documentEnd"];
  for (let seed = 1; seed <= 16; seed++) {
    // Every other time the pages are laid out only when a command needs
    // them, so that the state between an edit and its layout is compared.
    const autoLayout = seed % 2 === 0;
    const sessions = await pair({ "main.fol": lines(30), "other.fol": lines(12) }, 4, { autoLayout });
    const next = random(seed);
    const log = [];
    for (let i = 0; i < 60; i++) {
      const kind = next(12);
      const [a, b, c] = [next(8), next(100), next(400)];
      log.push([kind, a, b, c]);
      await Promise.all(sessions.map(async ({ core, session }) => {
        const text = session.text("main.fol");
        const places = [...text].reduce((all, ch) => [...all, all.at(-1) + Buffer.byteLength(ch)], [0]);
        if (kind < 5) await session.move(motions[a], b < 30);
        else if (kind === 5) await session.click(b % session.view().lists.length, 10 + c % 90, 10 + c % 60, b < 25);
        else if (kind === 6) await session.insertText("xy"[a % 2]);
        else if (kind === 7) await session.deleteBackward();
        else if (kind === 8) await session.deleteForward();
        else if (kind === 9) await session.select("main.fol", places[c % places.length], places[(c * 7 + b) % places.length]);
        else if (kind === 10) await (b < 50 ? session.undo() : b < 80 ? session.redo() : session.selectAll());
        else {
          // A build that fails for a while: the session goes on with the last pages.
          core.fail = b < 40;
          await session.insertText("z");
        }
        await (autoLayout ? session.settled() : session.drained());
      }));
      const [whole, parts] = sessions.map(state);
      assert.deepEqual(parts, whole, `seed ${seed}, after ${JSON.stringify(log)}`);
    }
  }
});

test("a layout asks for the caret maps of the pages in view and the caret's alone", async () => {
  const [, { core, session }] = await pair({ "main.fol": lines(200) }, 4);
  assert.deepEqual(session.caretMap.pages, [0]);
  await session.showPages([7, 8]);
  assert.deepEqual(session.caretMap.pages, [0, 7, 8]);
  core.calls.length = 0;
  await session.showPages([7, 8]);
  assert.deepEqual(core.calls, [], "pages on hand are not asked for");
  await session.insertText("x");
  await session.settled();
  assert.deepEqual(core.calls.filter((c) => c[0] === "carets"), [["carets", [0, 7, 8]]]);
  // A move to the end takes the last page, and no page between.
  await session.move("documentEnd");
  assert.deepEqual(session.caretMap.pages, [0, 7, 8, 49]);
});

test("pages in view that the core does not answer for are asked for once", async () => {
  const [, { core, session }] = await pair({ "main.fol": lines(40) }, 4);
  let asked = 0;
  core.carets = () => {
    asked++;
    return { pages: [], paths: [], lines: [], stops: [], segments: [] };
  };
  const kinds = [];
  session.subscribe((change) => {
    kinds.push(change.kind);
    // As `<folio-editor>` does with each change it draws.
    void session.showPages([3]);
  });
  await session.showPages([3]);
  await session.drained();
  assert.equal(asked, 1);
  assert.ok(!kinds.includes("carets"));
});

test("a page the typing fast path set takes its place among the pages on hand", async () => {
  const [, { core, session }] = await pair({ "main.fol": lines(40) }, 4);
  await session.showPages([5]);
  const transact = core.transact.bind(core);
  core.transact = (...args) => {
    const event = transact(...args);
    event.page = { index: 0, list: blankList(PAGE.width, PAGE.height) };
    return event;
  };
  // The page's stops, at offsets of the text as it now stands.
  core.typedCaret = () => {
    const typed = pagedCore(Object.fromEntries(core.files), 4, true);
    typed.layout();
    return typed.carets({ pages: [0] });
  };
  await session.insertText("abc");
  await session.drained();
  assert.deepEqual(session.caretMap.pages, [0, 5]);
  assert.equal(session.view().caret.x, PAGE.left + 3 * PAGE.advance);
  // A page that comes into view now is of the last layout: its offsets move with the edit.
  await session.showPages([5, 6]);
  const map = session.caretMap;
  const text = Buffer.from(core.files.get("main.fol"));
  for (const page of [5, 6]) {
    const first = map.stops.find((s) => s.page === page);
    assert.equal(text.subarray(first.offset, first.offset + 5).toString(), "line ", `page ${page}`);
  }
});

test("a map takes pages in at their place", async () => {
  const core = pagedCore({ "main.fol": lines(20) }, 4, true);
  core.layout();
  const whole = new CaretMap(core.carets({ pages: [0, 1, 2, 3, 4] }));
  let map = new CaretMap(core.carets({ pages: [2] }));
  for (const pages of [[4], [0, 3], [1, 2]]) map = map.with(core.carets({ pages }));
  for (const part of ["pages", "paths", "lines", "stops", "segments"]) assert.deepEqual(map[part], whole[part], part);
});

test("a host that passes on only a core's layouts gets whole caret maps", async () => {
  const whole = { paths: ["main.fol"], lines: [], stops: [], segments: [], cells: [] };
  const pages = {
    lists: [blankList(PAGE.width, PAGE.height)],
    caret: JSON.stringify(whole),
    caretPages: () => JSON.stringify({ ...whole, pages: [0] }),
    glyphs: () => null,
  };
  const core = addonCore({ pages: () => pages, setSource() {} }, {}, { target: "pdf" });
  assert.deepEqual(core.layout().caret, whole);
  const { caret, token } = core.layout({ byPage: true });
  assert.equal(caret, undefined);
  assert.deepEqual(core.carets({ pages: [0] }, token).pages, [0]);
  // The layout before is kept, for another session on the core; none older.
  assert.notEqual(core.carets({ pages: [0] }, token - 1), null);
  core.layout();
  assert.equal(core.carets({ pages: [0] }, token - 1), null);
});

test("a session whose layout the core no longer keeps lays out again", async () => {
  const [, { core, session }] = await pair({ "main.fol": lines(40) }, 4);
  // Another session on the core laid out: the toy core keeps the last layout alone.
  core.layout();
  await session.click(6, PAGE.left, PAGE.top + 2);
  assert.equal(session.view().caret.page, 6);
  core.layout();
  await session.move("documentEnd");
  assert.equal(session.view().caret.page, session.view().lists.length - 1);
  assert.deepEqual(session.errors, []);
});

test("a click on a page out of the caret maps on hand is not lost when a layout comes first", async () => {
  const [, { core, session }] = await pair({ "main.fol": lines(40) }, 4);
  const typed = session.insertText("x");
  const laid = session.settled();
  const click = session.click(5, PAGE.left, PAGE.top + 2);
  await Promise.all([typed, laid, click]);
  await session.settled();
  assert.equal(session.view().caret.page, 5);
  assert.equal(core.files.get("main.fol")[0], "x");
});

test("the caret shows on its page after a jump while the pages wait to be laid out", async () => {
  const [{ session: whole }, { session }] = await pair({ "main.fol": lines(80) }, 4, { autoLayout: false });
  for (const s of [whole, session]) {
    await s.insertText("xy");
    await s.select("main.fol", 900, 960);
  }
  assert.ok(session.view().caret.page > 10);
  assert.deepEqual(session.view().caret, whole.view().caret);
  assert.deepEqual(session.view().selection, whole.view().selection);
});

test("the glyph at a point of a page whose caret map is still to come is found", async () => {
  const [whole, parts] = await pair({ "main.fol": lines(30) }, 4);
  const page = 5;
  assert.ok(parts.session.caretMap.segments.every((s) => parts.session.caretMap.lines[s.line].page !== page));
  const segment = whole.session.caretMap.segments.find((s) => whole.session.caretMap.lines[s.line].page === page);
  const line = whole.session.caretMap.lines[segment.line];
  const at = [page, (segment.left + segment.right) / 2, (line.top + line.bottom) / 2];
  const found = await parts.session.glyphAt(...at)();
  assert.notEqual(found, null);
  assert.deepEqual(found, await whole.session.glyphAt(...at)());
});
