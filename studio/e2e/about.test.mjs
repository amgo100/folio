// The version a report of a problem names (#2029), and the pin of an older
// pre-release moved to Studio's compiler by one press (D-2029-1).

import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { launch, missing } from "./harness.mjs";

const skip = missing() ?? false;
if (skip) console.log(`# skipped: ${skip}`);

let studio;
before(async () => { if (!skip) studio = await launch("plain"); });
after(async () => { await studio?.close(); });

const compiler = /compiler = "([^"]+)"/u;

test("About names the version, the commit and the system", { skip }, async () => {
  const { window, root } = studio;
  const version = compiler.exec(readFileSync(join(root, "folio.toml"), "utf8"))[1];
  await window.evaluate(() => window.folioStudio.command("about"));
  const dialog = window.locator("#about");
  await dialog.waitFor({ state: "visible" });
  const text = await dialog.locator("#about-text").textContent();
  assert.ok(text.startsWith(`Folio ${version} (`), text);
  assert.match(text, /\nSystem: \w+ .+\nElectron: \d+/u);
  await dialog.getByRole("button", { name: "Copy" }).click();
  await dialog.getByRole("button", { name: "Copied" }).waitFor();
  await dialog.getByRole("button", { name: "Close" }).click();
  await dialog.waitFor({ state: "hidden" });
});

test("an older pre-release's pin moves by one press", { skip }, async () => {
  const { window, root, until } = studio;
  const file = join(root, "folio.toml");
  const now = readFileSync(file, "utf8");
  const version = compiler.exec(now)[1];
  const move = window.locator("#pin-move");
  assert.ok(await move.isHidden(), "nothing to move where the pin matches");

  writeFileSync(file, now.replace(compiler, 'compiler = "0.0.0"'));
  await move.waitFor({ state: "visible" });
  assert.equal(await move.textContent(), `Pin Folio ${version}`);
  await move.click();
  await move.waitFor({ state: "hidden" });
  const end = Date.now() + 10_000;
  while (readFileSync(file, "utf8") !== now && Date.now() < end) await new Promise((r) => setTimeout(r, 50));
  assert.equal(readFileSync(file, "utf8"), now);
  await until("the pages are laid out", (s) => s.laidOut);
});
