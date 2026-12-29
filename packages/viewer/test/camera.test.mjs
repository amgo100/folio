// A camera's picture in @folio/viewer (`camera.ts`): which camera is shown,
// and in Chromium, with its made-up cameras, the picture, the choice shared
// by two windows, and the camera switched off. The browser part is skipped
// without Playwright. `npm run check` runs it after `tsc`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

import { chromium, serve } from "../../test/browser.mjs";

const dist = process.env.FOLIO_VIEWER_DIST ?? join(import.meta.dirname, "../dist");
const { cameraProblem, pickCamera } = await import(pathToFileURL(join(dist, "camera.js")).href);

const cameras = [
  { id: "a", label: "Integrated Webcam (0bda:5520)" },
  { id: "b", label: "USB Document Camera" },
];

test("the camera chosen by hand is shown, else the one named, else the first", () => {
  assert.equal(pickCamera(cameras, null, null).id, "a");
  assert.equal(pickCamera(cameras, "document camera", null).id, "b");
  assert.equal(pickCamera(cameras, "document camera", cameras[0]).id, "a");
  // Another window may know the same camera by another id.
  assert.equal(pickCamera(cameras, null, { id: "x", label: "USB Document Camera" }).id, "b");
  // One chosen earlier and no longer there does not count.
  assert.equal(pickCamera(cameras, "document camera", { id: "c", label: "Phone" }).id, "b");
  assert.equal(pickCamera([], null, null), null);
});

test("another camera does not stand in for a named one that is missing", () => {
  assert.equal(pickCamera(cameras, "microscope", null), null);
});

test("each failure has words of its own", () => {
  assert.match(cameraProblem({ name: "NotAllowedError" }), /may not use/);
  assert.match(cameraProblem({ name: "NotFoundError" }), /No camera/);
  assert.match(cameraProblem({ name: "NotReadableError" }), /Another program/);
  assert.match(cameraProblem(new Error("?")), /could not be started/);
});

// The policy `folio present` serves its pages with, which a camera must work under.
const page = `<!doctype html><meta http-equiv="Content-Security-Policy"
  content="default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'">
<body><script type="module" src="/test/camera-page.mjs"></script>`;

async function open(options, use) {
  const server = await serve(page, { viewer: dist, test: import.meta.dirname });
  const browser = await chromium.launch({ args: options.args });
  try {
    const context = await browser.newContext();
    const url = `http://127.0.0.1:${server.address().port}/`;
    const window = async () => {
      const tab = await context.newPage();
      const errors = [];
      tab.on("console", (m) => { if (m.type() === "error" && !/404/.test(m.text())) errors.push(m.text()); });
      tab.on("pageerror", (e) => errors.push(String(e)));
      await tab.goto(url);
      await tab.waitForFunction(() => window.view);
      return { tab, errors };
    };
    await use(window);
  } finally {
    await browser.close();
    server.close();
  }
}

const FAKE = ["--use-fake-device-for-media-stream=device-count=2", "--use-fake-ui-for-media-stream"];
const playing = (tab) => tab.waitForFunction(() => {
  const video = view.element.shadowRoot.querySelector("video");
  return video.srcObject && video.videoWidth > 0 && view.notice === null;
});

test("a camera plays, both windows show the one chosen, and it stops", { skip: !chromium }, async () => {
  await open({ args: FAKE }, async (window) => {
    const [one, two] = [await window(), await window()];
    for (const { tab } of [one, two]) {
      await tab.evaluate(() => view.update({ device: null, mirror: true, fit: "cover", alt: "The bench" }));
      await playing(tab);
    }
    const first = await one.tab.evaluate(() => view.camera);
    assert.equal(await two.tab.evaluate(() => view.camera), first);
    assert.equal(await one.tab.getByRole("img", { name: "The bench" }).count(), 1);

    // The other camera, chosen in one window, comes to both; the press and
    // the keys on the control do not reach the page.
    const select = one.tab.getByRole("combobox", { name: "Camera" });
    const other = await select.locator("option").evaluateAll((all) => all.find((o) => !o.selected).textContent);
    await select.selectOption({ label: other });
    for (const { tab } of [one, two]) await tab.waitForFunction((name) => view.camera === name, other);
    await select.press("ArrowDown");
    assert.deepEqual(await one.tab.evaluate(() => reached), []);

    // Paused and disposed, no track is left running.
    for (const off of ["pause", "dispose"]) {
      await playing(one.tab);
      const state = await one.tab.evaluate((off) => {
        const [track] = view.element.shadowRoot.querySelector("video").srcObject.getTracks();
        view[off](true);
        return track.readyState;
      }, off);
      assert.equal(state, "ended", off);
      if (off === "pause") await one.tab.evaluate(() => view.pause(false));
    }
    assert.deepEqual([...one.errors, ...two.errors], []);
  });
});

test("a named camera that is missing is said, with the others to choose from", { skip: !chromium }, async () => {
  await open({ args: FAKE }, async (window) => {
    const { tab } = await window();
    await tab.evaluate(() => view.update({ device: "microscope", mirror: false, fit: "contain", alt: "" }));
    await tab.waitForFunction(() => /No camera named “microscope”/.test(view.notice ?? ""));
    assert.equal(await tab.evaluate(() => view.camera), null);
    const select = tab.getByRole("combobox", { name: "Camera" });
    assert.equal(await select.locator("option").count(), 3);
    await select.selectOption({ index: 1 });
    await playing(tab);
  });
});

test("a refused camera says so", { skip: !chromium }, async () => {
  await open({ args: FAKE }, async (window) => {
    const { tab } = await window();
    // Headless Chromium has no prompt to refuse.
    await tab.evaluate(() => {
      navigator.mediaDevices.getUserMedia = () => Promise.reject(new DOMException("", "NotAllowedError"));
      view.update({ device: null, mirror: false, fit: "cover", alt: "" });
    });
    await tab.waitForFunction(() => /may not use the camera/.test(view.notice ?? ""));
    assert.equal(await tab.getByRole("button", { name: "Try again" }).isVisible(), true);
  });
});
