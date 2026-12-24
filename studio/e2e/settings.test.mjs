// Project settings (#160, SPEC §15), end to end, on the acceptance exam:
// the dialog shows `folio.toml`; a change is written to the folder with
// the file's comments kept, the build switcher follows the variants, and a
// change the manifest refuses is shown with nothing written. No source is
// touched.

import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";

import { launch, missing, steadyBox } from "./harness.mjs";

const skip = missing() ?? false;
if (skip) console.log(`# skipped: ${skip}`);

let studio;
before(async () => { if (!skip) studio = await launch("acceptance"); });
after(async () => { await studio?.close(); });

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/** The manifest on disk, once it holds `text` (writes go through the main process). */
async function manifest(root, test) {
  const end = Date.now() + 10_000;
  for (;;) {
    const text = readFileSync(join(root, "folio.toml"), "utf8");
    if (test(text) || Date.now() > end) return text;
    await sleep(50);
  }
}

test("settings change folio.toml through a form", { skip }, async () => {
  const { window, root, until, state } = studio;
  await window.evaluate(() => window.folioStudio.command("settings"));
  const dialog = window.locator("#settings");
  await dialog.waitFor({ state: "visible" });
  let s = await until("the settings are shown", (s) => s.settings !== null);
  assert.equal(s.settings.lang, "en-GB");
  assert.deepEqual(s.settings.variants, ["exam: pdf docx", "markscheme: pdf pptx docx"]);
  assert.deepEqual(s.settings.groups, ["paper: exam markscheme / question part"]);

  // A variant added: written after the others, offered by the build switcher.
  await dialog.getByLabel("New variant's name").fill("notes");
  await dialog.getByRole("button", { name: "Add the variant, built as PDF" }).click();
  s = await until("the variant is added", (s) => s.settings?.variants.includes("notes: pdf"));
  let text = await manifest(root, (t) => t.includes("[variants.notes]"));
  assert.match(text, /\[variants\.notes\]\ntargets = \["pdf"\]/u);
  assert.match(text, /# SPEC §6\.1, §13\.1/u, "the file's comments are kept");
  const end = Date.now() + 30_000;
  let offered = [];
  while (Date.now() < end && !offered.includes("notes")) {
    offered = await window.evaluate(() => window.folioStudio.panels.builds.variants);
    await sleep(50);
  }
  assert.ok(offered.includes("notes"), `the build switcher offers it (${offered})`);

  // Its targets, by their boxes.
  await dialog.getByLabel("notes: docx").check();
  await until("the target is added", (s) => s.settings?.variants.includes("notes: pdf docx"));

  // A group's counters typed, then its box for the variant pressed: leaving
  // the field writes the counters while the box is down, and the box still
  // has its click, which keeps them (#1880).
  const counters = dialog.getByLabel("paper: shared counters");
  const box = dialog.locator('[data-key="group:paper:notes"]');
  await counters.fill("question, part, figure");
  const at = await steadyBox(box, { scroll: true });
  await window.mouse.move(at.x + at.width / 2, at.y + at.height / 2);
  await window.mouse.down();
  await until("the counters are written", (s) => s.settings?.groups.includes("paper: exam markscheme / question part figure"));
  await window.mouse.up();
  await until("the variant joins the group", (s) => s.settings?.groups.includes("paper: exam markscheme notes / question part figure"));

  // The file's change read again while a tag is typed: half of it is not
  // written, and the whole is once the field is left.
  const language = dialog.getByLabel("Language");
  await language.fill("p");
  await window.evaluate(() => window.folioStudio.settings.reload());
  assert.equal(await language.inputValue(), "p", "what is typed stays");
  await window.evaluate(() => window.folioStudio.settings.change(() => null));
  s = await state();
  assert.deepEqual([s.settings.lang, s.settings.error], ["en-GB", ""], "and is not written yet");
  await language.fill("en-US");
  await window.evaluate(() => window.folioStudio.settings.reload());
  await counters.focus();
  await until("the language is written", (s) => s.settings?.lang === "en-US");
  await language.fill("en-GB");
  await language.press("Enter");
  await until("the language is as it was", (s) => s.settings?.lang === "en-GB");

  // The form drawn again between a selection and the typing over it: the
  // selection stands, in a field not typed in and in one that was (#2028).
  // Selected and redrawn in one step, as the form may be drawn again on its
  // own meanwhile.
  const redrawn = (from, to) => window.evaluate(async ([from, to]) => {
    const field = document.querySelector('#settings [data-key="counters:paper"]');
    field.focus();
    field.setSelectionRange(from, to ?? field.value.length);
    await window.folioStudio.settings.reload();
    return !field.isConnected;
  }, [from, to]);
  assert.ok(await redrawn(0), "the field is made again");
  await window.keyboard.type("part");
  assert.equal(await counters.inputValue(), "part", "typed over the old text");
  assert.ok(await redrawn(0));
  await window.keyboard.type("question, part, figure");
  assert.equal(await counters.inputValue(), "question, part, figure");
  // A caret within the text, too.
  assert.ok(await redrawn(8, 8));
  await window.keyboard.type("s");
  assert.equal(await counters.inputValue(), "questions, part, figure");
  await counters.fill("question, part, figure");

  // A refusal that came while the box was down stays with the box's own
  // change, and goes with the next one.
  const joined = "paper: exam markscheme notes / question part figure";
  const left = "paper: exam markscheme / question part figure";
  await dialog.getByLabel("Language").fill("not a tag");
  const to = await steadyBox(box, { scroll: true });
  await window.mouse.move(to.x + to.width / 2, to.y + to.height / 2);
  await window.mouse.down();
  await until("the language is refused", (s) => s.settings?.error !== "");
  await window.mouse.up();
  s = await until("the variant leaves the group", (s) => s.settings?.groups.includes(left));
  assert.notEqual(s.settings.error, "", "the refusal stays");
  await box.check();
  s = await until("the variant joins the group again", (s) => s.settings?.groups.includes(joined));
  assert.equal(s.settings.error, "", "the refusal goes");
  await box.uncheck();
  await counters.fill("question, part");
  await counters.press("Enter");
  await until("the group is as it was", (s) => s.settings?.groups.includes("paper: exam markscheme / question part"));

  // The language.
  const lang = dialog.getByLabel("Language");
  await lang.fill("pl");
  await lang.press("Enter");
  await until("the language is set", (s) => s.settings?.lang === "pl");
  text = await manifest(root, (t) => t.includes('lang = "pl"'));
  assert.match(text, /lang = "pl"/u);

  // A switch, and its value in a variant (SPEC §6.1).
  await dialog.getByLabel("New switch's name").fill("audience");
  await dialog.getByLabel("New switch's values").fill("student, teacher");
  await dialog.getByRole("button", { name: "Add the switch with its values" }).click();
  s = await until("the switch is added", (s) => s.settings?.switches.length === 1);
  assert.deepEqual(s.settings.switches, ["audience: student teacher"]);
  await dialog.getByLabel("notes: audience").selectOption("teacher");
  s = await until("the variant has the value", (s) => s.settings?.values.includes("notes: teacher"));
  assert.ok(s.settings.values.includes("exam: student"), "the others keep the default");
  text = await manifest(root, (t) => t.includes('audience = "teacher"'));
  assert.match(text, /\[switches\]\naudience = \["student", "teacher"\]\n\n/u);
  assert.match(text, /\[variants\.notes\]\ntargets = \["pdf", "docx"\]\naudience = "teacher"/u);
  await dialog.getByRole("button", { name: "Remove the switch audience" }).click();
  await until("the switch is removed", (s) => s.settings?.switches.length === 0);
  text = await manifest(root, (t) => !t.includes("audience"));
  assert.ok(!text.includes("audience") && !text.includes("[switches]"), "nothing of it is left");

  // A refused change: a variant's name must be a name.
  await dialog.getByLabel("New variant's name").fill("not a name");
  // A reload, as the language's change brings one, keeps the name typed.
  await window.evaluate(() => window.folioStudio.settings.reload());
  assert.equal(await dialog.getByLabel("New variant's name").inputValue(), "not a name");
  await dialog.getByRole("button", { name: "Add the variant, built as PDF" }).click();
  s = await until("the refusal is shown", (s) => s.settings?.error !== "");
  assert.match(s.settings.error, /not a name/u);
  assert.ok(!(await manifest(root, () => false)).includes("not a name"));

  // Removing the variant puts the file back as it was, but the language.
  await dialog.getByRole("button", { name: "Remove the variant notes" }).click();
  await until("the variant is removed", (s) => s.settings && !s.settings.variants.some((v) => v.startsWith("notes")));
  await dialog.getByRole("button", { name: "Close" }).click();
  s = await state();
  assert.equal(s.settings, null);
  assert.deepEqual(s.touches, [], "no source was touched");
  await until("the pages are laid out again", (s) => s.laidOut && s.pages > 0);
});
