// The local formatting panel (#150) on stand-in cores (`toy.mjs`,
// `style-toy.mjs`): shown in local mode for an element written as a call,
// hidden in strict mode; bold, italic, colour, size and alignment written
// as tracked overrides on the call, the element's own overrides listed and
// removed, each an undoable edit.

import { afterEach, test } from "node:test";
import assert from "node:assert/strict";

import { EditorSession } from "@folio/editor";
import { isBold, LocalFormatting, ownOverride, Panels, StyleEditor } from "../src/index.ts";
import { toyPanels } from "./toy.mjs";
import { styleCore } from "./style-toy.mjs";
import { readOverrides, writeOverrides } from "./formatting-toy.mjs";

const MAIN = "#question(marks: 3)[\n#part[Find the force.]\n]\n";
const SHEET = "question {\n  space-before: 6pt;\n}\n";

const errors = [];
afterEach(() => {
  const failures = errors.splice(0);
  assert.deepEqual(failures, [], "no call failed");
});

async function setup(formatting) {
  const { editing, panels: core } = toyPanels({ "main.fol": MAIN, "main.fsty": SHEET });
  readOverrides(core, editing);
  const session = new EditorSession(editing);
  session.onError = (e) => errors.push(e);
  const panels = new Panels(session, core, { variant: "paper" }, { checkDelay: 0, caretDelay: 0 });
  panels.subscribe((e) => { if (e.kind === "error") errors.push(e.error); });
  await session.open("main.fol");
  await session.select("main.fol", 5, 5);
  await panels.refreshAll();
  await panels.settled();
  const style = styleCore(editing, formatting);
  writeOverrides(style, editing, formatting);
  const editor = new StyleEditor(panels, style);
  await editor.refresh();
  const formatting_ = new LocalFormatting(panels, editor);
  return { session, panels, editing, editor, formatting: formatting_ };
}

test("bold is a weight of 600 or more, and an override is the element's own inside its call", () => {
  assert.equal(isBold("700"), true);
  assert.equal(isBold("bold"), true);
  assert.equal(isBold("400"), false);
  assert.equal(isBold(null), false);
  const d = { path: "main.fol", range: { start: 10, end: 20 }, origin: "local", override: true };
  assert.equal(ownOverride(d, "main.fol", 1, 40), true);
  assert.equal(ownOverride({ ...d, range: { start: 0, end: 5 } }, "main.fol", 1, 40), false, "a #styled around it");
  assert.equal(ownOverride({ ...d, origin: "overrides" }, "main.fol", 1, 40), false, "an id rule");
  assert.equal(ownOverride(d, "other.fol", 1, 40), false);
});

test("local mode formats the element at the caret with tracked overrides", async () => {
  const { session, panels, editing, formatting } = await setup();
  assert.equal(formatting.shown, true);
  assert.equal(formatting.element, "question");
  assert.equal(formatting.bold, false);
  assert.deepEqual(formatting.overrides, []);

  assert.equal(await formatting.toggleBold(), true);
  assert.match(editing.files.get("main.fol"), /override: \(font-weight: 700\)/u);
  assert.equal(formatting.bold, true);
  assert.deepEqual(formatting.overrides.map((o) => o.property), ["font-weight"]);

  assert.equal(await formatting.toggleItalic(), true);
  assert.equal(await formatting.setAlign("center"), true);
  assert.equal(await formatting.setColour("$accent"), true);
  assert.equal(formatting.align, "center");
  assert.deepEqual(formatting.overrides.map((o) => o.property).sort(), ["align", "color", "font-style", "font-weight"]);

  // Italic again, with no declaration under its override, takes the
  // override away, the source clean; again, italic.
  assert.equal(await formatting.toggleItalic(), true);
  assert.doesNotMatch(editing.files.get("main.fol"), /font-style/u);
  assert.equal(formatting.italic, false);
  assert.equal(await formatting.toggleItalic(), true);
  assert.equal(formatting.italic, true);

  // Bold again takes its own override away: the weight under it is 400.
  assert.equal(await formatting.toggleBold(), true);
  assert.doesNotMatch(editing.files.get("main.fol"), /font-weight/u);
  assert.equal(await formatting.remove("color"), true);
  assert.doesNotMatch(editing.files.get("main.fol"), /color/u);

  // Each edit is one undo step.
  await session.undo();
  // Back in the question's body, which the toy core's calls end before
  // its parenthesised override.
  await session.select("main.fol", 5, 5);
  await panels.settled();
  assert.match(editing.files.get("main.fol"), /color: \$accent/u);
  assert.equal(await formatting.clear(), true);
  assert.equal(editing.files.get("main.fol"), MAIN);
  assert.equal(formatting.error, null);
});

test("edits asked for at once are made one after another", async () => {
  const { editing, formatting } = await setup();
  assert.deepEqual(await Promise.all([formatting.toggleBold(), formatting.toggleItalic(), formatting.setSize("14pt")]), [true, true, true]);
  assert.match(editing.files.get("main.fol"), /^#question\(marks: 3, override: \(font-weight: 700, font-style: italic, font-size: 14pt\)\)\[/u);
  // A double click on Italic turns it off and on again, each click decided
  // from what the one before left.
  assert.deepEqual(await Promise.all([formatting.toggleItalic(), formatting.toggleItalic()]), [true, true]);
  assert.match(editing.files.get("main.fol"), /override: \(font-weight: 700, font-size: 14pt, font-style: italic\)/u);
  assert.equal(formatting.italic, true);
});

test("strict mode hides the panel and refuses its edits", async () => {
  const { editing, formatting } = await setup({ kind: "id-rule", sheet: "overrides.fsty" });
  assert.equal(formatting.shown, false);
  assert.equal(await formatting.toggleBold(), false);
  assert.match(formatting.error, /local mode/u);
  assert.equal(editing.files.get("main.fol"), MAIN);
});
