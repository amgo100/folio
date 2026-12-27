// `<folio-editor>` in Chromium, typing through EditContext into a core in a
// Web Worker (the stand-in core of `toy.mjs`): English from the keyboard,
// Polish by AltGr (Ctrl+Alt on Windows, so no shortcut) and by a dead key
// as the input method composes it, and Chinese by a pinyin composition,
// committed and cancelled; then undo, redo, End, Backspace and Enter. The
// input method's events are made through the DevTools protocol
// (`Input.imeSetComposition`, `Input.insertText`), as Playwright drives
// them. The page loads the package's TypeScript with its types stripped
// and @folio/viewer's and @folio/client's compiled modules, from a server
// on 127.0.0.1. Needs Playwright and its Chromium; without them the test
// is skipped.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { existsSync, readFileSync } from "node:fs";
import { createRequire, stripTypeScriptTypes } from "node:module";
import { join, normalize } from "node:path";

const require = createRequire(import.meta.url);
let chromium = null;
try {
  const playwright = require("playwright");
  if (existsSync(playwright.chromium.executablePath())) chromium = playwright.chromium;
} catch {
  // No Playwright: skipped.
}

const here = import.meta.dirname;
const roots = {
  editor: join(here, "../src"),
  test: here,
  viewer: join(here, "../../viewer/dist"),
  client: join(here, "../../client/dist"),
};
// Workers have no import maps: bare names are rewritten as files are served.
const bare = [
  ['"@folio/viewer/element"', '"/viewer/element.js"'],
  ['"@folio/viewer"', '"/viewer/index.js"'],
  ['"@folio/client"', '"/client/index.js"'],
];

const page = `<!doctype html>
<style>body { margin: 0 } folio-editor { width: 600px; --folio-editor-caret-color: #c00 }</style>
<folio-editor id="e"></folio-editor>
<button id="after">After</button>
<script type="module">
  import { EditorCoreClient } from "/editor/core.ts";
  import { defineFolioEditor } from "/editor/element.ts";
  defineFolioEditor();
  const worker = new Worker("/test/worker.mjs", { type: "module" });
  const channel = new MessageChannel();
  worker.postMessage({ type: "open", port: channel.port2 }, [channel.port2]);
  const el = document.getElementById("e");
  window.coreText = () => new Promise((resolve) => {
    const listener = (e) => { worker.removeEventListener("message", listener); resolve(e.data.text); };
    worker.addEventListener("message", listener);
    worker.postMessage({ type: "text" });
  });
  window.settled = async () => {
    await el.session.settled();
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    const text = el.session.text("main.fol");
    return {
      text, core: await window.coreText(), context: el.editContext ? el.editContext.text : null,
      focus: el.session.focus.offset, carets: el.shadowRoot.querySelectorAll(".caret").length,
      compositions: el.shadowRoot.querySelectorAll(".composition").length,
      undo: el.session.state("main.fol").undoLabel,
    };
  };
  // The host's overlay of page 1, as the page shows it.
  window.overlayShown = () => el.shadowRoot.querySelector("folio-page").overlay;
  window.setSquiggle = async () => {
    el.setOverlay(0, { marks: [{ kind: "misspelling", rect: { x: 10, y: 10, width: 30, height: 14 } }] });
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
  };
  window.ready = el.edit(new EditorCoreClient(channel.port1), "main.fol").then(() => el.usesEditContext);
</script>`;

function serveFiles() {
  return createServer((req, res) => {
    const url = new URL(req.url, "http://localhost");
    if (url.pathname === "/") {
      res.writeHead(200, { "content-type": "text/html" });
      res.end(page);
      return;
    }
    const [, root, ...rest] = url.pathname.split("/");
    const base = roots[root];
    const path = base && normalize(join(base, ...rest));
    if (!path || !path.startsWith(base) || !existsSync(path)) {
      res.writeHead(404);
      res.end();
      return;
    }
    let text = readFileSync(path, "utf8");
    if (path.endsWith(".ts")) text = stripTypeScriptTypes(text);
    for (const [from, to] of bare) text = text.replaceAll(`from ${from}`, `from ${to}`);
    res.writeHead(200, { "content-type": "text/javascript" });
    res.end(text);
  });
}

test("typing English, Polish and pinyin through EditContext reaches the core", { skip: !chromium }, async () => {
  const server = serveFiles();
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const browser = await chromium.launch();
  try {
    const tab = await browser.newPage();
    const errors = [];
    tab.on("pageerror", (e) => errors.push(e));
    tab.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
    await tab.goto(`http://127.0.0.1:${server.address().port}/`);
    assert.equal(await tab.evaluate(() => window.ready), true, "the editor takes input through EditContext");
    const cdp = await tab.context().newCDPSession(tab);
    const settled = () => tab.evaluate(() => window.settled());
    const check = async (expected) => {
      const s = await settled();
      assert.equal(s.core, expected);
      assert.equal(s.text, expected, "the session's text is the core's");
      assert.equal(s.context, expected, "the EditContext's text is the core's");
      return s;
    };

    // Click past the end of "Folio": the page is drawn 2 px a point, its
    // first line 10 pt down, 14 pt high.
    const box = await tab.locator("#e").boundingBox();
    await tab.mouse.click(box.x + 2 * 80, box.y + 2 * 17);
    let s = await settled();
    assert.equal(s.focus, 5);
    assert.equal(s.carets, 1);

    // English, with a character the core escapes.
    await tab.keyboard.type(" is *fast*");
    await check("Folio is \\*fast\\*\n\nSecond line\n");

    // Polish by AltGr. On Linux AltGr is a level-3 shift and its key
    // event carries "ą" with no Ctrl: typed through the keyboard's path.
    await tab.keyboard.type(" ");
    for (const type of ["keyDown", "keyUp"]) {
      await cdp.send("Input.dispatchKeyEvent", {
        type, key: "ą", code: "KeyA", windowsVirtualKeyCode: 65,
        ...(type === "keyDown" ? { text: "ą", unmodifiedText: "a" } : {}),
      });
    }
    await check("Folio is \\*fast\\* ą\n\nSecond line\n");
    // On Windows AltGr arrives as Ctrl+Alt, whose key event must not be
    // read as Ctrl+A (select all), and the text follows as input. Blink
    // inserts no text for Ctrl on Linux, so the key event is made in the
    // page and the text sent as the input method sends it.
    const prevented = await tab.evaluate(() => {
      const event = new KeyboardEvent("keydown", { key: "ę", code: "KeyE", ctrlKey: true, altKey: true,
        bubbles: true, cancelable: true });
      document.getElementById("e").dispatchEvent(event);
      return event.defaultPrevented;
    });
    assert.equal(prevented, false, "Ctrl+Alt+E is AltGr, no shortcut");
    await cdp.send("Input.insertText", { text: "ę" });
    await check("Folio is \\*fast\\* ąę\n\nSecond line\n");
    const altA = await tab.evaluate(() => {
      const event = new KeyboardEvent("keydown", { key: "ą", code: "KeyA", ctrlKey: true, altKey: true,
        bubbles: true, cancelable: true });
      document.getElementById("e").dispatchEvent(event);
      return event.defaultPrevented;
    });
    assert.equal(altA, false, "Ctrl+Alt+A is AltGr, not select all");
    await cdp.send("Input.insertText", { text: "ą" });
    await check("Folio is \\*fast\\* ąęą\n\nSecond line\n");

    // Polish by a dead key: the acute accent composes, then "o" commits "ó".
    await cdp.send("Input.imeSetComposition", { text: "´", selectionStart: 1, selectionEnd: 1 });
    s = await settled();
    assert.equal(s.core, "Folio is \\*fast\\* ąęą´\n\nSecond line\n", "the dead key's accent is provisional");
    await cdp.send("Input.insertText", { text: "ó" });
    await check("Folio is \\*fast\\* ąęąó\n\nSecond line\n");

    // Chinese by pinyin.
    await tab.keyboard.type(" ");
    for (const t of ["n", "ni", "nih", "niha", "nihao"]) {
      await cdp.send("Input.imeSetComposition", { text: t, selectionStart: t.length, selectionEnd: t.length });
    }
    s = await settled();
    assert.equal(s.core, "Folio is \\*fast\\* ąęąó nihao\n\nSecond line\n");
    assert.equal(s.compositions, 1, "the provisional text is underlined");
    await cdp.send("Input.insertText", { text: "你好" });
    s = await check("Folio is \\*fast\\* ąęąó 你好\n\nSecond line\n");
    assert.equal(s.compositions, 0);

    // A composition cancelled leaves nothing.
    await cdp.send("Input.imeSetComposition", { text: "zh", selectionStart: 2, selectionEnd: 2 });
    await cdp.send("Input.imeSetComposition", { text: "", selectionStart: 0, selectionEnd: 0 });
    s = await check("Folio is \\*fast\\* ąęąó 你好\n\nSecond line\n");

    // Undo takes the whole composition back; redo makes it again.
    await tab.keyboard.press("Control+z");
    await check("Folio is \\*fast\\* ąęąó \n\nSecond line\n");
    await tab.keyboard.press("Control+y");
    await check("Folio is \\*fast\\* ąęąó 你好\n\nSecond line\n");

    // End, Backspace and Enter, then typing in the new paragraph.
    await tab.keyboard.press("End");
    await tab.keyboard.press("Backspace");
    await check("Folio is \\*fast\\* ąęąó 你\n\nSecond line\n");
    await tab.keyboard.press("Enter");
    await tab.keyboard.type("New");
    await check("Folio is \\*fast\\* ąęąó 你\n\nNew\n\nSecond line\n");
    await tab.keyboard.press("ArrowDown");
    await tab.keyboard.press("Home");
    await tab.keyboard.press("Shift+End");
    await tab.keyboard.type("Last");
    s = await check("Folio is \\*fast\\* ąęąó 你\n\nNew\n\nLast\n");
    assert.equal(s.undo, "Type");

    // A host's overlay is drawn over the page it was set for, and taken
    // away once the page shows another layout.
    await tab.evaluate(() => window.setSquiggle());
    assert.deepEqual(await tab.evaluate(() => window.overlayShown()?.marks.map((m) => m.kind)), ["misspelling"]);
    await tab.keyboard.type("s");
    await check("Folio is \\*fast\\* ąęąó 你\n\nNew\n\nLasts\n");
    assert.equal(await tab.evaluate(() => window.overlayShown()), null, "an edit's layout takes the overlay away");

    // In a list item Tab nests the item; Escape, then Tab, leaves the
    // editor, so the keyboard is never trapped in it.
    await tab.keyboard.press("Enter");
    await tab.keyboard.type("- item");
    await check("Folio is \\*fast\\* ąęąó 你\n\nNew\n\nLasts\n\n- item\n");
    await tab.keyboard.press("Escape");
    await tab.keyboard.press("Tab");
    assert.equal(await tab.evaluate(() => document.activeElement?.id), "after");
    // And backwards, Shift's own key event before the Tab's.
    await tab.locator("#e").focus();
    await tab.keyboard.press("Escape");
    await tab.keyboard.press("Shift+Tab");
    assert.notEqual(await tab.evaluate(() => document.activeElement?.id), "e");
    await check("Folio is \\*fast\\* ąęąó 你\n\nNew\n\nLasts\n\n- item\n");
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
    server.close();
  }
});

test("a double click selects the word, and the browser selects nothing (#2118)", { skip: !chromium }, async () => {
  const server = serveFiles();
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const browser = await chromium.launch();
  try {
    const tab = await browser.newPage();
    await tab.goto(`http://127.0.0.1:${server.address().port}/`);
    // Text around the editor, which a selection of the browser's would take in.
    await tab.evaluate(async () => {
      await window.ready;
      document.getElementById("e").before("Before");
      document.getElementById("e").after("After");
    });
    await tab.evaluate(() => window.settled());
    const box = await tab.locator("#e").boundingBox();
    // The page is drawn 2 px a point: a column of the second line, "Second line".
    const at = (column) => [box.x + 2 * (10 + 6 * column), box.y + 2 * 31];
    const state = () => tab.evaluate(async () => {
      const { core } = await window.settled();
      const native = getSelection();
      return { core, selected: document.getElementById("e").session.selectedText(),
        native: native.isCollapsed ? "" : native.toString() || native.type, focused: document.activeElement?.id };
    });
    await tab.mouse.dblclick(...at(2.5));
    assert.deepEqual(await state(), { core: "Folio\n\nSecond line\n", selected: "Second", native: "", focused: "e" });
    // The hand moves a little before the button is let go, then on to the next word.
    await tab.mouse.move(...at(8.5));
    await tab.mouse.click(...at(8.5));
    await tab.mouse.down({ clickCount: 2 });
    await tab.mouse.move(at(8.5)[0] + 2, at(8.5)[1] + 1);
    assert.equal((await state()).selected, "line");
    await tab.mouse.move(...at(3), { steps: 3 });
    assert.equal((await state()).selected, "Second line");
    await tab.mouse.move(...at(9), { steps: 3 });
    await tab.mouse.up();
    assert.equal((await state()).selected, "line");
    await tab.keyboard.type("word");
    assert.equal((await state()).core, "Folio\n\nSecond word\n");
    // A third press keeps the word; a click alone places the caret.
    await tab.mouse.click(...at(2.5), { clickCount: 3 });
    assert.equal((await state()).selected, "Second");
    assert.equal((await state()).native, "");
    await tab.mouse.click(...at(9));
    assert.equal((await state()).selected, "");
    await tab.mouse.down();
    await tab.mouse.move(...at(11), { steps: 3 });
    await tab.mouse.up();
    assert.equal((await state()).selected, "rd", "a plain drag selects by letters");
  } finally {
    await browser.close();
    server.close();
  }
});

test("a layout leaves the caret's line where it stands in a window that scrolls as a whole (#2103)", { skip: !chromium }, async () => {
  const server = serveFiles();
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const browser = await chromium.launch();
  try {
    const tab = await browser.newPage({ viewport: { width: 700, height: 200 } });
    await tab.goto(`http://127.0.0.1:${server.address().port}/`);
    await tab.evaluate(() => window.ready);
    // At the end of the second line, 24 pt down the page.
    const box = await tab.locator("#e").boundingBox();
    await tab.mouse.click(box.x + 2 * 100, box.y + 2 * 31);
    const line = () => tab.evaluate(async () => {
      await window.settled();
      return document.getElementById("e").shadowRoot.querySelector(".caret").getBoundingClientRect().top;
    });
    const scrolled = () => tab.evaluate(() => document.scrollingElement.scrollTop);
    const scrollTo = (top) => tab.evaluate((to) => { document.scrollingElement.scrollTop = to; }, top);
    // Text above the caret's line, and a letter at the caret before the
    // pages are drawn again.
    const above = (text, letter) => tab.evaluate(async ([text, letter]) => {
      const { session } = document.getElementById("e");
      await session.edit("main.fol", "Above", [{ op: "editSource", range: { start: 0, end: 0 }, text }]);
      if (letter) await session.insertText(letter);
    }, [text, letter]);
    const step = 2 * 14;
    const stood = await line();
    await above("One\n\nTwo\n\n", "");
    assert.ok(Math.abs(await line() - stood) < 1, `the line stays at ${stood}: ${await line()}`);
    assert.equal(await scrolled(), 2 * step);
    await above("Three\n\n", "s");
    assert.ok(Math.abs(await line() - stood) < 1, `the line stays at ${stood}: ${await line()}`);
    assert.equal(await scrolled(), 3 * step);
    // Pages that come between the two presses of a double click leave the
    // line pressed under the pointer.
    const at = [box.x + 2 * 100, await line() + 6];
    const pressed = () => tab.evaluate(async () => {
      await window.settled();
      const { session } = document.getElementById("e");
      const { text, focus } = { text: session.text("main.fol"), focus: session.focus };
      return text.slice(text.lastIndexOf("\n", focus.offset - 1) + 1).split("\n")[0];
    });
    await tab.mouse.click(...at);
    const first = await pressed();
    await above("Half\n\n", "");
    await line();
    await tab.mouse.click(...at);
    assert.equal(await pressed(), first);
    // A caret the host put elsewhere (on the line above) before new pages
    // are drawn is no line to hold: the host scrolls by the new pages, as
    // Studio's keyboard test does before its double click.
    const left = await tab.evaluate(async () => {
      const { session } = document.getElementById("e");
      const top = document.scrollingElement.scrollTop;
      await session.edit("main.fol", "Above", [{ op: "editSource", range: { start: 0, end: 0 }, text: "Zero\n\n" }]);
      await session.settled();
      const line = session.text("main.fol").lastIndexOf("\n\n", session.focus.offset - 1);
      await session.select("main.fol", line, line);
      await window.settled();
      return document.scrollingElement.scrollTop - top;
    });
    assert.equal(left, 0);
    // The pages do not move for a line that is out of view.
    await scrollTo(500);
    assert.ok(await line() < 0);
    await above("Four\n\n", "");
    await line();
    assert.equal(await scrolled(), 500);
  } finally {
    await browser.close();
    server.close();
  }
});
