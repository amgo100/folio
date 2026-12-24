// The panels' web components in Chromium on the stand-in core
// (`toy.mjs`): the variant switcher, diagnostics, inspector, style panel,
// insert menu and step strip drawing their models and making their edits,
// and the source pane (CodeMirror) kept in step with the session both
// ways, with completion from the core. The page loads the packages'
// TypeScript with its types stripped, CodeMirror from node_modules and
// @folio/viewer's and @folio/client's compiled modules, from a server on
// 127.0.0.1. Needs Playwright and its Chromium; without them the test is
// skipped.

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
  panels: join(here, ".."),
  editor: join(here, "../../editor"),
  viewer: join(here, "../../viewer/dist"),
  client: join(here, "../../client/dist"),
  nm: join(here, "../../../node_modules"),
};

const cm = (name, file = "dist/index.js") => [name, `/nm/${name}/${file}`];
const imports = Object.fromEntries([
  ["@folio/editor", "/editor/src/index.ts"],
  ["@folio/client", "/client/index.js"],
  ["@folio/viewer", "/viewer/index.js"],
  ["@folio/viewer/element", "/viewer/element.js"],
  ...["state", "view", "language", "autocomplete", "lint", "streamparser"].map((p) => cm(`@codemirror/${p}`)),
  ...["common", "highlight", "lr"].map((p) => cm(`@lezer/${p}`)),
  cm("style-mod", "src/style-mod.js"),
  cm("w3c-keyname", "index.js"),
  cm("crelt", "index.js"),
  cm("@marijn/find-cluster-break", "src/index.js"),
]);

const MAIN = "#question(marks: 3)[\n#part[Find the force.]\n]\n\nA TODO here.\n";
const LABELS = "= Intro <intro>\n\nSee @intro and MARK.\n";

const page = `<!doctype html>
<script type="importmap">${JSON.stringify({ imports })}</script>
<style>body { margin: 0; font: 14px sans-serif; --folio-panel-accent: #c00 } folio-source-pane { height: 200px }</style>
<folio-build-switcher id="builds"></folio-build-switcher>
<folio-diagnostics id="diagnostics"></folio-diagnostics>
<folio-inspector id="inspector"></folio-inspector>
<folio-style-panel id="styles"></folio-style-panel>
<folio-insert-menu id="insert"></folio-insert-menu>
<folio-step-strip id="steps"></folio-step-strip>
<folio-source-pane id="source"></folio-source-pane>
<script type="module">
  import { EditorSession } from "@folio/editor";
  import { Panels } from "/panels/src/index.ts";
  import { definePanels } from "/panels/src/element.ts";
  import { toyPanels } from "/panels/test/toy.mjs";
  definePanels();
  const { editing, panels: core } = toyPanels({ "main.fol": ${JSON.stringify(MAIN)}, "main.fsty": "question { space-before: 6pt; }\\n", "crlf.fol": "First\\r\\nSecond\\r\\n", "labels.fol": ${JSON.stringify(LABELS)} });
  // A form as API 0.2.11 gives it: a question's marks as a spinner.
  core.inspectorForm = async (build, path, byte, end) => {
    const found = await core.inspect(build, path, byte, end);
    if (!found) return null;
    const fields = found.fields.filter((f) => f.type !== "universal").map((f) => ({
      ...f, label: f.name === "marks" ? "Marks" : f.name, help: f.name === "marks" ? "Whole marks." : null,
      widget: f.name === "marks" ? { kind: "number", spinner: true, min: 0, max: null, step: 1 } : { kind: "source" },
    }));
    return { fields, handles: [], grid: null };
  };
  // Definitions, renames and Edit source as API 0.2.13 gives them, read
  // from the text: a label's references are defined where \`<label>\` is.
  const enc = new TextEncoder();
  const len = (t) => enc.encode(t).length;
  const labelAt = (text, byte) => {
    const i = new TextDecoder().decode(enc.encode(text).slice(0, byte)).length;
    let a = i, b = i;
    while (a > 0 && /[\\w:-]/.test(text[a - 1])) a--;
    while (b < text.length && /[\\w:-]/.test(text[b])) b++;
    return a < b && /[@<]/.test(text[a - 1] ?? "") ? text.slice(a, b) : null;
  };
  core.definition = (path, byte) => {
    const text = editing.files.get(path);
    const label = labelAt(text, byte);
    if (label === null) return [];
    const i = text.indexOf("<" + label + ">");
    return i < 0 ? [] : [{ kind: "source", path, range: { start: len(text.slice(0, i + 1)), end: len(text.slice(0, i + 1 + label.length)) } }];
  };
  core.rename = (path, byte, to) => {
    const text = editing.files.get(path);
    const from = labelAt(text, byte);
    if (from === null) throw new Error("there is no label here to rename");
    if (!/^[\\w:-]+$/.test(to)) throw new Error(to + " is not a label");
    const edits = [];
    for (const m of text.matchAll(new RegExp("[@<]" + from + "(?![\\w:-])", "g"))) {
      const start = len(text.slice(0, m.index + 1));
      edits.push({ range: { start, end: start + len(from) }, text: to });
    }
    return { from, to, files: [{ path, edits }] };
  };
  core.sourceAt = (build, page, x, y) => {
    const text = editing.files.get("labels.fol");
    const i = text.indexOf("MARK");
    const place = { path: "labels.fol", range: { start: len(text.slice(0, i)), end: len(text.slice(0, i + 4)) } };
    return page === 0 ? { class: "generated", node: place, call: null, definition: null, jump: place } : null;
  };
  const session = new EditorSession(editing);
  window.errors = [];
  session.onError = (e) => window.errors.push(String(e));
  const panels = new Panels(session, core, { variant: "paper" }, { checkDelay: 0, caretDelay: 0 });
  panels.subscribe((e) => {
    if (e.kind === "error") window.errors.push(String(e.error));
    if (e.kind === "reveal" && e.path !== $("source").path) {
      // As a host does: the file opened in the pane, then shown.
      void $("source").open(e.path).then(() => panels.emit(e));
    }
  });
  window.session = session;
  window.panels = panels;
  const $ = (id) => document.getElementById(id);
  $("builds").model = panels.builds;
  $("diagnostics").model = panels.diagnostics;
  $("inspector").model = panels.inspector;
  $("styles").model = panels.styles;
  $("insert").model = panels.insert;
  $("steps").model = panels.steps;
  window.settled = async () => {
    await session.settled();
    await panels.settled();
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    const shadow = (id) => $(id).shadowRoot;
    return {
      text: session.text("main.fol"),
      core: editing.files.get("main.fol"),
      pane: $("source").editor?.state.sliceDoc() ?? null,
      paneSelection: (() => { const s = $("source").editor?.state.selection.main; return s ? [s.from, s.to] : null; })(),
      diagnostics: [...shadow("diagnostics").querySelectorAll("[part=diagnostic]")].map((b) => b.textContent),
      crumbs: [...shadow("inspector").querySelectorAll("nav button")].map((b) => b.textContent),
      properties: [...shadow("styles").querySelectorAll("[part=property]")].map((p) => p.textContent),
      items: [...shadow("insert").querySelectorAll("[part=item]")].map((b) => b.dataset.name),
      variant: shadow("builds").querySelector("[part=variant]").value,
      errors: window.errors,
    };
  };
  window.ready = (async () => {
    await session.open("main.fol");
    await panels.refreshAll();
    $("source").panels = panels;
    await $("source").open("main.fol");
    return true;
  })();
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
    res.writeHead(200, { "content-type": "text/javascript" });
    res.end(text);
  });
}

const offset = (text, needle) => new TextEncoder().encode(text.slice(0, text.indexOf(needle))).length;

test("the panels draw their models, make their edits, and the source pane edits with the session", { skip: !chromium }, async () => {
  const server = serveFiles();
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const browser = await chromium.launch();
  try {
    const tab = await browser.newPage();
    const errors = [];
    tab.on("pageerror", (e) => errors.push(e));
    tab.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
    await tab.goto(`http://127.0.0.1:${server.address().port}/`);
    assert.equal(await tab.evaluate(() => window.ready), true);
    const settled = () => tab.evaluate(() => window.settled());
    let s = await settled();
    assert.equal(s.pane, MAIN, "the pane shows the buffer");
    assert.deepEqual(s.diagnostics.length, 1);
    assert.deepEqual(s.items, ["question", "part", "slide", "link", "strong"]);

    // The caret in the part: the breadcrumb and the style follow.
    await tab.evaluate((at) => window.session.select("main.fol", at, at), offset(MAIN, "Find"));
    s = await settled();
    assert.deepEqual(s.crumbs, ["question", "part"]);
    assert.equal(s.properties.length, 1);
    assert.match(s.properties[0], /space-before6pt/);

    // The breadcrumb's question, then its marks set in the inspector.
    await tab.locator("#inspector nav button", { hasText: "question" }).click();
    s = await settled();
    const marks = tab.locator("#inspector #field-marks");
    assert.equal(await marks.inputValue(), "3");
    await marks.fill("7");
    await marks.press("Enter");
    s = await settled();
    assert.ok(s.core.startsWith("#question(marks: 7)["), s.core);
    assert.equal(s.text, s.core);
    assert.equal(s.pane, s.core, "the pane took the inspector's edit");
    // The spinner's buttons step the marks, labelled and explained.
    assert.equal(await tab.locator("#inspector label[for=field-marks]").textContent(), "Marks");
    assert.equal(await tab.locator("#inspector .help").textContent(), "Whole marks.");
    await tab.locator("#inspector button[aria-label='Increase Marks']").click();
    s = await settled();
    assert.ok(s.core.startsWith("#question(marks: 8)["), s.core);
    await tab.locator("#inspector button[aria-label='Decrease Marks']").click();
    s = await settled();
    assert.ok(s.core.startsWith("#question(marks: 7)["), s.core);

    // A number typed, then stepped before the panel has read it back.
    await marks.fill("16");
    await tab.locator("#inspector button[aria-label='Increase Marks']").click();
    s = await settled();
    assert.ok(s.core.startsWith("#question(marks: 17)["), s.core);
    await marks.fill("7");
    await marks.press("Enter");
    s = await settled();
    assert.ok(s.core.startsWith("#question(marks: 7)["), s.core);

    // The panel drawn again while a number is typed: half of it is not
    // written, and the whole is once the field is left.
    await marks.focus();
    await marks.fill("1");
    await tab.evaluate(() => document.getElementById("inspector").draw());
    s = await settled();
    assert.equal(await marks.inputValue(), "1");
    assert.ok(s.core.startsWith("#question(marks: 7)["), s.core);
    await marks.fill("12");
    await tab.evaluate(() => document.getElementById("inspector").draw());
    // The window left, which fires the field's blur alone, leaves the field as it is.
    await marks.evaluate((field) => field.dispatchEvent(new FocusEvent("blur")));
    s = await settled();
    assert.ok(s.core.startsWith("#question(marks: 7)["), s.core);
    await marks.blur();
    s = await settled();
    assert.ok(s.core.startsWith("#question(marks: 12)["), s.core);
    await marks.fill("7");
    await marks.press("Enter");
    s = await settled();
    assert.ok(s.core.startsWith("#question(marks: 7)["), s.core);

    // Typed right after a step, before it is read back: what is typed stays.
    await marks.press("ArrowUp");
    await marks.fill("25");
    s = await settled();
    assert.ok(s.core.startsWith("#question(marks: 8)["), s.core);
    assert.equal(await marks.inputValue(), "25");
    // Written, then stepped before it is read back.
    await marks.press("Enter");
    await marks.press("ArrowUp");
    s = await settled();
    assert.ok(s.core.startsWith("#question(marks: 26)["), s.core);

    // A number typed, then stepped by a key: stepped from what was typed, once.
    await marks.fill("9");
    await marks.press("ArrowUp");
    await settled();
    await marks.blur();
    s = await settled();
    assert.ok(s.core.startsWith("#question(marks: 10)["), s.core);
    await marks.fill("7");
    await marks.press("Enter");
    s = await settled();

    // Typing in the source pane reaches the session and the core.
    await tab.locator("#source .cm-content").click();
    await tab.keyboard.press("Control+End");
    await tab.keyboard.type("Typed in the pane.");
    s = await settled();
    assert.ok(s.core.endsWith("A TODO here.\nTyped in the pane."), s.core);
    assert.equal(s.text, s.core);
    assert.equal(s.pane, s.core);

    // Completion from the core, accepted with Enter.
    await tab.keyboard.type(" #qu");
    await tab.locator("#source .cm-tooltip-autocomplete").waitFor();
    // CodeMirror takes no key for the list in the first 75 ms it is open
    // (`interactionDelay`), so that a key meant for the text does not accept
    // a completion: an Enter sooner than that is a line break.
    await tab.waitForTimeout(150);
    await tab.keyboard.press("Enter");
    s = await settled();
    assert.ok(s.core.endsWith("Typed in the pane. #question"), s.core);
    assert.equal(s.pane, s.core);

    // An edit made elsewhere comes into the pane, and undo of the pane's own.
    await tab.evaluate(() => window.session.edit("main.fol", "Elsewhere", [{ op: "editSource", range: { start: 0, end: 0 }, text: "= Title\n\n" }]));
    s = await settled();
    assert.ok(s.pane.startsWith("= Title\n\n#question(marks: 7)["));
    assert.equal(s.pane, s.core);

    // The insert menu: filtered as typed, Enter inserts the first.
    await tab.evaluate((at) => window.session.select("main.fol", at, at), offset("= Title\n\n", "") + 0);
    const search = tab.locator("#insert input[type=search]");
    await search.fill("str");
    s = await settled();
    assert.deepEqual(s.items, ["strong"]);
    await search.press("Enter");
    s = await settled();
    assert.ok(s.core.startsWith("#strong[]= Title"), s.core);
    assert.equal(s.pane, s.core);

    // A click on a diagnostic selects it in the pane too.
    await tab.locator("#diagnostics [part=diagnostic]").first().click();
    s = await settled();
    const todo = s.core.indexOf("TODO");
    assert.deepEqual(s.paneSelection, [todo, todo + 4]);

    // Another variant from the switcher: its diagnostics.
    await tab.locator("#builds select[part=variant]").selectOption("scheme");
    s = await settled();
    assert.equal(s.variant, "scheme");
    assert.ok(s.diagnostics.some((d) => d.includes("the scheme fails")), s.diagnostics.join("|"));

    // A file with Windows line breaks: typed where the caret is.
    await tab.evaluate(() => document.getElementById("source").open("crlf.fol"));
    await tab.locator("#source .cm-line", { hasText: "Second" }).click();
    await tab.keyboard.press("Home");
    await tab.keyboard.type("The ");
    s = await settled();
    const crlf = await tab.evaluate(() => [window.session.text("crlf.fol"), document.getElementById("source").editor.state.sliceDoc()]);
    assert.deepEqual(crlf, ["First\r\nThe Second\r\n", "First\r\nThe Second\r\n"]);

    assert.deepEqual(s.errors, []);
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
    server.close();
  }
});

test("the source pane shares the session's undo, caret, definitions, renames and Edit source", { skip: !chromium }, async () => {
  const server = serveFiles();
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const browser = await chromium.launch();
  try {
    const tab = await browser.newPage();
    const errors = [];
    tab.on("pageerror", (e) => errors.push(e));
    tab.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
    await tab.goto(`http://127.0.0.1:${server.address().port}/`);
    assert.equal(await tab.evaluate(() => window.ready), true);
    const settled = () => tab.evaluate(() => window.settled());
    const state = () => tab.evaluate(async () => {
      await window.settled();
      const pane = document.getElementById("source");
      const sel = pane.editor.state.selection.main;
      return {
        path: pane.path,
        pane: pane.editor.state.sliceDoc(),
        core: window.session.text(pane.path),
        selection: [sel.anchor, sel.head],
        focus: window.session.focus,
        anchor: window.session.anchor,
      };
    });

    // One history: typed in the pane, then an edit on the pages (a panel's),
    // undone from the pane last first.
    await tab.locator("#source .cm-content").click();
    await tab.keyboard.press("Control+End");
    await tab.keyboard.type("Typed.");
    await settled();
    await tab.evaluate(() => window.session.edit("main.fol", "Elsewhere",
      [{ op: "editSource", range: { start: 0, end: 0 }, text: "= Title\n\n" }]));
    let s = await state();
    assert.ok(s.pane.startsWith("= Title\n\n") && s.pane.endsWith("Typed."), s.pane);
    await tab.locator("#source .cm-content").click();
    await tab.keyboard.press("Control+z");
    s = await state();
    assert.equal(s.pane, MAIN + "Typed.", "the last step, made on the pages, undone first");
    assert.equal(s.core, s.pane);
    await tab.keyboard.press("Control+z");
    s = await state();
    assert.equal(s.pane, MAIN, "then the typing");
    await tab.keyboard.press("Control+y");
    s = await state();
    assert.equal(s.pane, MAIN + "Typed.", "redone");
    await tab.keyboard.press("Control+z");
    await tab.keyboard.press("Control+Shift+KeyZ");
    s = await state();
    assert.equal(s.pane, MAIN + "Typed.", "redone with Shift");

    // The caret: one put on the pages shows in the pane, and one put in the
    // pane is the session's.
    await tab.locator("#builds").click();
    await tab.evaluate((at) => window.session.select("main.fol", at, at + 4), offset(MAIN, "Find"));
    s = await state();
    assert.deepEqual(s.selection, [MAIN.indexOf("Find"), MAIN.indexOf("Find") + 4]);
    await tab.locator("#source .cm-line", { hasText: "A TODO here." }).click();
    await tab.keyboard.press("Home");
    s = await state();
    assert.deepEqual(s.focus, { path: "main.fol", offset: offset(MAIN, "A TODO") });
    assert.deepEqual(s.anchor, s.focus);

    // Go-to-definition with F12.
    await tab.evaluate(() => document.getElementById("source").open("labels.fol"));
    await tab.locator("#source .cm-line", { hasText: "See" }).click();
    await tab.keyboard.press("Home");
    for (let i = 0; i < "See @in".length; i++) await tab.keyboard.press("ArrowRight");
    await tab.keyboard.press("F12");
    s = await state();
    const intro = LABELS.indexOf("intro");
    assert.deepEqual(s.selection, [intro, intro + 5]);

    // Rename with F2: the label and its reference, one undo step.
    await tab.keyboard.press("F2");
    const box = tab.locator("#source .folio-rename input");
    assert.equal(await box.inputValue(), "intro");
    await box.fill("taken>");
    await box.press("Enter");
    s = await state();
    assert.equal(s.pane, LABELS, "a refused name changes nothing");
    assert.match(await tab.locator("#source .folio-rename-error").textContent(), /is not a label/);
    await box.fill("opening");
    await box.press("Enter");
    s = await state();
    assert.equal(s.pane, "= Intro <opening>\n\nSee @opening and MARK.\n");
    assert.equal(s.core, s.pane);
    assert.equal(await tab.locator("#source .folio-rename").count(), 0, "the box closed");
    await tab.keyboard.press("Control+z");
    s = await state();
    assert.equal(s.pane, LABELS, "the rename undone in one step");

    // Edit source from a point on the pages opens the pane at what made it.
    await tab.evaluate(() => document.getElementById("source").open("main.fol"));
    const found = await tab.evaluate(() => window.panels.editSource(0, 10, 10));
    assert.equal(found.class, "generated");
    s = await state();
    assert.equal(s.path, "labels.fol");
    assert.deepEqual(s.selection, [LABELS.indexOf("MARK"), LABELS.indexOf("MARK") + 4]);
    assert.equal(await tab.evaluate(() => window.panels.editSource(3, 10, 10)), null);

    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
    server.close();
  }
});

test("a control pressed while its panel is drawn again still has its click (#1880)", { skip: !chromium }, async () => {
  const server = serveFiles();
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const browser = await chromium.launch();
  try {
    const tab = await browser.newPage();
    await tab.goto(`http://127.0.0.1:${server.address().port}/`);
    assert.equal(await tab.evaluate(() => window.ready), true);
    const select = (text) => tab.evaluate(async (at) => {
      await window.session.select("main.fol", at, at);
      return window.settled();
    }, offset(MAIN, text));
    const marks = async () => /marks: (\d+)/.exec((await tab.evaluate(() => window.settled())).core)[1];
    await select("question(");
    const more = tab.locator("#inspector button[aria-label='Increase Marks']");
    // The inspector's model changes, and two frames pass; whether the
    // button that was there is still the one shown.
    const redraw = () => tab.evaluate(async () => {
      const button = () => document.getElementById("inspector").shadowRoot.querySelector("[aria-label='Increase Marks']");
      const was = button();
      window.panels.inspector.changed();
      await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
      return button() === was;
    });
    const press = async () => {
      const box = await more.boundingBox();
      await tab.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
      await tab.mouse.down();
    };
    assert.equal(await redraw(), false, "nothing pressed: drawn again at once");

    // A selection in a field not typed in stands, too (#2028).
    const field = tab.locator("#inspector #field-marks");
    const shown = await field.inputValue();
    await field.selectText();
    assert.equal(await redraw(), false);
    assert.deepEqual(await field.evaluate((f) => [f.getRootNode().activeElement === f, f.selectionStart, f.selectionEnd]),
      [true, 0, shown.length]);

    await press();
    assert.equal(await redraw(), true, "pressed: the button stays");
    await tab.mouse.up();
    assert.equal(await marks(), "4", "the click steps the marks");
    assert.equal(await tab.locator("#inspector #field-marks").inputValue(), "4", "the redraw put off is made");
    assert.equal(await redraw(), false);

    // Released outside the panel, and outside the window: no click, and
    // the panel draws again.
    for (const [x, y] of [[2, 700], [-20, -20]]) {
      await press();
      assert.equal(await redraw(), true);
      await tab.mouse.move(x, y);
      await tab.mouse.up();
      assert.equal(await marks(), "4");
      assert.equal(await redraw(), false, `released at ${x}, ${y}`);
    }

    // Cancelled, as by a scroll or another window.
    for (const type of ["pointercancel", "blur"]) {
      await press();
      assert.equal(await redraw(), true);
      await tab.evaluate((t) => window.dispatchEvent(new Event(t)), type);
      assert.equal(await redraw(), false, type);
      await tab.mouse.up();
      assert.equal(await marks(), "4");
    }

    // Space presses a button and clicks it once let go; the pointer moving
    // meanwhile does not end that.
    await more.focus();
    await tab.keyboard.down("Space");
    await tab.mouse.move(5, 5);
    assert.equal(await redraw(), true);
    await tab.keyboard.up("Space");
    assert.equal(await marks(), "5");
    assert.equal(await redraw(), false);

    // A tap's click comes after the finger has left the screen: the
    // redraw waits for it.
    const cdp = await tab.context().newCDPSession(tab);
    const at = await more.boundingBox();
    const touchPoints = [{ x: at.x + at.width / 2, y: at.y + at.height / 2 }];
    await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints });
    assert.equal(await redraw(), true);
    await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    assert.equal(await marks(), "6");
    await tab.waitForTimeout(0);
    assert.equal(await redraw(), false, "drawn again once tapped");

    // The inspector shows another element by the release: its marks, or
    // the question's, are not stepped by a button drawn for the question.
    await press();
    await select("Find");
    await tab.mouse.up();
    assert.equal(await marks(), "6");
    assert.equal(await tab.locator("#inspector .crumbs .current").textContent(), "part");
  } finally {
    await browser.close();
    server.close();
  }
});
