// Folio Studio's accessibility tree, end to end (#159, SPEC §14.2): the
// window's landmarks, controls and panels as a screen reader meets them,
// compared with snapshots in `snapshots/` (Playwright's ARIA snapshots:
// roles, names, states and values). On the acceptance exam, as it opens
// and with the caret in a question, so that the inspector shows its form.
// `FOLIO_BLESS=1` writes the snapshots again; review the diff.

import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { launch, missing } from "./harness.mjs";

const skip = missing() ?? false;
if (skip) console.log(`# skipped: ${skip}`);

let studio;
before(async () => { if (!skip) studio = await launch("acceptance"); });
after(async () => { await studio?.close(); });

const dir = join(import.meta.dirname, "snapshots");

/** Compares a region's ARIA snapshot with `snapshots/<name>.yml`. */
async function matches(name, locator) {
  const file = join(dir, `${name}.yml`);
  const bless = process.env.FOLIO_BLESS === "1" || !existsSync(file);
  const want = bless ? null : readFileSync(file, "utf8");
  // The panels follow the caret after a pause and draw on a display frame,
  // which a loaded machine may be long in giving: the tree is read until it
  // is the snapshot's, or for ten seconds. One to be written is the tree as
  // it settles, the same twice a quarter of a second apart.
  let got = null;
  for (let i = 0; i < 40; i++) {
    await studio.window.evaluate(async () => {
      await window.folioStudio.panels.settled();
      await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    });
    const now = `${await locator.ariaSnapshot()}\n`;
    const settled = bless ? now === got : now === want;
    got = now;
    if (settled) break;
    await new Promise((r) => setTimeout(r, 250));
  }
  if (bless) {
    mkdirSync(dir, { recursive: true });
    writeFileSync(file, got);
    if (process.env.FOLIO_BLESS !== "1") assert.fail(`${file} was written: review it and run again`);
    return;
  }
  assert.equal(got, want, `${name}: the accessibility tree changed (FOLIO_BLESS=1 to accept)`);
}

test("the window's landmarks and toolbar", { skip }, async () => {
  const { window } = studio;
  await matches("toolbar", window.getByRole("banner"));
  for (const landmark of ["banner", "main", "complementary"]) {
    assert.equal(await window.getByRole(landmark).count(), 1, `one ${landmark} landmark`);
  }
});

test("the page view", { skip }, async () => {
  // The pages as a screen reader meets them: the mirror of the page in view
  // (#158), read from the document's semantic tree.
  await matches("pages", studio.window.getByRole("main"));
});

test("the panels with the caret in a question", { skip }, async () => {
  const { window, caretBefore, until } = studio;
  await caretBefore("A cyclist rides");
  await until("the inspector and the style editor show the caret's element",
    (s) => s.inspector.includes("paragraph") && s.styled?.name === "paragraph");
  await matches("panels-question", window.getByRole("complementary", { name: "Selection" }));
});

test("the caret's place is said", { skip }, async () => {
  // The mirror's live region says the node the caret enters (#164).
  const { window, caretBefore } = studio;
  await caretBefore("Show that she travels");
  await window.locator("folio-page-mirror").getByRole("status")
    .filter({ hasText: "Show that she travels" }).waitFor({ timeout: 15_000 });
});
