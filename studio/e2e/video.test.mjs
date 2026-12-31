// Online videos in a presentation (SPEC §13.10): the audience's window shows
// the site's player over its slide, though no other page of Studio reaches
// the web, and the presenter's window plays it. The sites' players are
// stand-ins (`packages/test/players.mjs`).

import { after, before, test } from "node:test";
import assert from "node:assert/strict";

import { fakePlayers } from "../../packages/test/players.mjs";
import { launch, missing } from "./harness.mjs";

const skip = missing() ?? false;
if (skip) console.log(`# skipped: ${skip}`);

let studio;
before(async () => { if (!skip) studio = await launch("video"); });
after(async () => { await studio?.close(); });

test("the audience's window plays a slide's video", { skip }, async () => {
  const { app, window, until } = studio;
  await until("the slides are laid out", (s) => s.laidOut, 90_000);
  const { asked, player } = await fakePlayers({ frames: () => audience.frames() }, app.context());
  let audience;
  let presenter;
  const windowOf = (role) => app.windows().find((w) => w.url().includes(`role=${role}`));
  await window.locator("#present").click();
  const deadline = Date.now() + 60_000;
  while (!(audience = windowOf("audience")) || !(presenter = windowOf("presenter"))) {
    assert.ok(Date.now() < deadline, "no presentation windows");
    await new Promise((r) => setTimeout(r, 100));
  }
  const states = (page, words) => page.waitForFunction((words) =>
    window.folioPresent?.window.state?.state.elements[0]?.states.join(" ") === words, words, { timeout: 30_000 });
  await states(presenter, "");
  const frame = audience.locator("iframe");
  await frame.waitFor({ state: "visible", timeout: 30_000 });
  const youtube = player("aqz-KE-bpKQ");
  // A press on the still picture in the presenter's window plays it.
  assert.equal(await presenter.locator("iframe").count(), 0);
  const { rect, width } = await presenter.evaluate(() => {
    const { state, step } = window.folioPresent.window;
    return { rect: state.state.elements[0].rect, width: step.width };
  });
  const slide = await presenter.locator("#current").boundingBox();
  const scale = slide.width / width;
  await presenter.mouse.click(slide.x + (rect[0] + rect[2] / 2) * scale, slide.y + (rect[1] + rect[3] / 2) * scale);
  await youtube.until(true);
  await states(presenter, "playing");
  // K pauses it and plays it on, in either window.
  await presenter.keyboard.press("k");
  await youtube.until(false);
  await states(presenter, "paused");
  await audience.keyboard.press("k");
  await youtube.until(true);
  await states(presenter, "playing");
  // A press in the player pauses it, which the presenter's window hears.
  await frame.click();
  await states(presenter, "paused");
  // The keys stay with the deck.
  await audience.keyboard.press("ArrowRight");
  await audience.waitForFunction(() => window.folioPresent.window.state.state.place.slide === 1);
  const vimeo = player("22439234");
  await audience.waitForFunction(() =>
    document.getElementById("slide").shadowRoot.querySelector("iframe")?.src.includes("vimeo"));
  assert.equal(youtube.there, false);
  await presenter.keyboard.press("ArrowRight");
  await vimeo.until(true);
  await states(audience, "playing");
  assert.deepEqual(asked.map(({ url }) => new URL(url).host), ["www.youtube-nocookie.com", "player.vimeo.com"]);
});
