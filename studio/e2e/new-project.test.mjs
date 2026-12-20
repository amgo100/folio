// New Project (#160, SPEC §15), end to end: the dialog offers `folio new`'s
// templates; Create asks for a folder (the dialog stands in for the
// system's), writes the template there and opens it; a folder that holds a
// project is refused, and nothing in it is replaced. Components ticked in
// the dialog are declared in the new manifest (D-1602-1).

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

test("components ticked in the dialog are declared in the new project", { skip }, async () => {
  const { app, window, root, until, state } = studio;
  await window.locator("#new-project-button").click();
  const dialog = window.locator("#new-project");
  await dialog.waitFor({ state: "visible" });
  const components = dialog.getByRole("group", { name: "Components" });
  // The exam template declares the exam component itself.
  await dialog.getByRole("radio", { name: /exam/iu }).check();
  const exam = components.getByRole("checkbox", { name: /^exam\b/u });
  assert.ok(await exam.isChecked() && await exam.isDisabled());
  // Ticked before another template is chosen, and kept; the exam's lock goes with its template.
  await components.getByRole("checkbox", { name: /^plot\b/u }).check();
  await dialog.getByRole("radio", { name: /notes/iu }).check();
  assert.ok(!await exam.isChecked() && !await exam.isDisabled());
  assert.ok(await components.getByRole("checkbox", { name: /^plot\b/u }).isChecked());
  await components.getByRole("checkbox", { name: /^physics\b/u }).check();

  const folder = join(root, "..", "with-components");
  mkdirSync(folder);
  await chooseFolder(app, folder);
  const { epoch } = await state();
  await dialog.getByRole("button", { name: "Create…" }).click();
  const s = await until("the new project is laid out",
    (s) => s.epoch > epoch && s.laidOut && s.pages > 0, 90_000);
  assert.equal(s.diagnostics, 0, "the project builds without diagnostics");
  const manifest = readFileSync(join(folder, "folio.toml"), "utf8");
  assert.match(manifest, /\n\[components\]\nplot = \{\}\nphysics = \{\}\n$/u);
  assert.equal(await window.title(), "with-components — Folio Studio");
});
