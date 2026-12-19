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
  // The panels follow the caret after a pause: the tree as it settles,
  // the same twice a quarter of a second apart.
  let got = null;
  for (let i = 0; i < 40; i++) {
    await studio.window.evaluate(() => window.folioStudio.panels.settled());
    const now = `${await locator.ariaSnapshot()}\n`;
    if (now === got) break;
    got = now;
    await new Promise((r) => setTimeout(r, 250));
  }
  const file = join(dir, `${name}.yml`);
  if (process.env.FOLIO_BLESS === "1" || !existsSync(file)) {
    mkdirSync(dir, { recursive: true });
    writeFileSync(file, got);
    if (process.env.FOLIO_BLESS !== "1") assert.fail(`${file} was written: review it and run again`);
    return;
  }
  assert.equal(got, readFileSync(file, "utf8"), `${name}: the accessibility tree changed (FOLIO_BLESS=1 to accept)`);
}

test("the window's landmarks and toolbar", { skip }, async () => {
  const { window } = studio;
  await matches("toolbar", window.getByRole("banner"));
  for (const landmark of ["banner", "main", "complementary"]) {
    assert.equal(await window.getByRole(landmark).count(), 1, `one ${landmark} landmark`);
  }
});

test("the page view", { skip }, async () => {
  // The pages as a screen reader meets them (#164): the canvases are
  // hidden from it, and their text is read from the editor's mirror, page
  // by page. The first page is the snapshot; every page has its section.
  const { window } = studio;
  const pages = window.getByRole("document", { name: "Pages as text" });
  assert.equal(await pages.getByRole("region").count(), await window.locator("folio-page").count(),
    "a section per page");
  await matches("pages", pages.getByRole("region", { name: "Page 1", exact: true }));
});

test("the caret's place is announced", { skip }, async () => {
  const { window, caretBefore } = studio;
  await caretBefore("A cyclist rides");
  const status = window.locator("folio-editor").getByRole("status");
  await status.filter({ hasText: "A cyclist rides" }).waitFor({ timeout: 10_000 });
});

test("the panels with the caret in a question", { skip }, async () => {
  const { window, caretBefore, until } = studio;
  await caretBefore("A cyclist rides");
  await until("the inspector and the style editor show the caret's element",
    (s) => s.inspector.includes("paragraph") && s.styled?.name === "paragraph");
  await matches("panels-question", window.getByRole("complementary", { name: "Panels" }));
});
