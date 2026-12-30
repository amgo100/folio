// Cameras in a presentation (SPEC §13.10): the audience's window shows the
// camera a slide names, which no other window of Studio may use, and none
// hears the microphone. The cameras are the ones Chromium makes up; what
// allows them is Studio's own permission handler.

import { after, before, test } from "node:test";
import assert from "node:assert/strict";

import { launch, missing } from "./harness.mjs";

const skip = missing() ?? false;
if (skip) console.log(`# skipped: ${skip}`);

let studio;
before(async () => {
  if (!skip) studio = await launch("camera", { switches: ["--use-fake-device-for-media-stream=device-count=2"] });
});
after(async () => { await studio?.close(); });

/** What a window is told when it asks for a camera or the microphone. */
const asks = (page, wanted) => page.evaluate(async (wanted) => {
  try {
    const stream = await navigator.mediaDevices.getUserMedia(wanted);
    for (const track of stream.getTracks()) track.stop();
    return "allowed";
  } catch (error) {
    return error.name;
  }
}, wanted);

test("the audience's window shows a slide's camera", { skip }, async () => {
  const { app, window, until } = studio;
  await until("the slides are laid out", (s) => s.laidOut, 90_000);
  assert.equal(await asks(window, { video: true }), "NotAllowedError");
  await window.locator("#present").click();
  const windowOf = (role) => app.windows().find((w) => w.url().includes(`role=${role}`));
  const deadline = Date.now() + 60_000;
  while (!windowOf("audience") || !windowOf("presenter")) {
    assert.ok(Date.now() < deadline, "no presentation windows");
    await new Promise((r) => setTimeout(r, 100));
  }
  const [audience, presenter] = [windowOf("audience"), windowOf("presenter")];
  const camera = audience.locator(".folio-camera");
  await camera.waitFor({ timeout: 60_000 });
  const shown = await audience.waitForFunction(() => {
    const view = document.getElementById("slide").shadowRoot.querySelector(".folio-camera");
    const video = view?.shadowRoot.querySelector("video");
    return video?.videoWidth > 0 && video.srcObject?.getVideoTracks()[0].label;
  }, null, { timeout: 30_000 });
  assert.equal(await shown.jsonValue(), "fake_device_1");
  assert.equal(await asks(audience, { audio: true }), "NotAllowedError");
  assert.equal(await presenter.locator(".folio-camera").count(), 0);
  // The next slide shows none until its step.
  await audience.keyboard.press("ArrowRight");
  await camera.waitFor({ state: "detached" });
  await presenter.keyboard.press("ArrowRight");
  await camera.waitFor();
});
