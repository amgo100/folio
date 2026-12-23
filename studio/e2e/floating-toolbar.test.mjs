// The floating semantic toolbar, end to end (#1569): it stands beside the
// caret's line on the page, never over it; Alt+F10 moves the keyboard into
// it and Escape gives it back; it offers what fits the selection: a
// part's marks stepped, a selection's text actions, an image's width and
// alt text.

import { after, before, test } from "node:test";
import assert from "node:assert/strict";

import { launch, missing, steadyBox } from "./harness.mjs";

const skip = missing() ?? false;
if (skip) console.log(`# skipped: ${skip}`);

let studio;
before(async () => { if (!skip) studio = await launch("acceptance"); });
after(async () => { await studio?.close(); });

const bar = () => studio.window.getByRole("toolbar", { name: "Semantic toolbar" });
const key = (k) => bar().locator(`[data-key="${k}"]`);

/** Puts the caret before `text`, its line in view, where the toolbar shows, however small the screen. */
async function caretInView(text) {
  await studio.caretBefore(text);
  await studio.window.evaluate(() => {
    const line = document.getElementById("editor").selectionRect();
    const pages = document.getElementById("pages");
    pages.scrollTop += line.top - pages.getBoundingClientRect().top - 200;
  });
}

/** The toolbar's box and the caret's line, once the toolbar is placed. */
async function boxes() {
  const { window } = studio;
  await window.waitForFunction(() => !document.querySelector(".semantic")?.hidden);
  // Two frames: the placement waits for one.
  await window.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
  return window.evaluate(() => {
    const toolbar = document.querySelector(".semantic").getBoundingClientRect();
    const line = document.getElementById("editor").selectionRect();
    const plain = (r) => r && { left: r.left, top: r.top, right: r.right, bottom: r.bottom };
    return { toolbar: plain(toolbar), line: plain(line) };
  });
}

const overlap = (a, b) => a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top;

test("the toolbar stands beside the caret's line, and Alt+F10 and Escape move the keyboard", { skip }, async () => {
  const { window } = studio;
  await caretInView("Calculate her speed");
  await key("paragraph").waitFor();
  const { toolbar, line } = await boxes();
  assert.ok(line, "the caret has a line");
  assert.ok(!overlap(toolbar, line), `the toolbar ${JSON.stringify(toolbar)} covers the line ${JSON.stringify(line)}`);
  await window.keyboard.press("Alt+F10");
  await window.waitForFunction(() => document.activeElement?.id === "semantic");
  await window.keyboard.press("ArrowRight");
  await window.keyboard.press("Escape");
  await window.waitForFunction(() => document.activeElement?.id === "editor");
});

test("a toolbar that grows clears the line in the frame it grows in", { skip }, async () => {
  const { window } = studio;
  await caretInView("Calculate her speed");
  await key("paragraph").waitFor();
  await boxes();
  // The frame after the one it grew in, before anything else is placed.
  const [toolbar, line] = await window.evaluate(async () => {
    const frame = () => new Promise((done) => requestAnimationFrame(done));
    const box = document.querySelector(".semantic");
    await frame();
    box.style.minHeight = "130px";
    await frame();
    const plain = (r) => ({ left: r.left, top: r.top, right: r.right, bottom: r.bottom });
    const seen = [plain(box.getBoundingClientRect()), plain(document.getElementById("editor").selectionRect())];
    box.style.minHeight = "";
    return seen;
  });
  assert.ok(!overlap(toolbar, line), `the toolbar ${JSON.stringify(toolbar)} covers the line ${JSON.stringify(line)}`);
});

test("a part's marks are stepped from the toolbar, as one undo step", { skip }, async () => {
  const { window, until, state } = studio;
  const start = (await state()).text;
  await caretInView("Calculate her speed");
  await key("spin-up").waitFor();
  await key("spin-up").click();
  await until("the part's marks go up", (s) => s.text.includes("#part(marks: 3)[\n    Calculate her speed") && s.laidOut);
  await window.locator("#editor").focus();
  await window.keyboard.press("ControlOrMeta+KeyZ");
  await until("undo takes them back", (s) => s.text === start && s.laidOut);
});

test("a selection is offered text actions, not block kinds", { skip }, async () => {
  const { window, state } = studio;
  await caretInView("Calculate her speed");
  const text = (await state()).text;
  const at = new TextEncoder().encode(text.slice(0, text.indexOf("Calculate her speed"))).length;
  await window.evaluate(async (offset) => {
    const studio = window.folioStudio;
    await studio.session.select("main.fol", offset, offset + "Calculate".length);
    await studio.session.settled();
  }, at);
  await key("link").waitFor();
  await key("strong").waitFor();
  assert.equal(await key("paragraph").count(), 0);
  const { toolbar, line } = await boxes();
  assert.ok(!overlap(toolbar, line), "the toolbar leaves the selection clear");
});

test("an image is offered its width and its alt text", { skip }, async () => {
  const { window } = studio;
  await caretInView("image(\"assets/sledge.svg\"");
  await key("alt").waitFor();
  assert.equal(await key("alt").textContent(), "Alt text ✓");
  assert.equal(await key("resize").textContent(), "Width 70%");
  // The width asked for, and refused when it is not one.
  await key("resize").click();
  const dialog = window.locator("#ask");
  await dialog.waitFor();
  await dialog.locator("input").fill("wide");
  await dialog.locator("input").press("Enter");
  await window.waitForFunction(() => document.getElementById("status")?.textContent?.includes("is not a width"));
});

test("a tool pressed while the toolbar is drawn and placed again still has its click (#1880)", { skip }, async () => {
  const { window, until, state } = studio;
  const start = (await state()).text;
  await caretInView("Calculate her speed");
  await key("spin-up").waitFor();
  const before = (await boxes()).toolbar;
  await window.evaluate(() => window.folioStudio.panels.settled());
  const box = await steadyBox(key("spin-up"));
  await window.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await window.mouse.down();
  // The inspector answers again, which draws the toolbar, and the pages
  // scroll, which places it, before the button comes up.
  await window.evaluate(async () => {
    await window.folioStudio.panels.refreshAround();
    document.getElementById("semantic").model.changed();
    document.getElementById("pages").scrollTop += 60;
    for (let i = 0; i < 3; i++) await new Promise((done) => requestAnimationFrame(done));
  });
  assert.deepEqual(await key("spin-up").boundingBox(), box, "the tool stays under the pointer");
  await window.mouse.up();
  await until("the part's marks go up", (s) => s.text.includes("#part(marks: 3)[\n    Calculate her speed") && s.laidOut);
  // Let go, it follows the line again.
  await window.waitForFunction((top) => {
    const bar = document.querySelector(".semantic");
    return !bar.hidden && bar.getBoundingClientRect().top !== top;
  }, before.top);
  await window.locator("#editor").focus();
  await window.keyboard.press("ControlOrMeta+KeyZ");
  await until("undo takes them back", (s) => s.text === start && s.laidOut);
});
