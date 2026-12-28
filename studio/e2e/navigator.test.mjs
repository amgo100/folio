// The navigator's Outline and Files tabs, end to end (#1568): the
// paper's questions and parts listed from the core's outline, the entry
// the caret is in followed, an entry chosen to go to it, a question moved
// past the next by Alt+Down as one undo step, and files made, renamed and
// deleted through the store.

import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { rm, writeFile } from "node:fs/promises";
import { join } from "node:path";

import { launch, missing, steadyBox } from "./harness.mjs";

const skip = missing() ?? false;
if (skip) console.log(`# skipped: ${skip}`);

let studio;
before(async () => { if (!skip) studio = await launch("acceptance"); });
after(async () => { await studio?.close(); });

/** Has the window keep every message its status bar shows, in `window.said`. */
const hear = (window) => window.evaluate(() => {
  const status = document.getElementById("status");
  window.hearing?.disconnect();
  window.said = [];
  window.hearing = new MutationObserver((records) => {
    for (const r of records) for (const n of r.addedNodes) window.said.push(n.textContent);
  });
  window.hearing.observe(status, { childList: true });
});
/** Waits until a message with `text` was shown, even if another followed it. */
const heard = (window, text) => window.waitForFunction((t) => window.said.some((m) => m.includes(t)), text);

const entries = () => studio.window.locator("#doc-outline [role=treeitem]");

test("the outline lists the questions and parts and goes to one", { skip }, async () => {
  const { window } = studio;
  await window.getByRole("tab", { name: "Outline", exact: true }).click();
  await window.waitForFunction(() => document.querySelectorAll("#doc-outline [role=treeitem]").length > 30);
  const tree = window.getByRole("tree", { name: "Outline" });
  const first = tree.getByRole("treeitem").first();
  assert.match(await first.textContent(), /^1A cyclist rides/u);
  assert.equal(await first.getAttribute("aria-level"), "1");
  assert.equal(await tree.getByRole("treeitem").nth(1).getAttribute("aria-level"), "2");
  // Question 3, chosen by the keyboard, takes the caret to its page.
  const third = tree.getByRole("treeitem", { name: /^3 A child pulls/u });
  await third.focus();
  await window.keyboard.press("Enter");
  await window.waitForFunction(() =>
    document.querySelector("#doc-outline [aria-current=location]")?.textContent?.includes("A child pulls"));
  assert.ok(await window.evaluate(() => document.getElementById("editor").contains(document.activeElement)
    || document.activeElement === document.getElementById("editor")));
});

test("Alt+Down moves a question past the next, and undo puts it back", { skip }, async () => {
  const { window, state, until } = studio;
  const before = (await state()).text;
  const tree = window.getByRole("tree", { name: "Outline" });
  const first = tree.getByRole("treeitem", { name: /^1 A cyclist rides/u });
  await first.focus();
  await window.keyboard.press("Alt+ArrowDown");
  const moved = await until("the first question moved", (s) => s.text !== before);
  assert.ok(moved.text.indexOf("A ball is kicked") < moved.text.indexOf("A cyclist rides"));
  // The outline is read again from the new pages.
  await window.waitForFunction(() =>
    document.querySelector("#doc-outline [role=treeitem]")?.textContent?.includes("A ball is kicked"));
  // The focus followed the moved question to its new place.
  await window.waitForFunction(() => document.activeElement?.closest("#doc-outline")
    && document.activeElement.textContent?.includes("A cyclist rides"));
  await window.locator("#editor").focus();
  await window.keyboard.press("ControlOrMeta+z");
  await until("undo puts it back", (s) => s.text === before);
});

test("an entry and a file pressed while their lists are made again still have their click (#1880)", { skip }, async () => {
  const { window } = studio;
  /** Presses `item`, has `again` make its list again, and lets go. */
  const pressed = async (item, again) => {
    const box = await steadyBox(item);
    await window.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    await window.mouse.down();
    await again();
    await window.mouse.up();
  };
  await window.getByRole("tab", { name: "Outline", exact: true }).click();
  const tree = window.getByRole("tree", { name: "Outline" });
  await pressed(tree.getByRole("treeitem", { name: /^2 A ball is kicked/u }), () =>
    window.evaluate(() => window.folioStudio.docOutline.refresh()));
  await window.waitForFunction(() =>
    document.querySelector("#doc-outline [aria-current=location]")?.textContent?.includes("A ball is kicked"));
  // An entry dragged stays the one dragged until it is dropped: here back
  // where it was, which moves nothing.
  const entry = tree.getByRole("treeitem", { name: /^2 A ball is kicked/u });
  const at = await steadyBox(entry);
  await window.evaluate(() => {
    window.dragged = null;
    window.addEventListener("dragstart", (e) => { window.dragged = e.target.closest("[role=treeitem]"); }, { once: true, capture: true });
  });
  await window.mouse.move(at.x + 20, at.y + at.height / 2);
  await window.mouse.down();
  await window.mouse.move(at.x + 40, at.y + at.height / 2, { steps: 5 });
  await window.waitForFunction(() => window.dragged !== null);
  assert.ok(await window.evaluate(async () => {
    await window.folioStudio.docOutline.refresh();
    return window.dragged.isConnected;
  }), "the entry dragged stays");
  await window.mouse.up();
  await window.waitForFunction(() => !window.dragged.isConnected);
  await window.getByRole("tab", { name: "Files" }).click();
  const files = window.getByRole("tree", { name: "Project files" });
  await window.waitForFunction(() => document.querySelectorAll("#files .files-item").length > 0);
  const main = files.getByRole("treeitem", { name: /main\.fol/u });
  const sheet = files.getByRole("treeitem", { name: /\.fsty$/u }).first();
  const name = await sheet.getAttribute("title");
  await pressed(sheet, () => window.evaluate(() => window.folioStudio.files.refresh()));
  await window.waitForFunction((n) => document.getElementById("source-path")?.textContent === n, name);
  await main.click();
  await window.waitForFunction(() => document.getElementById("source-path")?.textContent === "main.fol");
});

test("files are listed by kind, made, renamed and deleted", { skip }, async () => {
  const { window, root } = studio;
  await window.getByRole("tab", { name: "Files" }).click();
  const tree = window.getByRole("tree", { name: "Project files" });
  await window.waitForFunction(() => document.querySelectorAll("#files .files-item").length > 0);
  await hear(window);
  const main = tree.getByRole("treeitem", { name: /main\.fol/u });
  assert.match(await main.textContent(), /entry/u);
  assert.ok(await tree.getByRole("treeitem", { name: "Stylesheets" }).count() === 1);
  // A new stylesheet, named in the dialog.
  await window.getByRole("button", { name: "+ Stylesheet" }).click();
  const dialog = window.locator("#ask");
  await dialog.locator("input").fill("styles/extra.fsty");
  await dialog.getByRole("button", { name: "OK" }).click();
  await window.waitForFunction(() => [...document.querySelectorAll("#files .files-item")]
    .some((i) => i.dataset.path === "styles/extra.fsty"));
  await waitFor(() => existsSync(join(root, "styles/extra.fsty")));
  await window.waitForFunction(() => document.getElementById("source-path")?.textContent === "styles/extra.fsty");
  await heard(window, "Made styles/extra.fsty");
  // Renamed by F2, the source pane following it.
  const extra = tree.locator("[data-path='styles/extra.fsty']");
  await extra.focus();
  await window.keyboard.press("F2");
  await dialog.locator("input").fill("styles/more.fsty");
  await dialog.getByRole("button", { name: "OK" }).click();
  await waitFor(() => existsSync(join(root, "styles/more.fsty")) && !existsSync(join(root, "styles/extra.fsty")));
  await window.waitForFunction(() => document.getElementById("source-path")?.textContent === "styles/more.fsty");
  await heard(window, "Renamed styles/extra.fsty to styles/more.fsty");
  // Deleted, once confirmed.
  await tree.locator("[data-path='styles/more.fsty']").focus();
  await window.keyboard.press("Delete");
  await dialog.getByRole("button", { name: "Delete" }).click();
  await waitFor(() => !existsSync(join(root, "styles/more.fsty")));
  await window.waitForFunction(() => ![...document.querySelectorAll("#files .files-item")]
    .some((i) => i.dataset.path?.startsWith("styles/m")));
  await window.waitForFunction(() => document.getElementById("source-path")?.textContent === "main.fol");
  await heard(window, "Deleted styles/more.fsty.");
  assert.ok(!await window.evaluate(() => window.said.some((m) => /removed from disk/u.test(m))));
  // The entry file is not deleted.
  await main.focus();
  await window.keyboard.press("Delete");
  await dialog.getByRole("button", { name: "Delete" }).click();
  await heard(window, "entry file");
  assert.ok(existsSync(join(root, "main.fol")));
});

test("a step of the Files tab that ends late does not cover a newer message (#1930)", { skip }, async () => {
  const { window, root } = studio;
  await window.getByRole("tab", { name: "Files" }).click();
  const tree = window.getByRole("tree", { name: "Project files" });
  const dialog = window.locator("#ask");
  const listed = (path, there) => window.waitForFunction(([p, want]) => want
    === [...document.querySelectorAll("#files .files-item")].some((i) => i.dataset.path === p), [path, there]);
  /**
   * Runs `step`, whose end waits for the list, and has the entry file's
   * deletion refused before it ends; answers what was said from the refusal on.
   */
  const late = async (step) => {
    await hear(window);
    await window.evaluate(() => {
      const { files } = window.folioStudio;
      window.ended = false;
      const held = new Promise((r) => { window.release = r; });
      files.refresh = async (...args) => {
        delete files.refresh;
        await held;
        await files.refresh(...args);
        // Past the step's own end, which waits for this call.
        setTimeout(() => { window.ended = true; }, 0);
      };
    });
    await step();
    await tree.locator("[data-path='main.fol']").focus();
    await window.keyboard.press("Delete");
    await dialog.getByRole("button", { name: "Delete" }).click();
    await heard(window, "entry file");
    await window.evaluate(() => window.release());
    await window.waitForFunction(() => window.ended);
    return window.evaluate(() => window.said.slice(window.said.findIndex((m) => m.includes("entry file")) + 1));
  };
  const made = await late(async () => {
    await window.getByRole("button", { name: "+ Stylesheet" }).click();
    await dialog.locator("input").fill("styles/late.fsty");
    await dialog.getByRole("button", { name: "OK" }).click();
    await listed("styles/late.fsty", true);
  });
  assert.ok(!made.some((m) => m.startsWith("Made")), made.join("\n"));
  await window.waitForFunction(() => document.getElementById("source-path")?.textContent === "styles/late.fsty");
  const renamed = await late(async () => {
    await tree.locator("[data-path='styles/late.fsty']").focus();
    await window.keyboard.press("F2");
    await dialog.locator("input").fill("styles/later.fsty");
    await dialog.getByRole("button", { name: "OK" }).click();
    await listed("styles/later.fsty", true);
  });
  assert.ok(!renamed.some((m) => m.startsWith("Renamed")), renamed.join("\n"));
  const deleted = await late(async () => {
    await tree.locator("[data-path='styles/later.fsty']").focus();
    await window.keyboard.press("Delete");
    await dialog.getByRole("button", { name: "Delete" }).click();
    await listed("styles/later.fsty", false);
  });
  assert.ok(!deleted.some((m) => m.startsWith("Deleted")), deleted.join("\n"));
  assert.ok(!existsSync(join(root, "styles/later.fsty")));
});

test("files made and deleted outside Studio come into the list and leave it", { skip }, async () => {
  const { window, root } = studio;
  await window.getByRole("tab", { name: "Files" }).click();
  const listed = (there) => window.waitForFunction((want) => want
    === [...document.querySelectorAll("#files .files-item")].some((i) => i.dataset.path === "outside.csv"), there);
  // Focused without a click or a key, which the list hears of.
  await window.locator("#files [data-path='folio.toml']").focus();
  await writeFile(join(root, "outside.csv"), "a,b\n1,2\n");
  await listed(true);
  // No buffer holds the file, so nothing else tells the window it went.
  await rm(join(root, "outside.csv"));
  await listed(false);
  // The list was made again twice, and the focus is where it was.
  assert.equal(await window.evaluate(() => document.activeElement?.dataset.path), "folio.toml");
});

async function waitFor(test, ms = 10_000) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (test()) return;
    await new Promise((r) => setTimeout(r, 50));
  }
  throw new Error("timed out");
}
