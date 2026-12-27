// Presentation mode end to end (#2044, D-2044-1): on
// `tests/corpus/longslides`, *Present* opens the windows, and the arrow keys
// and the mouse reach every page of a slide longer than its page, in both.

import { after, before, test } from "node:test";
import assert from "node:assert/strict";

import { launch, missing } from "./harness.mjs";

const skip = missing() ?? false;
if (skip) console.log(`# skipped: ${skip}`);

let studio;
before(async () => { if (!skip) studio = await launch("longslides"); });
after(async () => { await studio?.close(); });

/** A presentation window, once it shows a slide. */
async function windowOf(app, role) {
  // Polled: a window is announced before it has its address.
  let page;
  const deadline = Date.now() + 60_000;
  while (!(page = app.windows().find((w) => w.url().includes(`role=${role}`)))) {
    assert.ok(Date.now() < deadline, `no ${role} window: ${app.windows().map((w) => w.url())}`);
    await new Promise((r) => setTimeout(r, 100));
  }
  await page.waitForFunction(() => window.folioPresent?.window.state, null, { timeout: 60_000 });
  return page;
}

test("the keys reach every page of a long slide", { skip }, async () => {
  const { app, window, until } = studio;
  await until("the slides are laid out", (s) => s.laidOut, 90_000);
  await window.locator("#present").click();
  const [audience, presenter] = [await windowOf(app, "audience"), await windowOf(app, "presenter")];
  const at = (page, place) => page.waitForFunction((place) => {
    const now = window.folioPresent.window.state.state.place;
    return `${now.slide},${now.step},${now.part}` === place;
  }, place, { timeout: 30_000 });
  // What the audience sees, once it has painted something else than `before`.
  const picture = async (before = null) => {
    const handle = await audience.waitForFunction((before) => {
      const canvas = document.getElementById("slide").shadowRoot?.querySelector("folio-page")?.shadowRoot?.querySelector("canvas");
      const now = canvas?.width ? canvas.toDataURL() : null;
      return now && now !== before ? now : null;
    }, before, { timeout: 30_000 });
    return handle.jsonValue();
  };
  // The first two slides: the steps of the first page, then the second page.
  await at(audience, "0,1,0");
  let seen = await picture();
  for (const place of ["1,1,0", "1,2,0", "1,2,1", "2,1,0", "2,1,1"]) {
    await presenter.keyboard.press("ArrowRight");
    await at(presenter, place);
    await at(audience, place);
    seen = await picture(seen);
    if (place === "1,2,1") {
      assert.match(await presenter.locator("#place").textContent(), /^Slide 2 of 5, step 2 of 2, page 2 of 2/u);
    }
  }
  // The slider on the second page, dragged where the audience sees it.
  const value = () => audience.evaluate(() => {
    const element = window.folioPresent.window.state.state.elements.find((e) => "value" in e.values);
    return { value: element.values.value, rect: element.rect, hidden: element.hidden };
  });
  const slider = await value();
  assert.equal(slider.hidden, false);
  const { box, width } = await audience.evaluate(() => {
    const r = document.getElementById("slide").getBoundingClientRect();
    return { box: { x: r.x, y: r.y, width: r.width }, width: window.folioPresent.window.step.width };
  });
  const scale = box.width / width;
  const [x, y, w, h] = slider.rect;
  const point = (along) => [box.x + (x + w * along) * scale, box.y + (y + h / 2) * scale];
  await audience.mouse.move(...point(0.5));
  await audience.mouse.down();
  await audience.mouse.move(...point(0.99), { steps: 4 });
  await audience.mouse.up();
  await audience.waitForFunction((was) => window.folioPresent.window.state.state.elements
    .find((e) => "value" in e.values).values.value > was, slider.value, { timeout: 30_000 });
  await picture(seen);
  // The slider has the keyboard until Escape gives it back.
  await presenter.keyboard.press("Escape");
  await presenter.waitForFunction(() => window.folioPresent.window.state.state.elements.every((e) => !e.focused));
  // Back the same way, and End is the deck's last place.
  await presenter.keyboard.press("ArrowLeft");
  await at(audience, "2,1,0");
  await presenter.keyboard.press("ArrowLeft");
  await at(audience, "1,2,1");
  await presenter.keyboard.press("End");
  await at(audience, "4,1,0");
  await presenter.keyboard.press("ArrowLeft");
  await at(audience, "3,1,1");
  // Escape ends it, and the status bar no longer says that it runs (#2027).
  await until("the status says that it presents", (s) => s.status.startsWith("Presenting"));
  // The key closes the window it is pressed in, which may be before the press is answered.
  await presenter.keyboard.press("Escape").catch(() => {});
  await until("the status shows the document again", (s) => /^\S.*: \d+ pages?/u.test(s.status));
});
