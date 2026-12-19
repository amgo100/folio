// The DOCX outline view on a stand-in core: it reads the outline of the
// panels' variant, again after an edit once typing pauses and when the
// build switcher picks another variant; it names styles as Word shows
// them, counts their paragraphs, reveals where a paragraph is written, and
// says why where the variant makes no Word document.

import { test } from "node:test";
import assert from "node:assert/strict";

import { EditorSession } from "@folio/editor";
import { DocxOutlineView, Panels } from "../src/index.ts";
import { toyPanels } from "./toy.mjs";

const MAIN = "#question(marks: 3)[\n#part[Find the force.]\n]\n";

/** A core whose outline is the entry's lines, each a paragraph. */
function targetCore(editing) {
  const asked = [];
  return {
    asked,
    docxOutline(variant, version) {
      asked.push([variant, version]);
      if (variant === "slides") return null;
      if (variant === "broken") throw new Error("the build failed");
      const text = editing.files.get("main.fol");
      let at = 0;
      const paragraphs = text.split("\n").filter(Boolean).map((line, i) => {
        const start = text.indexOf(line, at);
        at = start + line.length;
        return { style: i === 0 ? "Question" : "Normal", text: line, depth: i === 0 ? 0 : 1,
          source: { path: "main.fol", start, end: start + line.length } };
      });
      return {
        paragraphs: [...paragraphs, { style: "Normal", text: "", depth: 0, source: null }],
        styles: [
          { id: "Question", name: `Question (${variant})`, basedOn: null, reused: false },
          { id: "Normal", name: "Normal", basedOn: null, reused: true },
        ],
      };
    },
  };
}

async function setup() {
  const { editing, panels: core } = toyPanels({ "main.fol": MAIN });
  // Every variant but `slides` makes a Word document.
  core.builds = () => ["paper", "markscheme", "broken", "slides"].flatMap((variant) =>
    (variant === "slides" ? ["pdf", "pptx"] : ["pdf", "docx"])
      .map((target) => ({ variant, version: null, target })));
  const session = new EditorSession(editing);
  const panels = new Panels(session, core, { variant: "paper" }, { checkDelay: 0, caretDelay: 0 });
  await session.open("main.fol");
  await panels.refreshAll();
  const targets = targetCore(editing);
  const view = new DocxOutlineView(panels, targets, { delay: 0 });
  await view.refresh();
  return { session, panels, editing, targets, view };
}

const tick = (ms = 20) => new Promise((r) => setTimeout(r, ms));

test("the outline of the variant, with Word's style names and counts", async () => {
  const { view, targets } = await setup();
  assert.deepEqual(targets.asked.at(-1), ["paper", null]);
  assert.equal(view.error, null);
  assert.equal(view.variant, "paper");
  assert.equal(view.outline.paragraphs.length, 4);
  assert.equal(view.styleName("Question"), "Question (paper)");
  assert.equal(view.styleName("Unknown"), "Unknown");
  assert.deepEqual(view.counts().map((c) => [c.style.id, c.paragraphs]), [["Question", 1], ["Normal", 3]]);
  view.dispose();
});

test("a paragraph reveals where it is written; one from no source does not", async () => {
  const { view, panels } = await setup();
  const events = [];
  panels.subscribe((e) => events.push(e));
  assert.equal(view.reveal(view.outline.paragraphs[1]), true);
  assert.deepEqual(events.at(-1), { kind: "reveal", path: "main.fol", range: { start: 21, end: 43 } });
  assert.equal(view.reveal(view.outline.paragraphs[3]), false);
  view.dispose();
});

test("an edit and another variant are read again", async () => {
  const { view, session, panels, targets } = await setup();
  await session.edit("main.fol", "Type", [{ op: "editSource", range: { start: 0, end: 0 }, text: "= Forces\n" }]);
  await tick();
  await view.refresh();
  assert.equal(view.outline.paragraphs[0].text, "= Forces");

  await panels.builds.choose({ variant: "markscheme" });
  await tick();
  assert.equal(view.variant, "markscheme");
  assert.equal(view.styleName("Question"), "Question (markscheme)");

  const asked = targets.asked.length;
  await panels.builds.choose({ variant: "slides" });
  await tick();
  assert.equal(view.outline, null);
  assert.match(view.error, /no Word document/u);
  assert.equal(targets.asked.length, asked, "a variant without a DOCX build is not asked for");

  await panels.builds.choose({ variant: "broken" });
  await tick();
  assert.equal(view.error, "the build failed");
  view.dispose();
});

test("a hidden outline reads nothing until it is shown again", async () => {
  const { view, session, targets } = await setup();
  view.shown = false;
  const asked = targets.asked.length;
  await session.edit("main.fol", "Type", [{ op: "editSource", range: { start: 0, end: 0 }, text: "= Waves\n" }]);
  await tick();
  assert.equal(targets.asked.length, asked);
  view.shown = true;
  await tick();
  assert.equal(targets.asked.length, asked + 1);
  assert.equal(view.outline.paragraphs[0].text, "= Waves");
  view.dispose();
});

test("a view made hidden reads the outline when first shown", async () => {
  const { panels, targets } = await setup();
  const asked = targets.asked.length;
  const view = new DocxOutlineView(panels, targets, { delay: 0, shown: false });
  await tick();
  assert.equal(targets.asked.length, asked);
  view.shown = true;
  await tick();
  assert.equal(targets.asked.length, asked + 1);
  assert.equal(view.outline.paragraphs[0].text, "#question(marks: 3)[");
  view.dispose();
});

test("pages laid out again, or another version, are read again", async () => {
  const { view, session, panels, targets } = await setup();
  const asked = targets.asked.length;
  // A stylesheet the session has not opened changed elsewhere.
  await session.invalidate();
  await tick();
  assert.equal(targets.asked.length, asked + 1);
  await panels.builds.choose({ version: "B" });
  await tick();
  assert.deepEqual(targets.asked.at(-1), ["paper", "B"]);
  assert.equal(view.version, "B");
  view.dispose();
});
