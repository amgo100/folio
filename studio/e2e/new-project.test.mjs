// New Project (#160, SPEC §15), end to end: the dialog offers `folio new`'s
// templates; Create asks for a folder (the dialog stands in for the
// system's), writes the template there and opens it; a folder that holds a
// project is refused, and nothing in it is replaced.

import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { launch, missing, repository } from "./harness.mjs";

const skip = missing() ?? false;
if (skip) console.log(`# skipped: ${skip}`);

let studio;
before(async () => { if (!skip) studio = await launch("exam"); });
after(async () => { await studio?.close(); });

/** Makes the folder chooser answer `folder` once. */
async function chooseFolder(app, folder) {
  await app.evaluate(({ dialog }, folder) => {
    dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [folder] });
  }, folder);
}

/** Creates a project from `template` by the dialog, as a user does. */
async function create(window, template) {
  await window.locator("#new-project-button").click();
  const dialog = window.locator("#new-project");
  await dialog.waitFor({ state: "visible" });
  await dialog.getByRole("radio", { name: new RegExp(template, "iu") }).check();
  await dialog.getByRole("button", { name: "Create…" }).click();
}

test("a new project is made from a template and opened", { skip }, async () => {
  const { app, window, root, until, state } = studio;
  const radios = await window.evaluate(async () => (await window.studio.templates()).map((t) => t.name));
  // The core's templates, then the exam component's (#1564).
  assert.deepEqual(radios, ["notes", "slides", "exam"]);

  const folder = join(root, "..", "fresh");
  mkdirSync(folder);
  writeFileSync(join(folder, "plan.txt"), "mine");
  await chooseFolder(app, folder);
  const { epoch } = await state();
  await create(window, "exam");
  const main = readFileSync(join(repository, "crates/folio-component-exam/templates/exam/main.fol"), "utf8");
  const s = await until("the new project is laid out",
    (s) => s.epoch > epoch && s.laidOut && s.pages > 0 && s.text === main, 90_000);
  assert.equal(s.diagnostics, 0, "the template builds without diagnostics");
  assert.match(readFileSync(join(folder, "folio.toml"), "utf8"), /compiler = "\d+\.\d+\.\d+/u);
  assert.ok(existsSync(join(folder, "styles/exam.fsty")));
  assert.equal(readFileSync(join(folder, "plan.txt"), "utf8"), "mine", "other files are kept");
  assert.equal(await window.title(), "fresh — Folio Studio");

  // The same folder again: it holds a project, so nothing is written.
  writeFileSync(join(folder, "main.fol"), "kept");
  // The open project reads the write and lays it out first, or that layout's
  // status could replace the refusal's.
  await until("the write is read and laid out", (s) => s.text === "kept" && s.laidOut, 90_000);
  await chooseFolder(app, folder);
  await create(window, "notes");
  const refused = await until("the refusal is shown", (s) => /already holds/u.test(s.status));
  assert.match(refused.status, /folio\.toml, main\.fol/u);
  assert.equal(readFileSync(join(folder, "main.fol"), "utf8"), "kept");
  assert.ok(!existsSync(join(folder, "styles/notes.fsty")));
});
