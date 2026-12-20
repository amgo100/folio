// The acceptance exam's constructs written in Studio without opening the
// source (#160, SPEC §15): a new project from the exam template, its
// document properties, a question with parts from the insert menu and
// text typed on the page, a footnote, a table filled cell by cell, a
// described figure, a label and a reference to it, the paper's total, a
// stylesheet rule and the page footer's furniture in the style and master
// editors. Both variants then build without a diagnostic, and the touch
// log stays empty: no source was opened or edited by hand.

import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, readFileSync } from "node:fs";
import { join } from "node:path";

import { launch, missing, repository } from "./harness.mjs";

const skip = missing() ?? false;
if (skip) console.log(`# skipped: ${skip}`);

let studio;
before(async () => { if (!skip) studio = await launch("exam"); });
after(async () => { await studio?.close(); });

/** Makes the system's file or folder chooser answer `path` once. */
async function choose(app, path) {
  await app.evaluate(({ dialog }, path) => {
    dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [path] });
  }, path);
}

test("an exam is written in Studio without opening its source", { skip }, async () => {
  const { app, window, root, until, caretBefore, state } = studio;
  const laid = (what, test) => until(what, (s) => test(s) && s.laidOut, 60_000);
  const run = (command) => window.evaluate((c) => window.folioStudio.command(c), command);
  const type = async (text) => {
    await until("the pages are laid out", (s) => s.laidOut, 60_000);
    // The page editor focused, then the selection the last step left given
    // to it again, as a click on the page gives it.
    await window.evaluate(async () => {
      const session = window.folioStudio.session;
      document.getElementById("editor").focus();
      const r = session.range();
      if (r) await session.select(r.path, r.start, r.end);
      await session.settled();
    });
    await window.locator("#editor").focus();
    await window.keyboard.type(text, { delay: 30 });
    await window.evaluate(() => window.folioStudio.session.settled());
  };

  // A new project from the exam template.
  const folder = join(root, "..", "paper");
  mkdirSync(folder);
  await choose(app, folder);
  const { epoch } = await state();
  await window.locator("#new-project-button").click();
  const create = window.locator("#new-project");
  await create.getByRole("radio", { name: /exam/iu }).check();
  await create.getByRole("button", { name: "Create…" }).click();
  const template = readFileSync(join(repository, "crates/folio-component-exam/templates/exam/main.fol"), "utf8");
  await until("the new project is open", (s) => s.epoch > epoch && s.laidOut && s.text === template, 90_000);

  // Its title.
  void run("document-properties");
  const props = window.locator("#document-properties");
  await props.waitFor({ state: "visible" });
  await props.getByLabel("Title").fill("Physics: Paper 1");
  await props.getByLabel("Title").press("Enter");
  await laid("the title is set", (s) => s.text.startsWith("#doc(title: [Physics: Paper 1]"));

  // A question with parts after Section B's heading, from the insert menu, its text typed.
  await caretBefore("Section B");
  const inserted = await window.evaluate(async () => {
    const insert = window.folioStudio.panels.insert;
    await insert.refresh();
    const item = insert.items.find((i) => i.entry === "question-with-parts");
    return item ? insert.insert(item) : "not offered";
  });
  assert.equal(inserted, true, "the question is inserted");
  await type("A cyclist rides along a straight road");
  await laid("the question's text is typed", (s) => s.text.includes("A cyclist rides along a straight road"));

  // A footnote at the end of that text.
  const footnote = await window.evaluate(async () => {
    const insert = window.folioStudio.panels.insert;
    const item = insert.items.find((i) => i.name === "footnote" && i.entry === null);
    return item ? insert.insert(item) : "not offered";
  });
  assert.equal(footnote, true, "the footnote is inserted");
  await type("Her acceleration is uniform.");
  await laid("the footnote is written", (s) => s.text.includes("#footnote[Her acceleration is uniform.]"));

  // A table of data, filled cell by cell.
  await caretBefore("State Newton's third law");
  void run("insert-table");
  const table = window.locator("#insert-table");
  await table.waitFor({ state: "visible" });
  await table.getByLabel("Columns").fill("2");
  await table.getByLabel("Rows").fill("2");
  await table.getByRole("button", { name: "Insert" }).click();
  await laid("the table is inserted", (s) => /#grid\(column-tracks: \(auto, auto\), header-rows: 1\)\[/u.test(s.text));
  await type("Quantity");
  await laid("its first cell is filled", (s) => /\| Quantity +\|/u.test(s.text));

  // A described figure, labelled, and a reference to it.
  await caretBefore("State Newton's third law");
  await choose(app, join(repository, "tests/corpus/acceptance/assets/sledge.svg"));
  void run("insert-image");
  const image = window.locator("#insert-image");
  await image.waitFor({ state: "visible" });
  await image.getByLabel(/Description/u).fill("A sledge on a slope, the forces on it drawn as arrows");
  await image.getByLabel(/Caption/u).fill("A sledge on a slope");
  await image.getByRole("button", { name: "Insert" }).click();
  await laid("the figure is inserted", (s) => s.text.includes('#image("assets/sledge.svg"'));
  // The caret is in the figure's body: label the figure.
  void run("set-label");
  const labelling = window.locator("#set-label");
  await labelling.waitFor({ state: "visible" });
  await labelling.getByLabel("Label").fill("fig:sledge");
  await labelling.getByLabel("Label").press("Enter");
  await laid("the figure is labelled", (s) => /\]\s*<fig:sledge>/u.test(s.text));
  await caretBefore("State Newton's third law");
  void run("insert-reference");
  const refs = window.locator("#insert-reference");
  await refs.waitFor({ state: "visible" });
  await refs.getByLabel("Labels").selectOption("fig:sledge");
  await refs.getByRole("button", { name: "Insert" }).click();
  await laid("the reference is inserted", (s) => s.text.includes("#ref(<fig:sledge>)State"));

  // Figures numbered, by a rule of the project's stylesheet.
  const numbered = await window.evaluate(() =>
    window.folioStudio.styleEditor.setProperty({ path: "styles/exam.fsty", selector: "figure" }, "numbering", '"1"'));
  assert.equal(numbered, true, "the rule is written");
  // The footer's furniture, typed into the master editor as a value.
  const footer = await window.evaluate(() =>
    window.folioStudio.masterEditor.setProperty({ kind: "page", master: "page", part: "footer" }, "content",
      'continuation-note() "\\u{2003}" turn-over()'));
  assert.equal(footer, true, "the footer is written");
  // The editor's buffer of the sheet, saved with the rest.
  const sheet = () => window.evaluate(async () => (await window.folioStudio.session.load("styles/exam.fsty")) ?? "");
  assert.match(await sheet(), /figure \{[^}]*numbering: "1"/u);
  assert.match(await sheet(), /page footer \{[^}]*content: continuation-note\(\) "\\u\{2003\}" turn-over\(\)/u);

  // Both builds check without a diagnostic, the leak check among them.
  await laid("the exam builds", (s) => s.diagnostics === 0);
  for (const variant of ["exam", "markscheme"]) {
    const found = await window.evaluate((v) =>
      window.folioStudio.client.check({ target: "pdf", variant: v, version: null }), variant);
    assert.deepEqual(found.map((d) => d.message ?? d), [], `the ${variant} checks without a diagnostic`);
  }
  assert.deepEqual((await state()).touches, [], "no source was opened or touched");
});
