// The window's frame, end to end (#1567): the navigator, the panels and
// the dock as tabs, moved by the keyboard as WAI-ARIA's tabs pattern
// moves them, sized by their splitters, the dock opened and closed by
// Ctrl+`, and the layout kept for the project when the window opens again.

import { after, before, test } from "node:test";
import assert from "node:assert/strict";

import { launch, missing } from "./harness.mjs";

const skip = missing() ?? false;
if (skip) console.log(`# skipped: ${skip}`);

let studio;
before(async () => { if (!skip) studio = await launch("acceptance"); });
after(async () => { await studio?.close(); });

test("the panels' tabs move by arrow keys and show one panel", { skip }, async () => {
  const { window } = studio;
  const panels = window.getByRole("complementary", { name: "Selection" });
  const tabs = panels.getByRole("tablist", { name: "Selection panels" });
  const element = tabs.getByRole("tab", { name: "Element" });
  assert.equal(await element.getAttribute("aria-selected"), "true");
  assert.ok(await window.locator("#inspector").isVisible());
  // A tab's arrow keys choose the next tab and show its panel.
  await element.focus();
  await window.keyboard.press("ArrowRight");
  const style = tabs.getByRole("tab", { name: "Style" });
  assert.equal(await style.getAttribute("aria-selected"), "true");
  assert.ok(await style.evaluate((b) => b === document.activeElement));
  assert.ok(await window.locator("#style-editor").isVisible());
  assert.ok(await window.locator("#inspector").isHidden());
  // A deck's Steps tab is not offered for a paper.
  assert.equal(await tabs.getByRole("tab", { name: "Steps" }).count(), 0);
  await window.keyboard.press("End");
  assert.equal(await tabs.getByRole("tab", { name: "Comments" }).getAttribute("aria-selected"), "true");
  await window.keyboard.press("Home");
  assert.equal(await element.getAttribute("aria-selected"), "true");
});

test("Ctrl+` closes and opens the dock, the keyboard going to its source", { skip }, async () => {
  const { window } = studio;
  const dock = window.getByRole("region", { name: "Source and problems" });
  assert.ok(await window.locator("#source").isVisible());
  await window.locator("#editor").focus();
  await window.keyboard.press("ControlOrMeta+Backquote");
  assert.ok(await window.locator("#source").isHidden());
  assert.equal(await dock.getByRole("button", { name: "Show the dock" }).getAttribute("aria-expanded"), "false");
  await window.keyboard.press("ControlOrMeta+Backquote");
  assert.ok(await window.locator("#source").isVisible());
  await window.waitForFunction(() => document.getElementById("source").contains(document.activeElement)
    || document.getElementById("source").shadowRoot?.activeElement !== null);
});

test("the Word outline shows in the centre or in its dock tab", { skip }, async () => {
  const { window } = studio;
  const views = window.getByRole("radiogroup", { name: "View" });
  const dock = window.getByRole("tablist", { name: "Dock panels" });
  // The view chosen in the title bar shows the outline in the centre
  // (#1570), and the dock does not offer it twice.
  await views.getByRole("radio", { name: "Word outline" }).click();
  await window.waitForFunction(() => document.body.classList.contains("view-outline"));
  assert.equal(await dock.getByRole("tab", { name: "Word outline" }).count(), 0);
  // Back to the pages: the dock's tab shows it beside them.
  await views.getByRole("radio", { name: "Pages" }).click();
  await dock.getByRole("tab", { name: "Word outline" }).click();
  await window.locator("#dock #outline").waitFor({ state: "visible", timeout: 30_000 });
  assert.equal(await views.getByRole("radio", { name: "Pages" }).getAttribute("aria-checked"), "true");
  await dock.getByRole("tab", { name: "Source" }).click();
});

test("the status bar's problems open the dock's Problems tab", { skip }, async () => {
  const { window } = studio;
  await window.locator("#problems").click();
  const tab = window.getByRole("tab", { name: /Problems/u });
  assert.equal(await tab.getAttribute("aria-selected"), "true");
  assert.ok(await window.locator("#diagnostics").isVisible());
  await window.getByRole("tab", { name: "Source" }).click();
});

test("a splitter sizes its region by the keyboard, and the layout is kept", { skip }, async () => {
  const { window, until } = studio;
  const splitter = window.getByRole("separator", { name: "Width of the navigator" });
  const before = Number(await splitter.getAttribute("aria-valuenow"));
  await splitter.focus();
  await window.keyboard.press("ArrowRight");
  await window.keyboard.press("ArrowRight");
  const after = Number(await splitter.getAttribute("aria-valuenow"));
  assert.equal(after, before + 32);
  const width = await window.locator("#navigator").evaluate((n) => n.getBoundingClientRect().width);
  assert.equal(Math.round(width), after);
  // The panels collapsed and the Comments tab chosen: the window opened
  // again on the project shows them so.
  await window.getByRole("tab", { name: "Comments" }).click();
  await window.getByRole("button", { name: "Hide the panels" }).click();
  await window.reload();
  await until("the pages are laid out again", (s) => s.laidOut && s.pages > 0, 90_000);
  assert.equal(await window.getByRole("separator", { name: "Width of the navigator" }).getAttribute("aria-valuenow"),
    String(after));
  assert.equal(await window.getByRole("button", { name: "Show the panels" }).getAttribute("aria-expanded"), "false");
  await window.getByRole("button", { name: "Show the panels" }).click();
  assert.equal(await window.getByRole("tab", { name: "Comments" }).getAttribute("aria-selected"), "true");
});
