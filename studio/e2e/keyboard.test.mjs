// The keyboard stays with the page, end to end (#2042, #2043): what is
// typed after an undo or redo in a formula, and after each kind of action
// of the floating toolbar, by mouse and from Alt+F10, goes into the text,
// and an edit that cannot be made is said in the status bar.

import { after, before, beforeEach, test } from "node:test";
import assert from "node:assert/strict";

import { bytes, launch, missing, steadyBox } from "./harness.mjs";

const skip = missing() ?? false;
if (skip) console.log(`# skipped: ${skip}`);

const TEXT = `= Speeds

The first sum $a + b$ stands here.

A plain paragraph of words.

#figure(caption: [A sledge.])[
  #image("assets/sledge.svg", alt: "A sledge", width: 70%)
]

#question(marks: 2)[
  How far does she go?
]
`;

let studio;
before(async () => { if (!skip) studio = await launch("acceptance"); });
after(async () => { await studio?.close(); });

/** The whole file written anew, and nothing open. */
beforeEach(async () => {
  if (skip) return;
  await studio.window.evaluate(async (text) => {
    const { session, math } = window.folioStudio;
    math?.close();
    await session.settled();
    const old = new TextEncoder().encode(session.text("main.fol")).length;
    await session.edit("main.fol", "Reset", [{ op: "editSource", range: { start: 0, end: old }, text }]);
    await session.settled();
    await window.folioStudio.panels.settled();
  }, TEXT);
  await studio.window.locator("#editor").focus();
});

const undo = () => studio.window.keyboard.press("ControlOrMeta+KeyZ");
const redo = () => studio.window.keyboard.press("ControlOrMeta+Shift+KeyZ");
const text = async () => (await studio.state()).text;
const has = (what, part) => studio.until(what, (s) => s.text.includes(part), 10_000);
const open = () => studio.window.evaluate(() => window.folioStudio.math.open);
const onPage = () => studio.window.waitForFunction(() => document.activeElement?.id === "editor", null, { timeout: 5_000 });

/** A point on the glyphs of the `a + b` of the formula, or of other text, in the window. */
async function pointOf(part, at = 0.5) {
  const disk = await text();
  const start = bytes(disk.slice(0, disk.indexOf(part)));
  return studio.window.evaluate(async ([start, end, at]) => {
    const { session, editor } = window.folioStudio;
    await session.showRange("main.fol", start, end);
    const map = session.caretMap;
    const file = map.paths.indexOf("main.fol");
    const found = map.segments.filter((s) => s.file === file && s.start >= start && s.end <= end);
    const line = map.lines[found[0].line];
    const x = found[0].left + (found.at(-1).right - found[0].left) * at;
    const pages = document.getElementById("pages");
    const box = () => editor.pageRect(line.page, { x, y: line.top, width: 1, height: line.bottom - line.top });
    pages.scrollTop += box().top - pages.getBoundingClientRect().top - 200;
    // A narrow window shows only the left of the page.
    const right = pages.getBoundingClientRect().left + pages.clientWidth;
    pages.scrollLeft = 0;
    pages.scrollLeft += Math.max(0, box().right - right + 60);
    // The floating toolbar follows a scroll a frame later, and is not over the point then.
    for (let i = 0; i < 2; i++) await new Promise(requestAnimationFrame);
    const r = box();
    return { x: r.left, y: r.top + r.height / 2 };
  }, [start, start + bytes(part), at]);
}

/** What stands at a point of the window, for a failure's message. */
const standing = (at) => studio.window.evaluate(({ x, y }) => {
  const pages = document.getElementById("pages");
  const box = pages.getBoundingClientRect();
  const bar = document.getElementById("semantic").getBoundingClientRect();
  const { session, editor } = window.folioStudio;
  return {
    hit: document.elementsFromPoint(x, y).slice(0, 3).map((e) => e.id || e.localName),
    scroll: [pages.scrollLeft, pages.scrollTop],
    pages: [box.left, box.top, box.width, box.height],
    toolbar: [bar.left, bar.top, bar.width, bar.height],
    focus: session.focus, anchor: session.anchor, status: window.folioStudio.state().status,
    grips: editor.handles.marks(0).map((m) => `${m.handle} ${m.element}`),
  };
}, at);

/** Opens the formula by a double click, its caret at its end. */
async function openFormula() {
  // The pages at rest, and the toolbar at the caret not over the formula.
  await studio.window.evaluate(async () => {
    const { session } = window.folioStudio;
    await session.select("main.fol", 2, 2);
    await session.settled();
  });
  const at = await pointOf("a + b");
  const before = await standing(at);
  await studio.window.mouse.dblclick(at.x, at.y);
  try {
    await studio.window.waitForFunction(() => window.folioStudio.math.open, null, { timeout: 10_000 });
  } catch {
    assert.fail(`the double click opened no formula: ${JSON.stringify({ at, before, after: await standing(at) })}`);
  }
  await studio.window.keyboard.press("End");
}

test("text typed after an undo in a formula and Escape goes on after the formula", { skip }, async () => {
  const { window } = studio;
  await openFormula();
  await window.keyboard.type("+c");
  await has("the formula is typed in", "$a + b + c$");
  await undo();
  await has("the undo is made", "$a + b$");
  await window.keyboard.press("Escape");
  await window.keyboard.type(" and more");
  await has("the text follows the formula", "$a + b$ and more stands here.");
  assert.equal(await open(), false);
});

test("text typed after an undo and a redo in a formula goes on after it", { skip }, async () => {
  const { window } = studio;
  await openFormula();
  await window.keyboard.type("+c");
  await has("the formula is typed in", "$a + b + c$");
  await undo();
  await has("the undo is made", "$a + b$");
  await redo();
  await has("the redo is made", "$a + b + c$");
  await window.keyboard.type("+d");
  await has("the formula goes on", "$a + b + c + d$");
  await window.keyboard.press("Escape");
  await window.keyboard.type(" and more");
  await has("the text follows the formula", "$a + b + c + d$ and more stands here.");
});

test("keys, undo, Escape and text pressed without a pause are all kept, in order", { skip }, async () => {
  const { window } = studio;
  await openFormula();
  await window.keyboard.type("+c");
  await window.keyboard.press("Escape");
  await window.keyboard.type(" quick");
  await has("the formula and the text are kept", "$a + b + c$ quick stands here.");
  await openFormula();
  await window.keyboard.press("^");
  await undo();
  await window.keyboard.type("+d");
  await window.keyboard.press("Escape");
  await window.keyboard.type(" more");
  await has("what was typed after the undo is kept", "+ d$ more quick stands here.");
});

test("after an undo in a formula, a click outside takes the keyboard there", { skip }, async () => {
  const { window } = studio;
  await openFormula();
  await window.keyboard.type("+c");
  await has("the formula is typed in", "$a + b + c$");
  await undo();
  await has("the undo is made", "$a + b$");
  const at = await pointOf("plain paragraph", 0);
  await window.mouse.click(at.x, at.y);
  await window.waitForFunction(() => !window.folioStudio.math.open);
  await window.keyboard.type("very ");
  await has("the text is where the click was", "A very plain paragraph");
  assert.match(await text(), /\$a \+ b\$/u);
});

test("keys and a click outside pressed without a pause are all kept, in order", { skip }, async () => {
  const { window } = studio;
  await openFormula();
  const at = await pointOf("plain paragraph", 0);
  await window.keyboard.type("+c");
  await window.mouse.click(at.x, at.y);
  await window.keyboard.type("very ");
  await has("the text is where the click was", "A very plain paragraph");
  assert.match(await text(), /\$a \+ b \+ c\$ stands/u);
  // Escape, text and a click while the formula's edits are still written.
  await openFormula();
  const there = await pointOf("plain paragraph", 0);
  await window.keyboard.type("+d");
  await window.keyboard.press("Escape");
  await window.keyboard.type(" too");
  await window.mouse.click(there.x, there.y);
  await window.keyboard.type("quite ");
  await has("the second text is where the click was", "A very quite plain paragraph");
  assert.match(await text(), /\+ d\$ too stands/u);
});

test("keys pressed right after an undo that takes the formula away go into the text", { skip }, async () => {
  const { window } = studio;
  const at = await pointOf("plain paragraph", 0);
  await window.mouse.click(at.x, at.y);
  await window.evaluate(() => window.folioStudio.math.insertAtCaret());
  await window.waitForFunction(() => window.folioStudio.math.open);
  await undo();
  await window.keyboard.type("very ");
  await has("the keys are in the text", "A very plain paragraph");
});

test("text dragged over right after typing in a formula is selected, and typed over", { skip }, async () => {
  const { window } = studio;
  await openFormula();
  const from = await pointOf("plain", 0);
  const to = await pointOf("plain", 1);
  await window.keyboard.type("+c+d");
  await window.mouse.move(from.x, from.y);
  await window.mouse.down();
  await window.mouse.move((from.x + to.x) / 2, to.y);
  await window.mouse.move(to.x, to.y);
  await window.mouse.up();
  await window.keyboard.type("short");
  await has("the word is typed over", "A short paragraph of words.");
  await has("the formula has it all", "$a + b + c + d$ stands");
});

test("a double click selects the word, to type over and to make bold, and a drag on from it goes by words (#2118)", { skip }, async () => {
  const { window } = studio;
  const selected = async (what) => {
    await window.waitForFunction((w) => window.folioStudio.session.selectedText() === w, what, { timeout: 5_000 });
    assert.equal(await window.evaluate(() => getSelection().isCollapsed), true, "the browser selects nothing");
  };
  let at = await pointOf("plain");
  await window.mouse.dblclick(at.x, at.y);
  await window.keyboard.type("short");
  await has("the word is typed over", "A short paragraph of words.");
  at = await pointOf("paragraph");
  await window.mouse.dblclick(at.x, at.y);
  await selected("paragraph");
  await window.keyboard.press("ControlOrMeta+KeyB");
  await has("the word is bold", "A short *paragraph* of words.");
  await window.evaluate(() => window.folioStudio.session.settled());
  at = await pointOf("paragraph");
  const to = await pointOf("words");
  await window.mouse.click(at.x, at.y);
  await window.mouse.down({ clickCount: 2 });
  await window.mouse.move(at.x + 2, at.y + 1);
  await selected("paragraph");
  await window.mouse.move(to.x, to.y, { steps: 4 });
  await selected("paragraph* of words");
  await window.mouse.up();
  await has("nothing else is written", "A short *paragraph* of words.");
});

test("another formula opened at once leaves what was typed in the first", { skip }, async () => {
  const { window } = studio;
  await window.evaluate(async () => {
    const { session } = window.folioStudio;
    const at = session.text("main.fol").indexOf("words.");
    await session.edit("main.fol", "Second", [{ op: "editSource", range: { start: at, end: at + 5 }, text: "$x y$" }]);
    await session.settled();
  });
  await openFormula();
  const at = await pointOf("x y");
  await window.keyboard.type("+c+d");
  await window.mouse.dblclick(at.x, at.y);
  await has("the first formula has it all", "$a + b + c + d$");
  await window.waitForFunction(() => window.folioStudio.math.formulaText === "$x y$");
  await window.keyboard.press("End");
  await window.keyboard.type("+z");
  await has("the second takes the keys", "+ z$.");
});

test("a word typed over a selection that holds part of a formula writes nothing, and is said", { skip }, async () => {
  const { window } = studio;
  await window.evaluate(async () => {
    const { session } = window.folioStudio;
    const at = session.text("main.fol").indexOf("sum $a");
    await session.select("main.fol", at, at + 6);
    await session.settled();
  });
  const before = await text();
  await window.keyboard.type("simple");
  await window.evaluate(() => window.folioStudio.session.settled());
  assert.equal(await text(), before);
  assert.match((await studio.state()).status, /part of a formula/u);
});

test("an undo elsewhere leaves a LaTeX formula open", { skip }, async () => {
  const { window } = studio;
  await window.evaluate(async () => {
    const { session } = window.folioStudio;
    const at = session.text("main.fol").indexOf("$a + b$");
    await session.edit("main.fol", "LaTeX", [{ op: "editSource", range: { start: at, end: at + 7 }, text: "$:tex a + b$" }]);
    await session.settled();
    const end = new TextEncoder().encode(session.text("main.fol")).length;
    await session.edit("main.fol", "More", [{ op: "editSource", range: { start: end, end }, text: "\nThe end.\n" }]);
    await session.settled();
    await window.folioStudio.math.openElement("main.fol", at);
  });
  assert.equal(await open(), true);
  await window.evaluate(async () => {
    const { session, math } = window.folioStudio;
    await session.undo();
    await session.settled();
    await math.drained();
  });
  assert.doesNotMatch(await text(), /The end/u);
  assert.equal(await open(), true);
  await window.keyboard.press("Escape");
  await window.waitForFunction(() => !window.folioStudio.math.open);
});

test("an undo past a new formula's insertion closes it, and typing goes on in the text", { skip }, async () => {
  const { window, caretBefore, state } = studio;
  await caretBefore("plain paragraph");
  await window.evaluate(() => window.folioStudio.command("formula"));
  await window.waitForFunction(() => window.folioStudio.math.open);
  await window.keyboard.type("x");
  await has("the formula is typed in", "$x$");
  for (let i = 0; i < 6 && await open(); i++) {
    await undo();
    await window.evaluate(() => window.folioStudio.math.drained());
  }
  assert.equal(await open(), false, "the formula is gone");
  assert.equal((await state()).text, TEXT);
  await window.keyboard.type("very ");
  await has("the text goes where the formula was", "A very plain paragraph");
});

test("a formula left with nothing in it is taken off the page (#2027)", { skip }, async () => {
  const { window, caretBefore } = studio;
  const drained = () => window.evaluate(async () => {
    await window.folioStudio.math.drained();
    await window.folioStudio.session.settled();
  });
  const leave = {
    Escape: () => window.keyboard.press("Escape"),
    click: async () => {
      const at = await pointOf("words");
      await window.mouse.click(at.x, at.y);
    },
  };
  // Nothing typed; typed and undone; typed and deleted again.
  const undone = async () => {
    await window.keyboard.type("x");
    await has("the formula is typed in", "$x$");
    await undo();
    await drained();
  };
  const deleted = async () => {
    await window.keyboard.type("x");
    await has("the formula is typed in", "$x$");
    await window.keyboard.press("Backspace");
    await drained();
  };
  for (const [what, typed] of [["new", async () => {}], ["undone", undone], ["deleted", deleted]]) {
    for (const [by, go] of Object.entries(leave)) {
      await caretBefore("plain paragraph");
      await window.evaluate(() => window.folioStudio.command("formula"));
      await window.waitForFunction(() => window.folioStudio.math.open);
      await typed();
      assert.equal(await open(), true, `${what}, left by ${by}`);
      await go();
      await window.waitForFunction(() => !window.folioStudio.math.open);
      await drained();
      assert.equal(await text(), TEXT, `${what}, left by ${by}`);
      if (by === "Escape") {
        // Pressed at once, the text goes where the formula was.
        await window.keyboard.type("im");
        await has("the typing goes on", "A implain paragraph");
        await undo();
        await drained();
        assert.equal(await text(), TEXT);
      }
    }
  }
  // Another formula put on the page in its place, and one edited after it.
  await caretBefore("plain paragraph");
  for (let i = 0; i < 2; i++) {
    await window.evaluate(() => window.folioStudio.command("formula"));
    await window.waitForFunction(() => window.folioStudio.math.open);
    await drained();
  }
  assert.equal((await text()).split("$$").length, 2, "one empty formula");
  await window.keyboard.press("Escape");
  await drained();
  assert.equal(await text(), TEXT);
  // At a line's start, what follows stays the text it was.
  await window.evaluate(async () => {
    const { session } = window.folioStudio;
    const at = session.text("main.fol").indexOf("A plain");
    await session.edit("main.fol", "Edit", [{ op: "editSource", range: { start: at, end: at + 1 }, text: "$x$ = a" }]);
    await session.settled();
  });
  const at = await pointOf("$x$");
  await window.mouse.dblclick(at.x, at.y);
  await window.waitForFunction(() => window.folioStudio.math.open);
  await window.keyboard.press("End");
  await window.keyboard.press("Backspace");
  await drained();
  assert.ok((await text()).includes("$$ = a"));
  await window.keyboard.press("Escape");
  await has("no heading is made", "\n \\= a plain paragraph");
});

test("text typed after an undo on the page that changed a formula goes where the caret is seen", { skip }, async () => {
  const { window } = studio;
  await openFormula();
  await window.keyboard.type("+c");
  await has("the formula is typed in", "$a + b + c$");
  await window.keyboard.press("Escape");
  await undo();
  await has("the undo is made", "$a + b$");
  await window.keyboard.type("more");
  await has("the text follows the formula", "$a + b$more stands here.");
});

const bar = () => studio.window.getByRole("toolbar", { name: "Semantic toolbar" });
const key = (k) => bar().locator(`[data-key="${k}"]`);

/** Has the toolbar's tool `k`, the caret or selection's line in view. */
async function toolbarAt(from, length, k) {
  const { window } = studio;
  await studio.caretBefore(from);
  const start = bytes((await text()).split(from)[0]);
  await window.evaluate(async ([start, end]) => {
    const { session, panels } = window.folioStudio;
    await session.select("main.fol", start, end);
    await session.settled();
    await panels.settled();
    const line = document.getElementById("editor").selectionRect();
    const pages = document.getElementById("pages");
    pages.scrollTop += line.top - pages.getBoundingClientRect().top - 200;
  }, [start, start + length]);
  await key(k).waitFor();
}

/** Uses the tool by mouse or from the keyboard. */
async function use(k, by) {
  const { window } = studio;
  if (by === "mouse") {
    const box = await steadyBox(key(k));
    await window.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
    return;
  }
  await window.keyboard.press("Alt+F10");
  await window.waitForFunction(() => document.activeElement?.id === "semantic");
  await window.keyboard.press("Home");
  const at = () => window.evaluate(() => document.getElementById("semantic").shadowRoot.activeElement?.dataset.key ?? null);
  for (let i = 0; i < 40 && await at() !== k; i++) await window.keyboard.press("ArrowRight");
  assert.equal(await at(), k);
  await window.keyboard.press("Enter");
}

for (const by of ["mouse", "keyboard"]) {
  test(`after Insert… on the toolbar, typing replaces the placeholder (${by})`, { skip }, async () => {
    const { window } = studio;
    await toolbarAt("plain paragraph", 0, "insert");
    await use("insert", by);
    await window.waitForFunction(() => window.folioStudio.palette.open);
    await window.keyboard.type("question");
    if (by === "keyboard") await window.keyboard.press("Enter");
    else {
      const box = await steadyBox(window.locator("#palette .command").first());
      await window.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
    }
    await has("a question is inserted", "Question text.");
    await window.evaluate(() => window.folioStudio.session.settled());
    await onPage();
    await window.keyboard.type("How fast is she?");
    await studio.until("the placeholder is typed over", (s) =>
      s.text.includes("How fast is she?") && !s.text.includes("Question text."), 10_000);
  });

  test(`after Insert… is left with Escape, typing goes on (${by})`, { skip }, async () => {
    const { window } = studio;
    await toolbarAt("plain paragraph", 0, "insert");
    await use("insert", by);
    await window.waitForFunction(() => window.folioStudio.palette.open);
    await window.keyboard.press("Escape");
    await onPage();
    await window.keyboard.type("very ");
    await has("the text is typed", "A very plain paragraph");
  });

  test(`after a block kind, typing goes on in the block (${by})`, { skip }, async () => {
    await toolbarAt("plain paragraph", 0, "list");
    await use("list", by);
    await has("the paragraph is a list item", "- A plain paragraph");
    await onPage();
    await studio.window.keyboard.type("very ");
    await has("the text is typed", "- A very plain paragraph");
  });

  test(`after Strong on a selection, typing replaces it (${by})`, { skip }, async () => {
    await toolbarAt("plain paragraph", 5, "strong");
    await use("strong", by);
    await has("the word is strong", "A *plain* paragraph");
    await onPage();
    await studio.window.keyboard.type("simple");
    await has("the selection is typed over", "A *simple* paragraph");
  });

  test(`after a link, typing goes on (${by})`, { skip }, async () => {
    const { window } = studio;
    await toolbarAt("plain paragraph", 5, "link");
    await use("link", by);
    const input = window.locator("#ask input");
    await input.waitFor();
    await input.fill("https://example.org");
    await input.press("Enter");
    await has("the link is made", '#link("https://example.org")[plain]');
    await onPage();
    const before = await text();
    await window.keyboard.type("q");
    await studio.until("the text is typed", (s) => s.text !== before && s.text.includes("q"), 10_000);
  });

  test(`after a cross-reference left with Escape, typing goes on (${by})`, { skip }, async () => {
    const { window } = studio;
    await toolbarAt("plain paragraph", 0, "reference");
    await use("reference", by);
    await window.waitForFunction(() => document.querySelector("dialog[open]") !== null);
    await window.keyboard.press("Escape");
    await window.waitForFunction(() => document.querySelector("dialog[open]") === null);
    await onPage();
    await window.keyboard.type("very ");
    await has("the text is typed", "A very plain paragraph");
  });

  test(`Formula on the toolbar takes the keys, and Escape gives them back (${by})`, { skip }, async () => {
    const { window } = studio;
    await toolbarAt("plain paragraph", 0, "formula");
    await use("formula", by);
    await window.waitForFunction(() => window.folioStudio.math.open);
    await onPage();
    await window.keyboard.type("x");
    await window.keyboard.press("Escape");
    await window.keyboard.type(" is ");
    await has("the text follows the formula", "$x$ is ");
  });

  test(`after a question's marks are stepped, typing goes on in it (${by})`, { skip }, async () => {
    await toolbarAt("How far", 0, "spin-up");
    await use("spin-up", by);
    await has("the marks go up", "#question(marks: 3)");
    await onPage();
    await studio.window.keyboard.type("So ");
    await has("the text is typed", "So How far does she go?");
  });

  test(`Edit on a formula takes the keys, and Escape gives them back (${by})`, { skip }, async () => {
    const { window } = studio;
    await toolbarAt("a + b", 0, "edit");
    await use("edit", by);
    await window.waitForFunction(() => window.folioStudio.math.open);
    await onPage();
    await window.keyboard.press("End");
    await window.keyboard.type("+c");
    await window.keyboard.press("Escape");
    await window.keyboard.type(" now");
    await has("the text follows the formula", "$a + b + c$ now stands here.");
  });

  test(`after an image's alt text, the keyboard is on the page (${by})`, { skip }, async () => {
    const { window } = studio;
    await toolbarAt('image("assets/sledge.svg"', 0, "alt");
    await use("alt", by);
    const input = window.locator("#ask input");
    await input.waitFor();
    await input.fill("A red sledge");
    await input.press("Enter");
    await has("the alt text is written", 'alt: "A red sledge"');
    await onPage();
  });

  test(`after an image's width, the keyboard is on the page (${by})`, { skip }, async () => {
    const { window } = studio;
    await toolbarAt('image("assets/sledge.svg"', 0, "resize");
    await use("resize", by);
    const input = window.locator("#ask input");
    await input.waitFor();
    await input.fill("60%");
    await input.press("Enter");
    await has("the width is written", "width: 60%");
    await onPage();
  });
}

test("an edit that cannot be made is said, and the pages laid out again keep it said", { skip }, async () => {
  const { window, state } = studio;
  await studio.caretBefore("The first sum");
  // Backspace at the paragraph's start would join two blocks.
  await window.keyboard.press("Backspace");
  await studio.until("the refusal is said", (s) => s.status.startsWith("Nothing was deleted"), 10_000);
  await window.evaluate(() => window.folioStudio.session.invalidate());
  assert.match((await state()).status, /^Nothing was deleted/u);
  await window.keyboard.type("So ");
  await studio.until("an edit takes it away", (s) => s.text.includes("So The first sum") && s.laidOut
    && !s.status.startsWith("Nothing"), 10_000);
});

test("the keyboard stays in the toolbar where its buttons change with the selection", { skip }, async () => {
  const { window } = studio;
  await toolbarAt("plain paragraph", 0, "paragraph");
  await window.keyboard.press("Alt+F10");
  await window.waitForFunction(() => document.activeElement?.id === "semantic");
  await window.keyboard.press("Home");
  await window.waitForFunction(() => document.getElementById("semantic").shadowRoot.activeElement?.dataset.key === "paragraph");
  // A selection has no block kinds: the button that has the keyboard goes.
  const start = bytes((await text()).split("plain paragraph")[0]);
  await window.evaluate(([start]) => window.folioStudio.session.select("main.fol", start, start + 5), [start]);
  await key("paragraph").waitFor({ state: "detached" });
  await window.waitForFunction(() => document.getElementById("semantic").shadowRoot.activeElement?.dataset.key === "strong",
    null, { timeout: 5_000 });
});

test("Tab pressed at once after a formula in a list item nests the item, and the formula keeps its keys", { skip }, async () => {
  const { window } = studio;
  await window.evaluate(async () => {
    const { session } = window.folioStudio;
    const line = "The first sum $a + b$ stands here.";
    const at = session.text("main.fol").indexOf(line);
    await session.edit("main.fol", "Items", [{ op: "editSource", range: { start: at, end: at + line.length },
      text: "- One item.\n- The first sum $a + b$ stands here." }]);
    await session.settled();
  });
  await openFormula();
  await window.keyboard.type("+c+d");
  await window.keyboard.press("Escape");
  await window.keyboard.press("Tab");
  await window.keyboard.type(" now");
  await has("all of it is written, in order", "\n  - The first sum $a + b + c + d$ now stands here.");
});

test("a display formula opened at once after typing in another is the one opened", { skip }, async () => {
  const { window } = studio;
  await window.evaluate(async () => {
    const { session } = window.folioStudio;
    const line = "A plain paragraph of words.";
    const at = session.text("main.fol").indexOf(line);
    await session.edit("main.fol", "Display", [{ op: "editSource", range: { start: at, end: at + line.length },
      text: "So $p q$\n\n$ u v $" }]);
    await session.settled();
  });
  await openFormula();
  const at = await pointOf("u v");
  await window.keyboard.type("+c+d");
  await window.mouse.dblclick(at.x, at.y);
  await has("the first formula has it all", "$a + b + c + d$");
  await window.waitForFunction(() => window.folioStudio.math.formulaText === "$ u v $");
});

/** Three formulas on the line of the open one, which move as it is typed in; where the middle one stands. */
async function neighbours() {
  await studio.window.evaluate(async () => {
    const { session } = window.folioStudio;
    const at = session.text("main.fol").indexOf("stands here.");
    await session.edit("main.fol", "Three", [{ op: "editSource", range: { start: at, end: at + 12 }, text: "$p q$ $r s$ $t v$ stand here." }]);
    await session.settled();
  });
  await openFormula();
  return pointOf("r s");
}

/** Waits until the formula first open has all that was typed, and the one pressed is open. */
async function pressedOpens() {
  await has("the first formula has it all", "$a + b + c + d$");
  await studio.window.waitForFunction(() => window.folioStudio.math.formulaText === "$r s$", null, { timeout: 10_000 });
}

/** Holds the formula's edits back until `window.release()`: the pages stay as they are. */
const holdEdits = () => studio.window.evaluate(() => {
  const core = window.folioStudio.math.core;
  const edit = core.mathEdit;
  const held = new Promise((resolve) => { window.release = resolve; });
  core.mathEdit = async (...args) => {
    await held;
    return edit.apply(core, args);
  };
  window.unhold = () => { core.mathEdit = edit; };
});

test("a formula double clicked at once is the one pressed, though what is typed moves it", { skip }, async () => {
  const { window } = studio;
  const at = await neighbours();
  // What is typed is written once the formula is pressed, however fast the
  // core is: the pointer is over it as it stood.
  await holdEdits();
  try {
    await window.keyboard.type("+c+d");
    await window.mouse.dblclick(at.x, at.y);
    await window.evaluate(() => window.release());
    await pressedOpens();
  } finally {
    await window.evaluate(() => { window.release(); window.unhold(); });
  }
});

test("a formula is the one double clicked where the page moves between the two presses", { skip }, async () => {
  const { window } = studio;
  const at = await neighbours();
  await holdEdits();
  try {
    await window.keyboard.type("+c+d");
    await window.mouse.move(at.x, at.y);
    await window.mouse.down();
    await window.mouse.up();
    // The pages with all of it are drawn before the second press.
    await window.evaluate(async () => {
      window.release();
      await window.folioStudio.math.drained();
      await window.folioStudio.session.settled();
      for (let i = 0; i < 2; i++) await new Promise(requestAnimationFrame);
    });
    await window.mouse.down({ clickCount: 2 });
    await window.mouse.up({ clickCount: 2 });
    await pressedOpens();
  } finally {
    await window.evaluate(() => { window.release(); window.unhold(); });
  }
});

test("a formula double clicked while its page waits to be drawn anew is the one shown", { skip }, async () => {
  const { window } = studio;
  const at = await neighbours();
  await holdEdits();
  try {
    await window.keyboard.type("+c+d");
    await window.evaluate(({ x, y }) => {
      const { session, editor } = window.folioStudio;
      const stop = session.subscribe((change) => {
        // The first layout with something typed is here, its frame still to come.
        if (change.kind !== "layout") return;
        stop();
        const page = editor.shadowRoot.querySelector("folio-page");
        const send = (Kind, type) => page.dispatchEvent(new Kind(type, {
          clientX: x, clientY: y, pointerId: 1, bubbles: true, composed: true, cancelable: true,
        }));
        for (let i = 0; i < 2; i++) {
          send(PointerEvent, "pointerdown");
          send(PointerEvent, "pointerup");
        }
        send(MouseEvent, "dblclick");
      });
      window.release();
    }, at);
    await pressedOpens();
  } finally {
    await window.evaluate(() => { window.release(); window.unhold(); });
  }
});

test("a click on the plus of a formula whose handles are shown is a click, not a drag", { skip }, async () => {
  const { window } = studio;
  await window.evaluate(async () => {
    await window.folioStudio.session.select("main.fol", 2, 2);
    await window.folioStudio.session.settled();
  });
  const at = await pointOf("a + b");
  await window.mouse.move(at.x, at.y);
  await window.waitForFunction(() => window.folioStudio.editor.handles.marks(0).some((m) => m.handle === "block" && m.element === "math"));
  // A formula has a box for each piece a line may break at, whose grip
  // would stand on the piece before, or on the text before the formula.
  await window.mouse.click(at.x, at.y);
  await window.waitForFunction(() => window.folioStudio.session.focus?.offset > 2, null, { timeout: 5_000 });
});
