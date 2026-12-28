// Tables on the page view, on the real addon (#150, API 0.2.30): the
// tables corpus opened from memory, an edge between two of its grid's
// columns dragged, two cells merged and a row added, each one undo step,
// laid out again by the addon.
//
//     node test/tables-addon.mjs <path to folio.node> <tables directory>

import { createRequire } from "node:module";
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative, sep } from "node:path";
import assert from "node:assert/strict";

import { addonCore, BlockHandles, EditorSession, REFUSALS } from "../src/index.ts";

const [addonPath, root] = process.argv.slice(2);
const source = "main.fol";
const { Project, Editor } = createRequire(import.meta.url)(addonPath);

function files(dir) {
  return readdirSync(dir)
    .sort()
    .flatMap((name) => {
      const path = join(dir, name);
      return statSync(path).isDirectory() ? files(path) : [path];
    });
}
const all = files(root).map((path) => [relative(root, path).split(sep).join("/"), path]);
const text = (name) => {
  const found = all.find(([p]) => p === name);
  return found ? readFileSync(found[1], "utf8") : null;
};
const project = new Project(text("folio.toml"), text("folio.lock"));
for (const [path, disk] of all) {
  if (path === "folio.toml" || path === "folio.lock") continue;
  if (path.endsWith(".fol") || path.endsWith(".fsty")) project.setSource(path, readFileSync(disk, "utf8"));
  else project.setFile(path, readFileSync(disk));
}

const session = new EditorSession(addonCore(project, new Editor()));
const failures = [];
session.onError = (e) => failures.push(e);
await session.open(source);
await session.settled();
const handles = new BlockHandles(session);
const original = session.text(source);

// The grid on page 1, found down the middle of the page.
const shown = project.pages("pdf", null, null);
let table = null;
for (let y = 0; y < 842 && !table; y += 4) table = project.tableColumns(shown, 0, 297, y);
assert.ok(table, "the first page shows the grid");
assert.equal(table.edges.length, 6, "five columns");

// Hovering a cell offers its grid's edges; the second is dragged right.
const y = table.y + table.height / 2;
await handles.hover(0, (table.edges[0] + table.edges[1]) / 2, y);
assert.ok(handles.columns, "a hovered cell offers its grid's columns");
const edge = table.edges[2];
assert.equal(handles.onColumnEdge(0, edge + 1, y), 2, "the pointer is on the edge");
assert.ok(await handles.startDrag({ page: 0, x: edge, y }));
await handles.drag(0, edge + 30, y);
assert.ok(await handles.drop(), "the drop resizes the columns");
await session.settled();
const resized = session.text(source);
assert.match(resized, /column-tracks: \(\d+(\.\d)?%, \d+(\.\d)?%, \d+(\.\d)?%, \d+(\.\d)?%, \d+(\.\d)?%,\)/u, "shares of the grid");
await session.undo();
await session.settled();
assert.equal(session.text(source), original, "undo restores the tracks");

// Two cells of a row merged into one that spans them.
const from = Buffer.byteLength(original.slice(0, original.indexOf('#qty("0.200"')));
const to = Buffer.byteLength(original.slice(0, original.indexOf('#qty("8.97"')));
await session.select(source, from, to);
assert.equal(await session.mergeCells(), true);
await session.settled();
assert.ok(session.text(source).includes('#cell(colspan: 2)[#qty("0.200", "m") #qty("8.97", "s")]'), "the cells merge");
await session.undo();
await session.settled();
assert.equal(session.text(source), original, "undo splits them again");

// A row added below the caret's.
await session.select(source, from, from);
assert.equal(await session.insertRow(true), true);
await session.settled();
assert.equal(session.text(source).split("\n").length, original.split("\n").length + 1, "one more line");
await session.undo();
await session.settled();
assert.equal(session.text(source), original);

// Text typed a key at a time in cells, items and paragraphs keeps its
// spaces, and Tab goes from cell to cell (#2040): in pipe rows, in a
// `#cell[..]` and across empty cells, in the order they are written.
{
  const doc = [
    "Before",
    "",
    "#grid(column-tracks: (1fr, 1fr, 1fr))[",
    "  | a |  | $x$ |",
    "  | #cell(colspan: 2)[b] | c |",
    "  #cell[d] #cell[] #cell[f]",
    "]",
    "",
    "- item",
    "- next",
    "",
    "#grid(column-tracks: 2)[",
    "  | g | h |",
    "]",
    "",
  ].join("\n");
  const project = new Project('[project]\nentry = "main.fol"\nedition = "2027"\ncompiler = "0.0.0"\n', null);
  project.setSource(source, doc);
  const session = new EditorSession(addonCore(project, new Editor()), { reflowPause: 0 });
  session.onError = (e) => failures.push(e);
  await session.open(source);
  await session.settled();
  const put = async (before) => {
    const at = Buffer.byteLength(doc.slice(0, doc.indexOf(before) + before.length));
    await session.select(source, at, at);
    await session.settled();
  };
  const type = async (text, settle) => {
    for (const c of text) {
      await session.insertText(c);
      if (settle) await session.settled();
    }
    await session.settled();
  };
  for (const settle of [false, true]) {
    for (const before of ["Before", "| a", "| a | ", "[b", "| c", "[d", "#cell[d] #cell[", "- item", "- next", "| h"]) {
      await put(before);
      await type(" m s", settle);
      assert.equal(session.text(source), doc.replace(before, () => `${before} m s`), before);
      // After a space at the end, the caret stands on past the word, on its
      // line; Left goes back to the word, and Backspace takes the space.
      const word = session.view().caret;
      const place = session.focus.offset;
      await type(" ", settle);
      const spaced = session.view().caret;
      assert.deepEqual([spaced.page, spaced.y], [word.page, word.y], `the caret stays on its line after ${before}`);
      assert.ok(spaced.x > word.x && spaced.x < word.x + 10, `the caret moves on after ${before}`);
      await session.move("left");
      assert.equal(session.focus.offset, place);
      await session.select(source, place + 1, place + 1);
      await session.deleteBackward();
      assert.equal(session.text(source), doc.replace(before, () => `${before} m s`), `Backspace after ${before}`);
      while (session.text(source) !== doc) await session.undo();
      await session.settled();
    }
  }

  await put("Before");
  assert.equal(session.inCell(), false);
  const cells = ["| a", "| a | ", "| $x$", "[b", "| c", "[d", "#cell[d] #cell[", "[f"]
    .map((before) => Buffer.byteLength(doc.slice(0, doc.indexOf(before) + before.length)));
  await put("| a");
  for (const at of [...cells.slice(1), cells.at(-1)]) {
    assert.ok(session.inCell());
    await session.moveCell();
    assert.equal(session.focus.offset, at);
  }
  for (const at of [...cells.slice(0, -1).reverse(), cells[0]]) {
    await session.moveCell(true);
    assert.equal(session.focus.offset, at);
  }
  // End after a space that ends a cell stays after it.
  await put("| a");
  await type("b ", false);
  await session.move("lineEnd");
  await type("c", false);
  assert.ok(session.text(source).includes("| ab c |"), session.text(source));
  while (session.text(source) !== doc) await session.undo();
  await session.settled();
  await put("| a");
  // Keys that do not wait for the layout: in the cell after a space too.
  void session.insertText(" ");
  void session.moveCell();
  await session.insertText("z");
  await session.settled();
  assert.ok(session.text(source).includes("| a  | z |"), session.text(source));
}

// Tab leaves a table inside a cell for the cells around it, stays in the
// row of a loop it is in, goes to the end of a cell over several pages, and
// nests an item only outside a table on its line.
{
  const long = Array.from({ length: 60 }, (_, i) => `    Paragraph ${i}.`).join("\n\n");
  const doc = [
    "#grid[#cell[a] #cell[#grid[#cell[x] #cell[y]]] #cell[c]]",
    "",
    "#grid(column-tracks: 2)[",
    "  #for i in range(3) [",
    "    | d | e |",
    `    | ${"wrapped ".repeat(60)}end | f |`,
    "  ]",
    "]",
    "",
    "ab",
    "",
    "Some *bold*",
    "",
    "At $x$",
    "",
    "- one",
    "",
    "#grid(column-tracks: 2)[",
    "  #for i in range(3) [#cell[k ] #cell[l ]]",
    "]",
    "",
    "#grid(column-tracks: 2)[#cell[g] #cell[h#footnote[note]]]",
    "",
    "- #grid(column-tracks: 2)[#cell[p] #cell[q]]",
    "",
    "#grid(column-tracks: 2)[",
    "  #cell[s] #cell[",
    long,
    "  ]",
    "  #cell[t] #cell[u]",
    "  #cell[",
    long.replaceAll("Paragraph", "Line"),
    "  ]",
    "  #cell[v] #cell[z]",
    "]",
    "",
  ].join("\n");
  const project = new Project('[project]\nentry = "main.fol"\nedition = "2027"\ncompiler = "0.0.0"\nstyles = ["long.fsty"]\n', null);
  project.setSource("long.fsty", "grid { row-breakable: true; }\n");
  project.setSource(source, doc);
  const session = new EditorSession(addonCore(project, new Editor()));
  session.onError = (e) => failures.push(e);
  await session.open(source);
  await session.settled();
  const after = (text) => Buffer.byteLength(doc.slice(0, doc.indexOf(text) + text.length));
  const put = async (text) => {
    await session.select(source, after(text), after(text));
    await session.settled();
  };
  const tabs = async (back, ...texts) => {
    for (const text of texts) {
      await session.moveCell(back);
      assert.equal(session.focus.offset, after(text), text);
    }
  };
  await put("#cell[a");
  await tabs(false, "#cell[y", "#cell[c", "#cell[c");
  await tabs(true, "#cell[y", "#cell[x", "#cell[a");

  // The second row the loop makes.
  await put("| d");
  const rows = session.caretMap.stops.filter((s) => s.offset === after("| d"));
  assert.equal(rows.length, 3);
  const line = session.caretMap.lines[rows[1].line];
  await session.click(rows[1].page, rows[1].x, (line.top + line.bottom) / 2);
  const row = session.view().caret;
  await tabs(false, "| e");
  assert.ok(Math.abs(session.view().caret.y - row.y) < 1, "the caret stays in its row");
  // Past a cell of several lines, whose last is nearer to the next row.
  await tabs(false, "wrapped end", "| f");
  const f = session.view().caret;
  const copies = session.caretMap.stops.filter((s) => s.offset === after("| f"));
  assert.ok(Math.abs(session.caretMap.caret(session.caretMap.stops.indexOf(copies[1])).y - f.y) < 1, "in its row past wrapped text");
  await tabs(true, "wrapped end", "| e", "| d");
  assert.ok(Math.abs(session.view().caret.y - row.y) < 1, "and back in it");

  // Delete after a space typed at a paragraph's end keeps the paragraphs apart.
  await put("ab");
  await session.insertText(" ");
  await session.settled();
  await session.deleteForward();
  assert.equal(session.text(source), doc.replace("ab\n", "ab \n"));
  // End comes back to after the space.
  await session.move("lineStart");
  await session.move("lineEnd");
  assert.equal(session.focus.offset, after("ab") + 1);
  await session.deleteBackward();
  assert.equal(session.text(source), doc);

  // After a space past bold text or a formula, the caret stays on its line.
  for (const [end, space] of [["Some *bold*", "Some *bold* "], ["At $x$", "At $x$ "]]) {
    const spaced = doc.replace(end, space);
    project.setSource(source, spaced);
    const other = new EditorSession(addonCore(project, new Editor()));
    await other.open(source);
    await other.settled();
    await other.select(source, after(end) + 1, after(end) + 1);
    await other.settled();
    const { caret } = other.view();
    const stops = other.caretMap.stops;
    const first = stops.findIndex((s) => s.offset === after(end.slice(0, 2)));
    assert.equal(caret.y, other.caretMap.caret(first).y, end);
    assert.ok(caret.x > Math.max(...stops.filter((s) => s.line === stops[first].line).map((s) => s.x)) + 1, end);
    project.setSource(source, doc);
  }

  // The copy of a cell stays the caret's after the space that ends it.
  const third = session.caretMap.stops.filter((s) => s.offset === after("#cell[k"))[2];
  await session.click(third.page, third.x, session.caretMap.caret(session.caretMap.stops.indexOf(third)).y + 2);
  const { y } = session.view().caret;
  await tabs(false, "#cell[l ");
  assert.ok(Math.abs(session.view().caret.y - y) < 1, "the third row");

  // A row the pages do not show yet is a table's too.
  const rowEnd = after("| d | e |");
  await session.edit(source, "Insert row", [{ op: "editSource", range: { start: rowEnd, end: rowEnd }, text: "\n    | m | n |" }],
    { caret: "end" });
  assert.equal(session.inCell(), true);
  await session.undo();
  await session.settled();

  // To the end of a cell's text, not of the note in it.
  await put("#cell[g");
  await tabs(false, "#cell[h");

  await put("#cell[p");
  assert.equal(session.inListItem(), false);
  await tabs(false, "#cell[q");
  await put("- one");
  assert.equal(session.inListItem(), true);

  await session.showPages([0]);
  await put("#cell[s");
  await tabs(false, "Paragraph 59.");
  // With only the page in view on hand, as after typing.
  await session.insertText("x");
  await tabs(true, "#cell[s");
  await session.undo();
  await session.settled();
  // From a short cell to the row after the long one beside it.
  await put("#cell[v");
  await tabs(true, "Line 59.", "#cell[u", "#cell[t");
  await tabs(false, "#cell[u", "Line 59.", "#cell[v", "#cell[z", "#cell[z");
}

// Enter in a pipe row goes to the cell below and never breaks the row, text
// of several lines comes in on one, and Backspace and Delete at a cell's
// ends leave its pipes (#2066); letters typed beside bold or italic text
// are kept (#2067).
{
  const doc = [
    "Start",
    "",
    "#grid(column-tracks: (1fr, 1fr, 1fr))[",
    "  | ab | cd |  |",
    "  |---|",
    "  | $x$ | ef |  |",
    "  | gh | #cell(colspan: 2)[ij] |",
    "  | kl#footnote[note] | m | n |",
    "]",
    "",
    "#grid(column-tracks: 2)[",
    "  #for i in range(3) [",
    "    | o | p |",
    "  ]",
    "  | q | r |",
    "]",
    "",
    "#grid(column-tracks: 2)[",
    "  | s | t |",
    "  | $[0, 1)$ u | v |",
    "]",
    "",
    "A *strong* b _em_ c",
    "",
    "*all*",
    "",
  ].join("\n");
  const project = new Project('[project]\nentry = "main.fol"\nedition = "2027"\ncompiler = "0.0.0"\n', null);
  project.setSource(source, doc);
  const session = new EditorSession(addonCore(project, new Editor()), { reflowPause: 0 });
  session.onError = (e) => failures.push(e);
  await session.open(source);
  await session.settled();
  const after = (text, within = doc) => Buffer.byteLength(within.slice(0, within.indexOf(text) + text.length));
  const put = async (text) => {
    await session.select(source, after(text), after(text));
    await session.settled();
  };
  const restore = async () => {
    while (session.text(source) !== doc) await session.undo();
    await session.settled();
  };

  for (const [from, to] of [
    ["| a", "| $x$"],
    ["| ab", "| $x$"],
    ["| $x$", "| gh"],
    ["| c", "| ef"],
    ["| cd | ", "| ef | "],
    ["| ef", "(colspan: 2)[ij"],
    ["| ef | ", "(colspan: 2)[ij"],
    ["| gh", "| kl"],
    ["| k", "| k"], // The last row.
    ["| n", "| n"],
    ["| r", "| r"],
    ["| o", "| o"], // The next row the loop makes.
    ["| s", "$ u"],
    ["$ u", "$ u"],
  ]) {
    await put(from);
    await session.splitBlock();
    await session.settled();
    assert.equal(session.text(source), doc, `Enter after ${from}`);
    assert.equal(session.focus.offset, after(to), `Enter after ${from}`);
  }
  // Down the rows a loop makes, one by one, and on to the row after them.
  await put("| o | p");
  const tops = [session.view().caret.y];
  for (let i = 0; i < 3; i++) {
    await session.splitBlock();
    assert.equal(session.focus.offset, after(i < 2 ? "| o | p" : "| q | r"), `row ${i}`);
    tops.push(session.view().caret.y);
  }
  assert.deepEqual(tops, tops.toSorted((a, b) => a - b));
  assert.equal(new Set(tops).size, 4);

  // Typed and entered without a pause, and over a selection.
  await put("| ab");
  void session.insertText("1");
  void session.splitBlock();
  void session.insertText("2");
  await session.settled();
  assert.equal(session.text(source), doc.replace("| ab", "| ab1").replace("| $x$", "| $x$2"));
  await restore();
  await session.select(source, after("| "), after("| ab"));
  await session.splitBlock();
  assert.equal(session.text(source), doc);
  assert.deepEqual(session.focus, session.anchor);

  // In brackets, a paragraph as ever.
  for (const [from, made] of [["[i", "[i\n\n  j]"], ["[no", "[no\n\n  te]"]]) {
    await put(from);
    await session.splitBlock();
    await session.settled();
    assert.ok(session.text(source).includes(made), session.text(source));
    await restore();
  }

  // Pasted and composed.
  for (const [from, text, made] of [
    ["| a", "1\n2 \r\n\n 3\n", "| a1 2 3b |"],
    ["| cd | ", "x | y\nz\n", "| cd | x \\| y z |"],
    ["| t", "\n", "| t |"],
    ["$ u", "1\n2", "$ u1 2 | v |"],
  ]) {
    await put(from);
    await session.paste(text);
    await session.settled();
    assert.ok(session.text(source).includes(made), session.text(source));
    assert.equal(session.text(source).split("\n").length, doc.split("\n").length);
    await restore();
  }
  await put("| a");
  await session.compositionStart();
  await session.compositionUpdate("1\n2");
  await session.settled();
  assert.ok(session.text(source).includes("| a1 2b |"), session.text(source));
  await session.compositionCommit("1\n3");
  await session.settled();
  assert.ok(session.text(source).includes("| a1 3b |"), session.text(source));
  await restore();

  // At a cell's ends.
  for (const [from, back] of [
    ["| ", true], ["| ab", false], ["| ab | ", true], ["| cd", false], ["| cd | ", true], ["| cd | ", false],
    ["| ef", false], ["| ef | ", true], ["| ef | ", false], ["| $x$ | ", true], ["| gh", false], ["| m | n", false],
    ["  | o | ", true], ["    | o | p", false], ["| s", false], ["| s | t", false],
  ]) {
    await put(from);
    for (let i = 0; i < 4; i++) {
      await (back ? session.deleteBackward() : session.deleteForward());
      await session.settled();
    }
    assert.equal(session.text(source), doc, `${back ? "Backspace" : "Delete"} after ${from}`);
  }

  // Beside bold and italic text, typed at once and with a layout between.
  for (const settle of [false, true]) {
    for (const [from, text, was, made] of [
      ["*strong*", "xy z", "*strong* b", "*strongxy* z b"],
      ["A ", "xy z", "*strong*", "*xy zstrong*"],
      ["_em_", "xy", "_em_", "_emxy_"],
      ["* b ", "xy", "_em_", "_xyem_"],
      ["*all*", "xy", "*all*", "*allxy*"],
    ]) {
      await put(from);
      for (const c of text) {
        await session.insertText(c);
        if (settle) await session.settled();
      }
      await session.settled();
      assert.equal(session.text(source), doc.replace(was, made), `${text} after ${from}`);
      assert.ok(session.view().caret);
      await restore();
    }
  }

  // The space beside bold and italic text deleted, by a key, as a selection
  // and cut: the words join and nothing else changes (#2083). A letter typed
  // where it stood goes outside.
  for (const [from, forward, was, made, typed] of [
    ["*strong* ", false, "*strong* b", "#strong[strong]b", "#strong[strong]xb"],
    ["*strong*", true, "*strong* b", "#strong[strong]b", "#strong[strong]xb"],
    ["A ", false, "A *strong*", "A#strong[strong]", "Ax#strong[strong]"],
    ["_em_ ", false, "_em_ c", "#emph[em]c", "#emph[em]xc"],
    ["* b ", false, "b _em_", "b#emph[em]", "bx#emph[em]"],
  ]) {
    const at = after(from);
    const start = forward ? at : at - 1;
    for (const way of ["key", "selection", "cut", "typed", "composed"]) {
      if (way === "key") {
        await put(from);
        await (forward ? session.deleteForward() : session.deleteBackward());
      } else {
        await session.select(source, start, start + 1);
        await session.settled();
        if (way === "selection") await session.deleteBackward();
        else if (way === "cut") assert.equal(await session.copy(true), " ");
        else if (way === "typed") await session.insertText("x");
        else {
          await session.compositionStart();
          await session.compositionUpdate("n");
          await session.compositionCommit("x");
        }
      }
      await session.settled();
      const over = way === "typed" || way === "composed";
      assert.equal(session.text(source), doc.replace(was, over ? typed : made), `${way} after ${from}`);
      assert.ok(session.laidOut && session.view().caret, `${way} after ${from}`);
      await restore();
    }
    // The key pressed again takes the letter before or after.
    await put(from);
    await (forward ? session.deleteForward() : session.deleteBackward());
    await session.insertText(" ");
    await session.settled();
    assert.equal(session.text(source), doc.replace(was, forward || from.endsWith("* ") || from.startsWith("_")
      ? made.replace("]", "] ") : made.replace("#", " #")), `a space again after ${from}`);
    await restore();
  }

  // Lines pasted beside bold text, each a paragraph.
  for (const [from, was, made] of [
    ["A ", "A *strong*", "A one\n\n*twostrong*"],
    ["*strong*", "*strong* b", "*strongone*\n\ntwob"],
  ]) {
    await put(from);
    await session.paste("one\ntwo");
    await session.settled();
    assert.equal(session.text(source), doc.replace(was, made));
    await restore();
  }
  // Composed after bold text, the caret stays outside it, as after a key.
  await put("*strong*");
  await session.compositionStart();
  await session.compositionUpdate("´");
  await session.compositionCommit("é");
  for (const c of " x") await session.insertText(c);
  await session.settled();
  assert.equal(session.text(source), doc.replace("*strong*", "*strongé* x"));
  await restore();
  // A letter an input method shows while it composes keeps the text bold.
  for (const [from, was, shown, made] of [
    ["*strong*", "*strong*", ["*strongn*", "*strongni*"], "*strongú*"],
    ["A ", "*strong*", ["*nstrong*", "*nistrong*"], "*ústrong*"],
  ]) {
    for (const commit of [true, false]) {
      await put(from);
      await session.compositionStart();
      for (const [i, text] of ["n", "ni"].entries()) {
        await session.compositionUpdate(text);
        await session.settled();
        assert.equal(session.text(source), doc.replace(was, shown[i]));
        assert.ok(session.laidOut);
      }
      if (commit) await session.compositionCommit("ú");
      else {
        await session.compositionCancel();
        assert.equal(session.focus.offset, after(from));
      }
      await session.settled();
      assert.equal(session.text(source), commit ? doc.replace(was, made) : doc);
      await restore();
    }
  }

  // While the pages cannot be laid out, a row's pipes stay too.
  await put("| c");
  const failed = [];
  session.onError = (e) => failed.push(e);
  session.core.layout = () => Promise.reject(new Error("no pages"));
  for (let i = 0; i < 6; i++) await session.deleteBackward();
  assert.ok(session.text(source).includes("| ab |d |"), session.text(source));
  for (let i = 0; i < 6; i++) await session.deleteForward();
  assert.ok(session.text(source).includes("| ab ||  |"), session.text(source));
  // In a row the pages have never shown as well.
  const end = after("| gh | #cell(colspan: 2)[ij] |", session.text(source));
  await session.edit(source, "Insert row", [{ op: "editSource", range: { start: end, end }, text: "\n  | y | z | w |" }]);
  await session.select(source, end + 6, end + 6);
  await session.paste("1\n2");
  for (let i = 0; i < 3; i++) await session.deleteForward();
  assert.ok(session.text(source).includes("\n  | y1 2| z | w |"), session.text(source));
  await session.compositionStart();
  await session.compositionCommit("3");
  assert.ok(session.text(source).includes("\n  | y1 23| z | w |"), session.text(source));
  assert.ok(failed.length > 0);
}

// Text the core escapes, or refuses, typed and composed (#2083).
{
  const doc = "Take a*b and c_d here.\n";
  const project = new Project('[project]\nentry = "main.fol"\nedition = "2027"\ncompiler = "0.0.0"\n', null);
  project.setSource(source, doc);
  const core = addonCore(project, new Editor());
  const session = new EditorSession(core);
  session.onError = (e) => failures.push(e);
  const refused = [];
  session.onRefused = (message) => refused.push(message);
  await session.open(source);
  await session.settled();
  const restore = async () => {
    while (session.text(source) !== doc) assert.ok(await session.undo());
    await session.settled();
  };
  const put = (at) => session.select(source, at, at);
  // Before and after a star that is a character, typed on.
  const star = doc.indexOf("*");
  for (const [at, made] of [[star, "a x\\*b"], [star + 1, "a\\* xb"]]) {
    await put(at);
    for (const c of " x") await session.insertText(c);
    assert.equal(session.text(source), doc.replace("a*b", made));
    await restore();
    await put(at);
    await session.compositionStart();
    await session.compositionUpdate(" ");
    await session.compositionUpdate(" ");
    await session.insertText("x");
    assert.equal(session.text(source), doc.replace("a*b", made), "composed");
    await restore();
  }
  // An accent key's own character, committed by the next key, is escaped once.
  await put(4);
  await session.compositionStart();
  await session.compositionUpdate("`");
  assert.equal(session.text(source), doc.replace("Take", "Take\\`"));
  await session.insertText("x");
  assert.equal(session.text(source), doc.replace("Take", "Take\\`x"));
  await restore();
  // Typed over a whole line that ends in a character a letter would make markup.
  for (const line of ["meet @", "a <"]) {
    await session.edit(source, "Edit", [{ op: "editSource", range: { start: 0, end: doc.length - 1 }, text: line }]);
    await session.settled();
    await session.select(source, 0, line.length);
    assert.ok(await session.insertText("b"), line);
    assert.equal(session.text(source), "b\n");
    await restore();
  }
  // Where the core keeps the text, the caret and the selection stay, and
  // nothing goes in beside the selection.
  const { transact } = core;
  core.transact = () => Promise.reject(new Error("the edit would break the file's syntax"));
  await put(9);
  assert.equal(await session.deleteBackward(), false);
  assert.equal(await session.deleteForward(), false);
  assert.deepEqual([session.anchor.offset, session.focus.offset], [9, 9]);
  await session.select(source, 5, 8);
  core.transact = (path, label, ops, group) => (/^replace/u.test(ops[0].op)
    ? Promise.reject(new Error("the edit would break the file's syntax")) : transact.call(core, path, label, ops, group));
  assert.equal(await session.deleteBackward(), false);
  assert.equal(await session.insertText("x"), false);
  await session.copy(true);
  await session.compositionStart();
  await session.compositionUpdate("n");
  await session.compositionCommit("n");
  assert.equal(session.text(source), doc);
  assert.deepEqual([session.anchor.offset, session.focus.offset], [5, 8]);
  assert.equal(refused.length, 6);
}

// Typing right after a reference, a variable, a link and in code, and
// deleting at a line's start: the caret goes on after what was typed, and
// one undo takes it back (D-2229-1).
{
  const doc = [
    "#let speed = 5", "", "#figure(caption: [C])[x] <fig>", "",
    "See @fig here, #speed there, https://a.b too, `code` last.", "", "b - c", "", "In = d", "",
  ].join("\n");
  const project = new Project('[project]\nentry = "main.fol"\nedition = "2027"\ncompiler = "0.0.0"\n', null);
  project.setSource(source, doc);
  const session = new EditorSession(addonCore(project, new Editor()), { reflowPause: 0 });
  session.onError = (e) => failures.push(e);
  const refused = [];
  session.onRefused = (message) => refused.push(message);
  await session.open(source);
  await session.settled();
  const put = async (before) => {
    const at = Buffer.byteLength(doc.slice(0, doc.indexOf(before) + before.length));
    await session.select(source, at, at);
    await session.settled();
  };
  const restore = async () => {
    for (let i = 0; i < 9 && session.text(source) !== doc; i++) assert.ok(await session.undo());
    await session.settled();
    assert.equal(session.text(source), doc);
  };
  for (const settle of [false, true]) {
    for (const [before, made] of [["@fig", "#[@fig]s on"], ["#speed", "#[#speed]s on"], ["https://a.b", "#[https://a.b]s on"],
      ["`co", "`cos on"], ["`code", "`codes on"], ["`code`", "`code`s on"]]) {
      await put(before);
      for (const c of "s on") {
        assert.ok(await session.insertText(c), before);
        if (settle) await session.settled();
      }
      assert.equal(session.text(source), doc.replace(before, () => made));
      await session.settled();
      assert.ok(await session.deleteBackward());
      assert.equal(session.text(source), doc.replace(before, () => made.slice(0, -1)));
      await restore();
      // Composed, as with a dead key, and called off.
      await put(before);
      for (const end of ["compositionCommit", "compositionCancel"]) {
        await session.compositionStart();
        await session.compositionUpdate("´");
        await session.compositionUpdate("ó");
        await session[end]("ó");
        if (end === "compositionCommit") {
          await session.insertText("w");
          // An address ends before a letter that is not ASCII.
          const kept = before.startsWith("http") ? `${before}s on` : made;
          assert.equal(session.text(source), doc.replace(before, () => kept.replace("s on", "ów")));
        }
        await restore();
        await put(before);
      }
    }
  }
  // Backspace goes past a code mark as past a bold word's star.
  await put("`code`");
  assert.ok(await session.deleteBackward());
  assert.equal(session.text(source), doc.replace("`code`", "`cod`"));
  await restore();
  assert.deepEqual(refused, []);
  await put("`co");
  assert.equal(await session.insertText("`"), false);
  assert.deepEqual(refused.splice(0), [REFUSALS.type]);
  for (const [before, presses, made] of [["b", 1, "z \\- c"], ["In", 2, "z \\= d"]]) {
    const line = before === "b" ? "b - c" : "In = d";
    const at = doc.indexOf(line) + before.length;
    await session.select(source, at, at);
    for (let i = 0; i < presses; i++) assert.ok(await session.deleteBackward());
    assert.ok(await session.insertText("z"));
    assert.equal(session.text(source), doc.replace(line, () => made));
    await restore();
  }
  // Several lines pasted into code make a block each, one undo step.
  await put("`co");
  assert.ok(await session.paste("x\ny\nz"));
  assert.equal(session.text(source), doc.replace("`code`", "`cox`\n\n`y`\n\n`zde`"));
  await restore();
  // At the end of code, inside its mark, what follows goes into the new block.
  await put("`code");
  assert.ok(await session.paste("x\ny"));
  assert.equal(session.text(source), doc.replace("`code` last", "`codex`\n\nylast"));
  await restore();
  await put("`code");
  assert.ok(await session.splitBlock());
  assert.ok(await session.insertText("x"));
  assert.equal(session.text(source), doc.replace("`code` last", "`code`\n\nxlast"));
  await restore();
  // Indented lines pasted into a block of code keep their indentation.
  {
    const text = "```\n\n```\n";
    const project = new Project('[project]\nentry = "main.fol"\nedition = "2027"\ncompiler = "0.0.0"\n', null);
    project.setSource(source, text);
    const session = new EditorSession(addonCore(project, new Editor()), { reflowPause: 0 });
    session.onError = (e) => failures.push(e);
    await session.open(source);
    await session.settled();
    await session.select(source, 4, 4);
    assert.ok(await session.paste("if x:\n    a\n    b"));
    assert.equal(session.text(source), "```\nif x:\n    a\n    b\n```\n");
  }
  // Enter at a paragraph's end, then what is typed: a paragraph of its own.
  for (const settle of [false, true]) {
    for (const [text, expected] of [
      ["One\n", "One\n\nab c\n"],
      ["One\n\nTwo\n", "One\n\nab c\n\nTwo\n"],
      ["One\n\n#grid[\n  | a |\n]\n", "One\n\nab c\n\n#grid[\n  | a |\n]\n"],
    ]) {
      const project = new Project('[project]\nentry = "main.fol"\nedition = "2027"\ncompiler = "0.0.0"\n', null);
      project.setSource(source, text);
      const session = new EditorSession(addonCore(project, new Editor()), { reflowPause: 0 });
      session.onError = (e) => failures.push(e);
      await session.open(source);
      await session.settled();
      await session.select(source, 3, 3);
      await session.splitBlock();
      // A space before the first word is left out.
      for (const c of " ab c") {
        await session.insertText(c);
        if (settle) await session.settled();
      }
      assert.equal(session.text(source), expected);
      assert.equal(session.focus.offset, expected.indexOf("ab c") + 4);
      // Pasted there, text may begin with a space too.
      const pasted = expected.replace("ab c", "ab c\n\nd e");
      await session.splitBlock();
      assert.ok(await session.paste(" d e"));
      assert.equal(session.text(source), pasted);
      assert.equal(session.focus.offset, pasted.indexOf("d e") + 3);
    }
  }
  // Empty lines in what is pasted make one break between two blocks, and
  // stay as they are in a block of code.
  for (const [text, at, pasted, expected] of [
    ["One\n", 3, "a\n\nb", "Onea\n\nb\n"],
    ["One\n", 3, "a\r\n\r\n \r\n\r\nb\r\nc", "Onea\n\nb\n\nc\n"],
    ["One\n", 3, "\n\n\nb", "One\n\nb\n"],
    ["- One\n- Two\n", 5, "a\n\nb", "- Onea\n- b\n- Two\n"],
    ["```\n\n```\n", 4, "a\n\n\nb", "```\na\n\n\nb\n```\n"],
  ]) {
    const project = new Project('[project]\nentry = "main.fol"\nedition = "2027"\ncompiler = "0.0.0"\n', null);
    project.setSource(source, text);
    const session = new EditorSession(addonCore(project, new Editor()), { reflowPause: 0 });
    session.onError = (e) => failures.push(e);
    await session.open(source);
    await session.settled();
    await session.select(source, at, at);
    assert.ok(await session.paste(pasted));
    assert.equal(session.text(source), expected, JSON.stringify(pasted));
  }
  // A cut the core refuses writes nothing to the clipboard.
  await session.select(source, doc.indexOf("last"), doc.indexOf("- c"));
  let written = false;
  await session.take(true, () => written = true);
  assert.equal(written, false);
  assert.deepEqual(refused.splice(0), [REFUSALS.cutBlocks]);
  assert.equal(session.text(source), doc);
}

// Selections that reach into, across and over bold, italic and linked text
// are deleted, cut, typed and pasted over, each in one step (#2098).
{
  const link = '#link("https://example.org")[linked words]';
  const doc = `Take the *bold* word, _sloped_ and ${link} on.\n\n- An *item* here\n\n`
    + "See @first and $x + 1$ or $v$ now. #footnote[A note.] End /* unseen */ here.\n\n= Heading <first>\n\n#grid(column-tracks: 2)[\n  | a *cell* b | c |\n]\n";
  const project = new Project('[project]\nentry = "main.fol"\nedition = "2027"\ncompiler = "0.0.0"\n', null);
  project.setSource(source, doc);
  const session = new EditorSession(addonCore(project, new Editor()));
  session.onError = (e) => failures.push(e);
  const refused = [];
  session.onRefused = (message) => refused.push(message);
  await session.open(source);
  await session.settled();
  const byte = (text) => Buffer.byteLength(text);
  const pick = async (from, to, backward = false) => {
    const start = doc.indexOf(from);
    const end = doc.indexOf(to, start) + to.length;
    assert.ok(start >= 0 && end > start, `${from} to ${to}`);
    const [a, b] = [byte(doc.slice(0, start)), byte(doc.slice(0, end))];
    await session.select(source, ...(backward ? [b, a] : [a, b]));
  };
  const back = async (what) => {
    assert.ok(await session.undo(), what);
    assert.equal(session.text(source), doc, `${what}: one step takes it back`);
    await session.settled();
  };
  const gone = {
    Backspace: () => session.deleteBackward(),
    Delete: () => session.deleteForward(),
    cut: async () => (await session.copy(true)) !== "",
  };
  const over = { typed: (t) => session.typeOverSelection(t), pasted: (t) => session.paste(t) };
  for (const [from, to, was, without, withX] of [
    // Across an edge, from either side.
    ["the", "bo", "the *bold*", "*ld*", "x#strong[ld]"],
    ["ld", "wo", "*bold* word", "#strong[bo]rd", "#strong[box]rd"],
    // The whole word, with its delimiters or without them, and what is around it.
    ["bold", "bold", "the *bold* word", "the  word", "the *x* word"],
    ["*bold*", "*bold*", "the *bold* word", "the  word", "the *x* word"],
    ["the", "word", "the *bold* word", "", "x"],
    // From behind the bold word.
    [" word", "wo", "*bold* word", "#strong[bold]rd", "#strong[bold]xrd"],
    // From bold into italic text, both kept.
    ["ld", "slo", "*bold* word, _sloped_", "*bo*_ped_", "*box*_ped_"],
    // A link, in part and whole.
    ["and", "linked", `and ${link}`, link.replace("linked", ""), `x${link.replace("linked", "")}`],
    [link, link, ` ${link} on`, "  on", ` ${link.replace("linked words", "x")} on`],
    ["item", "item", "- An *item* here", "- An  here", "- An *x* here"],
    ["a *", "cell", "| a *cell* b |", "|  b |", "| x b |"],
    ["a *cell* b", "b", "a *cell* b |", " |", "x |"],
    ["c |", "c", "| c |", "|  |", "| x |"],
  ]) {
    for (const [what, act] of Object.entries(gone)) {
      await pick(from, to, what === "Delete");
      assert.equal(await act(), true, `${what} ${from}..${to}: ${refused}`);
      assert.equal(session.text(source), doc.replace(was, () => without), `${what} ${from}..${to}`);
      await session.settled();
      assert.ok(session.laidOut);
      await back(what);
    }
    for (const [what, act] of Object.entries(over)) {
      await pick(from, to);
      assert.equal(await act("x"), true, `${what} ${from}..${to}: ${refused}`);
      assert.equal(session.text(source), doc.replace(was, () => withX), `${what} ${from}..${to}`);
      // The caret stands after it, and the next letter follows it.
      await act("yz");
      assert.ok(session.text(source).includes("xyz"), session.text(source));
      while (session.text(source) !== doc) assert.ok(await session.undo());
      await session.settled();
    }
  }
  // Composed over: the selection goes, the word comes in where it stood.
  await pick("ld", "wo");
  await session.compositionStart();
  await session.compositionUpdate("n");
  await session.compositionCommit("ú");
  await session.settled();
  assert.ok(session.text(source).startsWith("Take the *boú*rd") || session.text(source).startsWith("Take the #strong[boú]rd"),
    session.text(source));
  while (session.text(source) !== doc) assert.ok(await session.undo());
  await session.settled();
  // Lines pasted over bold text start their paragraphs outside it.
  await pick("ld", "wo");
  assert.ok(await session.paste("one\ntwo"), refused.join());
  assert.equal(session.text(source), doc.replace("*bold* word", "#strong[boone]\n\ntword"));
  await back("lines pasted");
  assert.deepEqual(refused, []);
  // A reference and a formula go whole, shown as they are, but are not cut.
  for (const [from, to, was, left] of [["See", "@first", "See @first and", "and"], ["and $", "1$", "and $x + 1$ or", " or"]]) {
    for (const what of ["Backspace", "Delete"]) {
      await pick(from, to);
      assert.equal(await gone[what](), true, `${what} ${from}..${to}: ${refused}`);
      assert.equal(session.text(source), doc.replace(was, left));
      await back(what);
    }
    await pick(from, to);
    await gone.cut();
    assert.equal(session.text(source), doc);
    assert.deepEqual(refused.splice(0), [REFUSALS.cutHeld]);
  }
  // What the pages show elsewhere or not at all, and other blocks, stay.
  for (const [from, to, why] of [
    ["now", "End", "Held"], ["End", "here.", "Held"], ["on.", "An", "Blocks"], ["here\n", "See", "Blocks"], ["b |", " c", "Blocks"],
  ]) {
    await pick(from, to);
    const at = [session.anchor.offset, session.focus.offset];
    for (const act of Object.values(gone)) await act();
    for (const act of Object.values(over)) assert.equal(await act("x"), false, `${from}..${to}`);
    assert.equal(session.text(source), doc);
    assert.deepEqual([session.anchor.offset, session.focus.offset], at);
    assert.deepEqual(refused.splice(0), ["delete", "delete", "cut", "replace", "paste"].map((v) => REFUSALS[`${v}${why}`]), `${from}..${to}`);
  }
}

// Copies keep the markup of what the pages show: bold text, formulas and
// references are pasted as they were, and cut (D-2221-1).
{
  const doc = "#let speed = 3\n\nThe *bold* word, _sloped_ and $x + 1$ or @eq. /* unseen */ End.\n\n- An *item*\n- and $y^2$\n\n"
    + "$ a = b $ <eq>\n\nHere. Plain words.\n\n#grid(column-tracks: 2)[\n  | cell | c |\n]\n\nIts $speed$ #footnote[A *note*.] done.\n";
  const project = new Project('[project]\nentry = "main.fol"\nedition = "2027"\ncompiler = "0.0.0"\n', null);
  project.setSource(source, doc);
  project.setSource("other.fol", "Other text.\n");
  const session = new EditorSession(addonCore(project, new Editor()));
  session.onError = (e) => failures.push(e);
  const refused = [];
  session.onRefused = (message) => refused.push(message);
  await session.open(source);
  await session.settled();
  const select = (from, to = from) => session.select(source, doc.indexOf(from), doc.indexOf(to, doc.indexOf(from)) + to.length);
  const after = (text) => session.select(source, doc.indexOf(text) + text.length, doc.indexOf(text) + text.length);
  const copy = async () => {
    let copied = null;
    await session.take(false, (c) => {
      copied = c;
      return true;
    });
    return copied;
  };
  for (const [from, to, at, text, made] of [
    ["The", "bold", "Here.", "The bold", "Here.The *bold* Plain"],
    ["old", "wo", "Here. ", "old wo", "Here. *old* woPlain"],
    ["_sloped_", "@eq", "Here. ", null, "Here. _sloped_ and $x + 1$ or #[@eq]Plain"],
    ["@eq", "End", "Here. ", null, "Here. @eq. EndPlain"],
    ["$x + 1$", "$x + 1$", "cell", null, "| cell$x + 1$ | c |"],
    ["An", "$y^2$", "Here.", null, "Here.An *item*\n\nand $y^2$ Plain"],
    ["An", "$y^2$", "cell", null, "| cellAn *item* and $y^2$ | c |"],
    ["$speed$", "done", "Here. ", null, "Here. $speed$ #footnote[A *note*.] donePlain"],
  ]) {
    await select(from, to);
    const copied = await copy();
    if (text !== null) assert.equal(copied.text, text);
    assert.ok(copied.markup, `${from}..${to}`);
    await after(at);
    assert.ok(await session.paste(copied.text, copied.markup), refused.join());
    assert.ok(session.text(source).includes(made), `${from}..${to}: ${session.text(source)}`);
    // The caret stands after it, and the next letter follows it.
    const now = session.text(source);
    const { offset } = session.focus;
    assert.equal(session.anchor.offset, offset);
    const rest = doc.slice(doc.indexOf(at) + at.length).trimStart();
    assert.equal(Buffer.from(now).subarray(offset).toString().trimStart(), rest, `${from}..${to}`);
    await session.settled();
    assert.ok(session.laidOut);
    assert.ok(await session.undo());
    assert.equal(session.text(source), doc, "one step takes it back");
    await session.settled();
  }
  // Plain text has no markup.
  await select("Plain words");
  assert.deepEqual(await copy(), { text: "Plain words", markup: null });
  // Cut where the clipboard has the markup, kept where it has only the text.
  await select("$x + 1$");
  await session.take(true, () => false);
  assert.equal(session.text(source), doc);
  assert.deepEqual(refused.splice(0), [REFUSALS.cutHeld]);
  let cut = null;
  await session.take(true, (c) => {
    cut = c;
    return true;
  });
  assert.equal(session.text(source), doc.replace("$x + 1$", ""));
  assert.ok(await session.paste(cut.text, cut.markup));
  assert.equal(session.text(source), doc);
  while (session.text(source) !== doc || session.state(source).undoLabel) assert.ok(await session.undo());
  // A copy that fails cuts nothing.
  await select("$x + 1$");
  await session.take(true, () => Promise.reject(new Error("no clipboard")));
  assert.match(String(failures.pop()), /no clipboard/u);
  assert.equal(session.text(source), doc);
  // A name another file does not define comes as text there.
  await select("$speed$");
  const speed = await copy();
  assert.deepEqual(speed.markup.names, ["speed"]);
  await session.load("other.fol");
  await session.select("other.fol", 5, 5);
  assert.ok(await session.paste(speed.text, speed.markup));
  assert.equal(session.text("other.fol"), `Other${speed.text} text.\n`);
  // Inside a string, which takes no markup, nothing goes in at all.
  assert.deepEqual(refused, []);
}

// Enter goes down its own column where cells share their edges.
{
  const doc = "#grid(column-tracks: (10pt, 60pt, 1fr))[\n  | a | bc | d |\n  | e | fg | h |\n]\n";
  const project = new Project('[project]\nentry = "main.fol"\nedition = "2027"\ncompiler = "0.0.0"\nstyles = ["tight.fsty"]\n', null);
  project.setSource("tight.fsty", "cell { padding: 0pt; }\n");
  project.setSource(source, doc);
  const session = new EditorSession(addonCore(project, new Editor()));
  session.onError = (e) => failures.push(e);
  await session.open(source);
  await session.settled();
  for (const [from, to] of [["a", "e"], ["| b", "fg"], ["| ", "e"], ["a | ", "fg"], ["bc", "fg"], ["bc | ", "h"]]) {
    const after = (text) => doc.indexOf(text, 40) + text.length;
    await session.select(source, after(from), after(from));
    await session.splitBlock();
    assert.equal(session.focus.offset, after(to), `Enter after ${from}`);
  }
}

// Enter goes on over the page, in a table inside another's cell too.
{
  const rows = Array.from({ length: 70 }, (_, i) => `    | l${i}. | r${i}. |`).join("\n");
  const doc = `#grid(column-tracks: (60pt, 1fr))[\n  #cell[side]\n  #cell[#grid(column-tracks: 2)[\n${rows}\n  ]]\n  | last | x |\n]\n`;
  const project = new Project('[project]\nentry = "main.fol"\nedition = "2027"\ncompiler = "0.0.0"\nstyles = ["long.fsty"]\n', null);
  project.setSource("long.fsty", "grid { row-breakable: true; }\n");
  project.setSource(source, doc);
  const session = new EditorSession(addonCore(project, new Editor()));
  session.onError = (e) => failures.push(e);
  await session.open(source);
  await session.settled();
  const after = (text) => doc.indexOf(text) + text.length;
  await session.select(source, after("r0."), after("r0."));
  for (let i = 1; i < 70; i++) {
    await session.splitBlock();
    assert.equal(session.focus.offset, after(`r${i}.`), `row ${i}`);
  }
  assert.ok(session.view().caret.page > 0, "the table is on several pages");
  await session.splitBlock();
  assert.equal(session.focus.offset, after("r69."));
}

// A table shown twice: Enter in its last row stays, and does not go on to
// the next copy's first; the rows of a loop go on below each other. A cell
// that holds only a formula has a row below it as any other.
{
  const doc = "#for i in (1, 2) [\n#grid(column-tracks: 2)[\n  | a | $x$ |\n  | c | d |\n]\n\nBetween\n]\n";
  const project = new Project('[project]\nentry = "main.fol"\nedition = "2027"\ncompiler = "0.0.0"\n', null);
  project.setSource(source, doc);
  const session = new EditorSession(addonCore(project, new Editor()));
  session.onError = (e) => failures.push(e);
  await session.open(source);
  await session.settled();
  const after = (text) => doc.indexOf(text) + text.length;
  for (const [from, to] of [["| a", "| c"], ["| c", "| c"], ["$x$", "| d"], ["| d", "| d"]]) {
    await session.select(source, after(from), after(from));
    await session.splitBlock();
    assert.equal(session.text(source), doc);
    assert.equal(session.focus.offset, after(to), `Enter after ${from}`);
  }
  // Copies on pages of their own, with no text between them or after them.
  {
    const doc = '#for i in (1, 2, 3) [\n#grid(column-tracks: 2, break-before: "page")[\n  | a | b |\n  | c | d |\n]\n]\n';
    const project = new Project('[project]\nentry = "main.fol"\nedition = "2027"\ncompiler = "0.0.0"\n', null);
    project.setSource(source, doc);
    const session = new EditorSession(addonCore(project, new Editor()));
    session.onError = (e) => failures.push(e);
    await session.open(source);
    await session.settled();
    for (const [from, to] of [["| a", "| c"], ["| c", "| c"], ["| d", "| d"]]) {
      await session.select(source, doc.indexOf(from) + 3, doc.indexOf(from) + 3);
      const { page } = session.view().caret;
      await session.splitBlock();
      assert.equal(session.focus.offset, doc.indexOf(to) + 3, `Enter after ${from}`);
      assert.equal(session.view().caret.page, page, `Enter after ${from} stays in its copy`);
    }
  }
  // Many empty lines in what is pasted take no time to join.
  await session.select(source, after("| c"), after("| c"));
  const started = performance.now();
  await session.paste(`1${"\n".repeat(20_000)}2`);
  assert.ok(session.text(source).includes("| c1 2 |"), session.text(source).slice(0, 200));
  assert.ok(performance.now() - started < 5_000);
}

// Enter goes into an empty answer below, past a note from a cell of only a
// formula, and not to a copy of the table on a later page.
for (const [doc, moves] of [
  ["#grid(column-tracks: 2)[\n  | a | b |\n  | #answer(lines: 2)[] | c |\n  | d | e |\n]\n",
    [["| a", "(lines: 2)["], ["(lines: 2)[] | c", "| e"]]],
  ["#grid(column-tracks: 2)[\n  | $x$#footnote[note] | b |\n  | c | d |\n]\n", [["$x$", "| c"], ["| b", "| d"]]],
  [`#for i in (1, 2) [\n#grid(column-tracks: 2)[\n  | a | b |\n  | c | d |\n]\n\n${"Between.\n\n".repeat(45)}]\n`,
    [["| a", "| c"], ["| c", "| c"]]],
  [`#grid(column-tracks: 2)[\n${Array.from({ length: 60 }, (_, i) => `  | ${i === 0 ? "$x$" : `l${i}.`} | r${i}. |\n`).join("")}]\n`,
    [["$x$", "| l1."]]],
]) {
  const project = new Project([
    "[project]", 'entry = "main.fol"', 'edition = "2027"', 'compiler = "0.0.0"', "",
    "[components]", "exam = {}", "", "[variants.markscheme]", 'targets = ["pdf"]', "",
  ].join("\n"), null);
  project.setSource(source, doc);
  const session = new EditorSession(addonCore(project, new Editor(), { target: "pdf", variant: "markscheme", version: null }));
  session.onError = (e) => failures.push(e);
  await session.open(source);
  await session.settled();
  const after = (text) => doc.indexOf(text) + text.length;
  for (const [from, to] of moves) {
    await session.select(source, after(from), after(from));
    await session.splitBlock();
    assert.equal(session.text(source), doc);
    assert.equal(session.focus.offset, after(to), `Enter after ${from}`);
  }
}

// End goes past a formula that ends its paragraph or its cell, and Home
// before one that starts it, and typing goes on there; Up and Down stay in
// the table's column (#2027).
{
  const doc = [
    "The energy is $E = m c^2$",
    "",
    "$a/b$ starts this",
    "",
    "#grid(column-tracks: (1fr, 1fr))[",
    "  | one | is $x/y$ |",
    "  | two | $z$ |",
    "]",
    "",
    "End",
    "",
  ].join("\n");
  const project = new Project('[project]\nentry = "main.fol"\nedition = "2027"\ncompiler = "0.0.0"\n', null);
  project.setSource(source, doc);
  const session = new EditorSession(addonCore(project, new Editor()), { reflowPause: 0 });
  session.onError = (e) => failures.push(e);
  await session.open(source);
  await session.settled();
  const after = (text) => Buffer.byteLength(doc.slice(0, doc.indexOf(text) + text.length));
  const put = async (text) => {
    await session.select(source, after(text), after(text));
    await session.settled();
  };
  for (const [from, motion, to] of [
    ["The en", "lineEnd", "c^2$"],
    ["starts", "lineStart", "c^2$\n\n"],
    ["| is", "lineEnd", "x/y$"],
    ["| on", "down", "| tw"],
    ["| tw", "up", "| on"],
    ["| two", "down", "End"],
    ["| two | $z$", "up", "| is"],
  ]) {
    await put(from);
    await session.move(motion);
    assert.equal(session.focus.offset, after(to), `${motion} from ${from}`);
    await session.insertText("so");
    await session.settled();
    const at = after(to);
    const bytes = Buffer.from(doc);
    assert.equal(session.text(source), `${bytes.subarray(0, at)}so${bytes.subarray(at)}`, `typing after ${motion} from ${from}`);
    while (session.text(source) !== doc) await session.undo();
    await session.settled();
  }
}

// Down a table that goes on in the next column of text keeps to its column,
// past a cell across both too (#2027).
{
  const rows = Array.from({ length: 24 }, (_, i) => (i === 17 ? "| #cell(colspan: 2)[wide] |" : `| a${i}. | b${i}. |`));
  const doc = `#element set() {\n  kind: block\n  body: blocks\n}\n\n#set(class: "two")[\n#grid(column-tracks: (1fr, 1fr))[\n${rows.join("\n")}\n]\n]\n`;
  const project = new Project(
    '[components]\nmulticol = {}\n\n[project]\nentry = "main.fol"\nedition = "2027"\ncompiler = "0.0.0"\nstyles = ["main.fsty"]\n', null);
  project.setSource("main.fsty", "page { page-size: A5; }\n.two { columns: 2; column-gap: 12pt; }\n");
  project.setSource(source, doc);
  const session = new EditorSession(addonCore(project, new Editor()));
  session.onError = (e) => failures.push(e);
  await session.open(source);
  await session.settled();
  await session.select(source, doc.indexOf("b0."), doc.indexOf("b0."));
  const xs = new Set([Math.round(session.view().caret.x)]);
  for (let i = 1; i < 24; i++) {
    await session.move("down");
    xs.add(Math.round(session.view().caret.x));
    if (i !== 17) assert.equal(session.focus.offset, doc.indexOf(`b${i}.`), `row ${i}`);
  }
  assert.ok(xs.size > 1, "the table goes on in the second column");
}

// While the pages cannot be laid out, a row's outer pipes stay too.
{
  const doc = "#grid(column-tracks: 2)[\n  | a | b |\n]\n";
  const project = new Project('[project]\nentry = "main.fol"\nedition = "2027"\ncompiler = "0.0.0"\n', null);
  project.setSource(source, doc);
  const session = new EditorSession(addonCore(project, new Editor()));
  session.onError = () => {};
  session.onRefused = () => {};
  await session.open(source);
  await session.settled();
  session.core.layout = () => Promise.reject(new Error("no pages"));
  await session.edit(source, "Edit", [{ op: "editSource", range: { start: doc.length, end: doc.length }, text: "\nx" }]);
  const [first, last] = [doc.indexOf("| a"), doc.indexOf("b |") + 3];
  await session.select(source, last, last);
  await session.deleteBackward();
  await session.select(source, first, first);
  await session.deleteForward();
  assert.equal(session.text(source), `${doc}\nx`);
  // A letter typed over bold text there takes its place and is bold.
  const text = `${doc}\n*strong*`;
  await session.edit(source, "Edit", [{ op: "editSource", range: { start: text.length - 8, end: text.length - 7 }, text: "*strong*" }]);
  await session.select(source, text.length - 8, text.length);
  await session.insertText("y");
  assert.equal(session.text(source), `${doc}\n*y*`);
}

assert.deepEqual(failures, []);
console.log("tables on the page view: ok");

// A cell that holds an empty answer: Tab goes into the answer and out of it
// again, and an empty `#cell[]` keeps its one stop (#2041).
{
  const doc = [
    "#grid(column-tracks: (1fr, 1fr, 1fr))[",
    "  | a | #answer(lines: 2)[] | c |",
    "  #cell[d] #cell[#answer(lines: 2)[]] #cell[]",
    "]",
    "",
  ].join("\n");
  const paper = new Project([
    "[project]", 'entry = "main.fol"', 'edition = "2027"', 'compiler = "0.0.0"', 'lang = "en"', "",
    "[components]", "exam = {}", "", "[variants.markscheme]", 'targets = ["pdf"]', "",
  ].join("\n"), null);
  paper.setSource("main.fol", doc);
  const session = new EditorSession(addonCore(paper, new Editor(), { target: "pdf", variant: "markscheme", version: null }));
  const failures = [];
  session.onError = (e) => failures.push(e);
  await session.open("main.fol");
  await session.settled();
  const at = (before) => doc.indexOf(before) + before.length;
  const cells = [at("| a"), at("| #answer(lines: 2)["), at("| c"), at("#cell[d"), at("#cell[#answer(lines: 2)["), at("#cell[#answer(lines: 2)[]] #cell[")];
  for (const offset of cells) {
    assert.equal(session.caretMap.stops.filter((s) => s.offset === offset).length, 1, `one stop at ${offset}`);
  }
  await session.select("main.fol", cells[0], cells[0]);
  for (const offset of cells.slice(1)) {
    assert.ok(session.inCell());
    await session.moveCell();
    assert.equal(session.focus.offset, offset, "Tab");
  }
  for (const offset of cells.slice(0, -1).reverse()) {
    await session.moveCell(true);
    assert.equal(session.focus.offset, offset, "Shift+Tab");
  }
  // Typed in the answer, spaces and all, and on to the next cell.
  await session.moveCell();
  for (const letter of "It falls") await session.insertText(letter);
  await session.settled();
  await session.moveCell();
  await session.insertText("!");
  await session.settled();
  assert.equal(session.text("main.fol").split("\n")[1].replace(/ +/gu, " "), " | a | #answer(lines: 2)[It falls] | c! |");
  assert.deepEqual(failures, []);
}

// The grip of a formula in a line would stand on the word before it, where a
// press places the caret (#2027). That of a paragraph, beside its text, stays.
{
  const doc = "Some words$x + 1$ and more.\n\nNext.\n";
  const project = new Project('[project]\nentry = "main.fol"\nedition = "2027"\ncompiler = "0.0.0"\n', null);
  project.setSource(source, doc);
  const session = new EditorSession(addonCore(project, new Editor()));
  session.onError = (e) => failures.push(e);
  await session.open(source);
  await session.settled();
  const handles = new BlockHandles(session);
  const map = session.caretMap;
  const end = map.caret(map.stops.findIndex((s) => s.offset === doc.indexOf("$")));
  const y = end.y + end.height / 2;
  await handles.hover(0, end.x + 3, y);
  assert.notEqual(handles.hovered, null, "the formula is under the pointer");
  assert.ok(handles.marks(0).some((m) => m.kind === "handle" && m.handle === "block" && m.element === "math"));
  for (let x = end.x - 12; x < end.x + 3; x++) assert.equal(handles.onGrip(0, x, y), false, `${x - end.x} beside the formula`);
  const start = map.caret(0);
  await handles.hover(0, start.x + 5, y);
  assert.ok(handles.onGrip(0, start.x - 5, y), "the paragraph's grip");
  assert.deepEqual(failures, []);
}
