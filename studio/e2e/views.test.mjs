// Compare and view modes, end to end (#1570): the acceptance exam compared
// with its mark scheme through the title bar's chip, each pane headed by
// its variant and page, scrolled together or apart, the source following a
// selection made beside; the Word outline in the centre; and the lesson's
// slides in the navigator's sorter with the step cards of the slide in view.

import { after, test } from "node:test";
import assert from "node:assert/strict";

import { launch, missing } from "./harness.mjs";

const skip = missing() ?? false;
if (skip) console.log(`# skipped: ${skip}`);

let studio;
after(async () => { await studio?.close(); });

/** Checks that the title bar holds all its controls in windows down to 1024px, none over another. */
async function fits({ app, window }, when) {
  const size = await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].getContentSize());
  const resize = (width) => app.evaluate(({ BrowserWindow }, [width, height]) =>
    BrowserWindow.getAllWindows()[0].setContentSize(width, height), [width, size[1]]);
  for (const width of [1760, 1540, 1539, 1460, 1459, 1366, 1320, 1319, 1240, 1239, 1160, 1159, 1100, 1024]) {
    await resize(width);
    // A screen may be smaller than the window asked for.
    await window.waitForFunction((width) => innerWidth <= width, width);
    const bar = await window.locator(".titlebar").evaluate((bar) => {
      const boxes = [...bar.children].filter((e) => e.getBoundingClientRect().width > 0)
        .map((e) => ({ id: e.id || e.className, ...e.getBoundingClientRect().toJSON() }));
      return { boxes, inside: innerWidth };
    });
    const last = bar.boxes.at(-1);
    assert.equal(last.id, "export");
    assert.ok(last.right <= bar.inside, `${when}, ${bar.inside}px: Export ends at ${last.right}`);
    bar.boxes.slice(1).forEach((box, i) =>
      assert.ok(box.left >= bar.boxes[i].right - 0.5, `${when}, ${bar.inside}px: ${box.id} over ${bar.boxes[i].id}`));
  }
  await app.evaluate(({ BrowserWindow }, size) => BrowserWindow.getAllWindows()[0].setContentSize(...size), size);
}

test("the exam is compared with its mark scheme, and its Word outline shown in the centre", { skip }, async () => {
  studio = await launch("acceptance");
  const { window, until } = studio;
  await window.locator("#compare").selectOption("markscheme");
  let s = await until("the mark scheme is laid out beside", (s) => s.compare?.laidOut && s.views.heads.length === 2
    && s.views.heads[1].startsWith("Mark scheme · page 1"), 90_000);
  // The variants by the words of the exam's roles (#1563).
  assert.equal(s.views.chip, "Paper with markscheme");
  assert.equal(s.views.heads[0], "Paper · page 1");
  assert.equal(s.views.heads[1], "Mark scheme · page 1 · editable");
  assert.ok(await window.getByRole("button", { name: "Stop comparing" }).isVisible());
  // Apart, each pane scrolls on its own.
  await window.getByRole("checkbox", { name: "Scroll together" }).uncheck();
  s = await until("the panes scroll apart", (s) => !s.views.together);
  await window.locator("#compare-editor").evaluate((e) => { e.scrollTop = e.scrollHeight; });
  s = await until("the pane beside shows a later page", (s) => !s.views.heads[1].startsWith("Mark scheme · page 1 "));
  assert.equal(s.views.heads[0], "Paper · page 1", "the exam stays where it was");
  // Each pane's scroll bar hides none of its page.
  for (const id of ["editor", "compare-editor"]) {
    const [inside, page] = await window.locator(`#${id}`).evaluate((e) =>
      [e.clientWidth, e.shadowRoot.querySelector("folio-page").getBoundingClientRect().width]);
    assert.ok(inside >= Math.floor(page), `#${id}: ${inside}px inside for a ${page}px page`);
  }
  await window.getByRole("checkbox", { name: "Scroll together" }).check();
  await until("the panes scroll together", (s) => s.views.together);
  // A selection made beside: the source follows it.
  const range = await window.evaluate(async () => {
    const studio = window.folioStudio;
    const text = studio.compare.session.text("main.fol");
    const at = new TextEncoder().encode(text.slice(0, text.indexOf("#question"))).length;
    document.getElementById("compare-editor").focus();
    // As a click there would: a selection the person makes beside.
    document.getElementById("compare-editor").dispatchEvent(new PointerEvent("pointerdown"));
    await studio.compare.session.select("main.fol", at, at + 9);
    return { start: at, end: at + 9 };
  });
  await window.waitForFunction((r) => {
    const now = window.folioStudio.session.range();
    return now && now.start === r.start && now.end === r.end;
  }, range);
  // The chip's close button ends it.
  await fits(studio, "comparing");
  await window.getByRole("button", { name: "Stop comparing" }).click();
  s = await until("the comparison ends", (s) => s.compare === null && s.views.chip === null);
  await fits(studio, "not comparing");

  // The Word outline in the centre, in place of the pages.
  const views = window.getByRole("radiogroup", { name: "View" });
  await views.getByRole("radio", { name: "Word outline" }).click();
  s = await until("the outline is in the centre", (s) => s.views.outlineInCentre && (s.outline?.paragraphs ?? 0) > 0, 60_000);
  assert.ok(await window.locator("#centre-outline #outline").isVisible());
  assert.ok(await window.locator("#pages").isHidden());
  await views.getByRole("radio", { name: "Pages" }).click();
  s = await until("the pages are back", (s) => !s.views.outlineInCentre && s.view === "pages");
  assert.ok(await window.locator("#pages").isVisible());
  assert.equal(await window.locator("#dock #outline").count(), 1, "the outline is back in its dock tab");
  await studio.close();
  studio = null;
});

test("the lesson's slides are in the sorter with the step cards of the slide in view", { skip }, async () => {
  studio = await launch("lesson");
  const { window, until } = studio;
  // Slides pressed before the deck's slides are known, as on a slow machine:
  // the sorter comes into view once they are.
  await window.evaluate(() => window.folioStudio.frame.setAvailable("navigator", "slides", false));
  await window.getByRole("radiogroup", { name: "View" }).getByRole("radio", { name: "Slides" }).click();
  await until("Slides is chosen", (s) => s.view === "slides");
  // Left again before then, the navigator stays as it is.
  const views = window.getByRole("radiogroup", { name: "View" });
  await views.getByRole("radio", { name: "Pages" }).click();
  await until("Pages is chosen", (s) => s.view === "pages");
  await window.evaluate(() => window.folioStudio.panels.steps.refresh());
  assert.notEqual(await window.evaluate(() => window.folioStudio.frame.selected("navigator")), "slides");
  await window.evaluate(() => window.folioStudio.frame.setAvailable("navigator", "slides", false));
  await views.getByRole("radio", { name: "Slides" }).click();
  await until("Slides is chosen", (s) => s.view === "slides");
  await window.evaluate(() => window.folioStudio.panels.steps.refresh());
  let s = await until("the sorter lists the slides", (s) => s.view === "slides" && s.views.sorter.slides >= 20
    && s.views.sorter.thumbs > 0, 90_000);
  assert.equal(s.views.sorter.selected, 0);
  assert.match(s.views.stepCards[0], /^Step 1 · showing$/u);
  // A slide chosen in the sorter comes into view, with its steps.
  const sorter = window.getByRole("listbox", { name: "Slides" });
  await sorter.getByRole("option").nth(4).click();
  s = await until("the fifth slide is in view", (s) => s.views.sorter.selected === 4);
  assert.ok(s.views.stepCards.length >= 1);
  // Arrow keys move along the sorter.
  await sorter.getByRole("option").nth(4).focus();
  await window.keyboard.press("ArrowDown");
  await until("the sixth slide is in view", (s) => s.views.sorter.selected === 5);
  await fits(studio, "a lesson");
  // Present starts on the slide in view.
  const from = await window.evaluate(() => window.folioStudio.presentFrom());
  assert.equal(from.slide, 5);
});
