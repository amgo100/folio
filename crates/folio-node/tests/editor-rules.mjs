// The TypeScript packages' answers to the questions that
// `tests/it/editor_rules.rs` asked the core about the same pages, formulas
// and drawings: the caret's moves, hits and selections of `@folio/editor`,
// the moves in a formula and its caret of `@folio/math-editor`, and the
// coordinates, grid and hits of `@folio/graphic-editor`. Exits with 1 and
// lists the first answers that differ, by question.
//
//     node tests/editor-rules.mjs <documents.json>

import { readFileSync } from "node:fs";

import { CaretMap } from "../../../packages/editor/src/caret.ts";
import { mathCaretAt, mathHit } from "../../../packages/math-editor/src/caret.ts";
import * as math from "../../../packages/math-editor/src/navigate.ts";
import * as graphics from "../../../packages/graphic-editor/src/geometry.ts";

const box = (c) => c && [c.page, c.x, c.y, c.height];
const place = (c) => c && [c.slot.start, c.slot.end, c.at];
const point = ([x, y]) => ({ x, y });

/** The answers about a caret map. */
const carets = (map) => ({
  caret: (i) => box(map.caret(i)),
  next: (i) => map.next(i),
  prev: (i) => map.prev(i),
  left: (i) => map.left(i),
  right: (i) => map.right(i),
  up: (i, x) => map.up(i, x),
  down: (i, x) => map.down(i, x),
  at: (path, offset) => map.at(path, offset),
  nearPage: (path, offset) => {
    const near = map.near(path, offset);
    return near === null ? null : map.stops[near].page;
  },
  hit: (page, x, y) => map.hit(page, x, y),
  selection: (path, start, end) => map.selection(path, start, end).map((a) => [a.page, a.x, a.y, a.width, a.height]),
});

/** The answers about a formula. */
const formulas = (map, formula) => ({
  "math.next": (c) => place(math.next(formula, c)),
  "math.prev": (c) => place(math.prev(formula, c)),
  "math.nextSlot": (c) => place(math.nextSlot(formula, c)),
  "math.prevSlot": (c) => place(math.prevSlot(formula, c)),
  "math.exit": (c) => place(math.exit(formula, c)),
  "math.up": (c) => place(math.up(formula, c)),
  "math.down": (c) => place(math.down(formula, c)),
  "math.slotOf": (c) => {
    const slot = math.slotOf(formula, c);
    return slot < 0 ? null : slot;
  },
  "math.caretAt": (offset) => box(mathCaretAt(map, "main.fol", formula.range, offset)),
  "math.hit": (page, x, y) => mathHit(map, "main.fol", formula.range, page, x, y),
});

/** The answers about a drawing. */
const drawing = (graphic) => ({
  "graphic.snap": (p) => graphics.snap(graphic, p),
  "graphic.toPage": (p) => {
    const { x, y } = graphics.toPage(graphic, p);
    return [x, y];
  },
  "graphic.fromPage": (p) => graphics.fromPage(graphic, point(p)),
  "graphic.partAt": (p, tolerance) => graphics.partAt(graphic, point(p), tolerance),
});

let total = 0;
/** The answers that differ, by question. */
const wrong = new Map();

function compare(where, answers, asked) {
  for (const [question, args, core] of asked) {
    total++;
    const editor = answers[question](...args);
    // As JSON, where -0 is 0.
    if (JSON.stringify(editor) === JSON.stringify(core)) continue;
    const list = wrong.get(question) ?? [];
    list.push(`${where}: ${question}(${args.map((a) => JSON.stringify(a)).join(", ")})\n`
      + `    core:   ${JSON.stringify(core)}\n    editor: ${JSON.stringify(editor)}`);
    wrong.set(question, list);
  }
}

for (const document of JSON.parse(readFileSync(process.argv[2], "utf8"))) {
  const { name, map } = document;
  compare(name, carets(new CaretMap(map)), document.asked);
  // The same pages fetched in two parts and put together, as a session has them.
  const [first, second] = document.parts.map((part) => JSON.parse(part));
  compare(`${name}, in parts`, carets(new CaretMap(first).with(second)), document.asked);
  for (const { formula, asked } of document.formulas) {
    compare(`${name}, the formula at ${formula.range.start}`, formulas(map, formula), asked);
  }
  for (const { graphic, asked } of document.graphics) {
    compare(`${name}, the drawing at ${graphic.call.start}`, drawing(graphic), asked);
  }
}

for (const [question, list] of wrong) {
  console.log(`${question}: ${list.length} answers differ, such as`);
  for (const text of list.slice(0, 4)) console.log(`  ${text}`);
}
if (wrong.size > 0) process.exit(1);
console.log(`the editor's rules match the core's: ${total} answers`);
