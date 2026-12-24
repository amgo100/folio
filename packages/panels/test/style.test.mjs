// The style editor and the master editor on a stand-in core: edits are
// asked of the core as changes and made through the `EditorSession` as
// `editSource` steps, the formatting offered follows the project's mode
// (SPEC §5.5), and refusals are kept as `error`.

import { afterEach, test } from "node:test";
import assert from "node:assert/strict";

import { EditorSession } from "@folio/editor";
import { MasterEditor, Panels, StyleEditor, StyleCoreClient, serveStyleCore } from "../src/index.ts";
import { toyPanels } from "./toy.mjs";
import { styleCore } from "./style-toy.mjs";

const MAIN = "#question(marks: 3)[\n#part[Find the force.]\n]\n";
const SHEET = "question {\n  space-before: 6pt;\n}\n";

const bytes = (s) => new TextEncoder().encode(s).length;

const errors = [];
afterEach(() => {
  const failures = errors.splice(0);
  assert.deepEqual(failures, [], "no call failed");
});

async function setup(formatting) {
  const { editing, panels: core } = toyPanels({ "main.fol": MAIN, "main.fsty": SHEET });
  const session = new EditorSession(editing);
  session.onError = (e) => errors.push(e);
  const panels = new Panels(session, core, { variant: "paper" }, { checkDelay: 0, caretDelay: 0 });
  panels.subscribe((e) => { if (e.kind === "error") errors.push(e.error); });
  await session.open("main.fol");
  await session.select("main.fol", 5, 5);
  await panels.refreshAll();
  await panels.settled();
  const styles = styleCore(editing, formatting);
  const editor = new StyleEditor(panels, styles);
  await editor.refresh();
  return { session, panels, editing, styles, editor };
}

test("a rule's declaration is edited through the session, one undo step", async () => {
  const { session, editing, editor } = await setup();
  assert.equal(editor.element.name, "question");
  assert.ok(editor.localFormatting);
  const rule = editor.element.rules[0];
  assert.equal(await editor.setProperty(rule, "space-before", "12pt"), true);
  assert.equal(editing.files.get("main.fsty"), "question {\n  space-before: 12pt;\n}\n");
  assert.equal(await editor.setProperty(editor.element.rules[0], "font-weight", "bold"), true);
  assert.equal(editing.files.get("main.fsty"), "question {\n  space-before: 12pt;\n  font-weight: bold;\n}\n");
  assert.equal(editing.files.get("main.fol"), MAIN);
  await session.undo();
  assert.equal(editor.error, null);
});

test("edits asked for together are made one after another, each rule where it is by then (#1880)", async () => {
  const { session, editing, styles, editor } = await setup();
  const rule = editor.element.rules[0];
  // The rule moved by an edit above it, and two edits as a field left for
  // a button makes them: the second on the text the first left.
  await session.edit("main.fsty", "Comment", [{ op: "insertText", at: 0, text: "strong, " }]);
  await editor.refresh();
  const made = await Promise.all([editor.setProperty(rule, "space-before", "12pt"), editor.setProperty(rule, "font-weight", "bold")]);
  assert.deepEqual(made, [true, true]);
  assert.equal(editing.files.get("main.fsty"), "strong, question {\n  space-before: 12pt;\n  font-weight: bold;\n}\n");
  assert.deepEqual(styles.calls.filter((c) => c[0] === "setDeclaration").map((c) => c[1].start), [8, 8]);
});

test("a refusal is kept as the editor's error", async () => {
  const { editing, editor } = await setup();
  assert.equal(await editor.setProperty(editor.element.rules[0], "colour", "red"), false);
  assert.match(editor.error, /colour/u);
  assert.equal(editing.files.get("main.fsty"), SHEET);
  assert.equal(await editor.promote({ kind: "id" }), false);
  assert.match(editor.error, /no local override/u);
});

test("local mode formats one element with a tracked override", async () => {
  const { editing, editor, styles } = await setup();
  assert.equal(await editor.format("space-after", "4pt"), true);
  assert.equal(editing.files.get("main.fol"), MAIN.replace("marks: 3", "marks: 3, override: (space-after: 4pt)"));
  const call = styles.calls.find((c) => c[0] === "formatElement");
  assert.deepEqual(call.slice(1, 4), ["main.fol", 1, bytes(MAIN) - 1]);
});

test("strict mode without an overrides sheet formats by classes only", async () => {
  const { editing, editor } = await setup({ kind: "classes-only" });
  assert.equal(editor.localFormatting, false);
  assert.equal(editor.classesOnly, true);
  assert.equal(await editor.format("color", "red"), false);
  assert.match(editor.error, /classes|overrides sheet/u);
  assert.equal(await editor.addClass("hard", "space-before", "12pt"), true);
  assert.match(editing.files.get("main.fsty"), /question\.hard \{\n {2}space-before: 12pt;\n\}/u);
  assert.match(editing.files.get("main.fol"), /class: "hard"/u);
  assert.equal(await editor.addClass("not a class", "color", "red"), false);
});

test("the master editor lists masters and writes a new one", async () => {
  const { panels, editing, styles } = await setup();
  const masters = new MasterEditor(panels, styles, { delay: 0 });
  await masters.refresh();
  assert.deepEqual(masters.entries().map((e) => e.title), ["page", "page header", "page footer"]);
  assert.equal(await masters.addPageMaster("landscape"), true);
  assert.match(editing.files.get("main.fsty"), /page\.landscape \{\n {2}page-size: A4 landscape;\n\}/u);
  assert.equal(await masters.addPageMaster("bad name"), false);
  // A package's slide master is shown and not changed; its page rules
  // stand before the project's.
  const ours = styles.masters;
  const rule = (kind, selector, extra = {}) => ({ path: "@school/theme/slides.fsty", package: "@school/theme",
    range: { start: 0, end: 1 }, kind, selector, master: null, scopes: [], declarations: [], ...extra });
  styles.masters = () => ({ ...ours.call(styles), slides: [{ name: "Lesson", rules: [rule("slide-master", "Lesson")], placeholders: [] }],
    pages: [{ master: { kind: "default", selector: "page" }, rules: [rule("style", "page")], header: [], footer: [] }] });
  await masters.refresh();
  assert.deepEqual(masters.entries().map((e) => [e.title, e.readOnly]),
    [["page", false], ["page header", false], ["page footer", false], ['slide-master "Lesson"', true]]);
  assert.equal(await masters.setRuleProperty(rule("slide-master", "Lesson"), "slide-size", "4:3"), false);
  assert.match(masters.error, /package `@school\/theme`/);
  masters.dispose();
});

test("the style core is served over a port", async () => {
  const { editing } = toyPanels({ "main.fol": MAIN, "main.fsty": SHEET });
  const core = styleCore(editing);
  const { port1, port2 } = new MessageChannel();
  const stop = serveStyleCore(port1, core);
  const client = new StyleCoreClient(port2);
  assert.deepEqual(await client.stylesheets(), ["main.fsty"]);
  const change = await client.setDeclaration({ path: "main.fsty", selector: "question" }, "space-before", "8pt");
  assert.equal(change.files[0].text, "8pt");
  await assert.rejects(client.promote("main.fol", 0, { kind: "id" }), /no local override/u);
  client.close();
  stop();
  port1.close();
  port2.close();
});

test("a change refused in one file is taken back in the files before it", async () => {
  const { session, editing } = await setup();
  const { makeChange } = await import("../src/index.ts");
  const change = {
    files: [
      { path: "main.fol", range: { start: 0, end: 0 }, text: "// note\n" },
      { path: "main.fsty", range: { start: 10_000, end: 10_001 }, text: "x" },
    ],
    label: null,
  };
  assert.equal(await makeChange(session, change, "Style"), false);
  assert.equal(editing.files.get("main.fol"), MAIN);
  assert.equal(editing.files.get("main.fsty"), SHEET);
  errors.splice(0);
});
