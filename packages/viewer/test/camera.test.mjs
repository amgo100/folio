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
  // One chosen while the named one was missing gives way to it.
  const standIn = { ...cameras[0], standIn: true };
  assert.equal(pickCamera(cameras, "document camera", standIn).id, "b");
  assert.equal(pickCamera(cameras, "microscope", standIn).id, "a");
});

test("another camera does not stand in for a named one that is missing", () => {
  assert.equal(pickCamera(cameras, "microscope", null), null);
  assert.equal(pickCamera(cameras, null, { id: "c", label: "Phone" }), null);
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
      await tab.waitForFunction(() => window.show);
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
      await tab.evaluate(() => show({ device: null, mirror: true, crop: true, alt: "The bench" }));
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
    await select.press("b");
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
    await tab.evaluate(() => show({ device: "microscope", mirror: false, crop: false, alt: "" }));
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
      show({ device: null, mirror: false, crop: true, alt: "" });
    });
    await tab.waitForFunction(() => /may not use the camera/.test(view.notice ?? ""));
    assert.equal(await tab.getByRole("button", { name: "Try again" }).isVisible(), true);
  });
});

test("a busy first camera does not keep back the one named", { skip: !chromium }, async () => {
  await open({ args: FAKE }, async (window) => {
    const { tab } = await window();
    // The names come with the permission, which the busy camera's opening gives.
    await tab.evaluate(() => {
      const media = navigator.mediaDevices;
      const [list, get] = [media.enumerateDevices.bind(media), media.getUserMedia.bind(media)];
      let asked = false;
      media.enumerateDevices = async () => asked ? list() : [{ kind: "videoinput", deviceId: "", label: "" }];
      media.getUserMedia = async (wanted) => {
        if (wanted.video.deviceId) return get(wanted);
        for (const track of (await get(wanted)).getTracks()) track.stop();
        asked = true;
        throw new DOMException("", "NotReadableError");
      };
      show({ device: "fake_device_1", mirror: false, crop: true, alt: "" });
    });
    await playing(tab);
    assert.match(await tab.evaluate(() => view.camera), /fake_device_1/);
  });
});

test("the camera picked in the browser's prompt is kept", { skip: !chromium }, async () => {
  await open({ args: FAKE }, async (window) => {
    const { tab } = await window();
    // A prompt that gives the second camera, as Firefox's can.
    await tab.evaluate(async () => {
      const media = navigator.mediaDevices;
      const [list, get] = [media.enumerateDevices.bind(media), media.getUserMedia.bind(media)];
      for (const track of (await get({ video: true })).getTracks()) track.stop();
      const [, second] = (await list()).filter((d) => d.kind === "videoinput");
      let asked = false;
      media.enumerateDevices = async () => asked ? list() : [{ kind: "videoinput", deviceId: "", label: "" }];
      media.getUserMedia = async (wanted) => {
        asked = true;
        return get(wanted.video.deviceId ? wanted : { video: { deviceId: { exact: second.deviceId } } });
      };
      show({ device: null, mirror: false, crop: true, alt: "" });
      window.second = second.label;
    });
    await playing(tab);
    assert.equal(await tab.evaluate(() => view.camera === window.second), true);
  });
});

test("two cameras on a slide keep a choice each", { skip: !chromium }, async () => {
  await open({ args: FAKE }, async (window) => {
    const { tab } = await window();
    const both = () => tab.evaluate(() => {
      const fields = { device: null, mirror: false, crop: true, alt: "" };
      show(fields);
      window.other = view;
      show(fields);
    });
    await both();
    await playing(tab);
    await tab.waitForFunction(() => other.camera && other.camera === view.camera);
    const select = tab.getByRole("combobox", { name: "Camera" }).nth(1);
    const wanted = await select.locator("option").evaluateAll((all) => all.find((o) => !o.selected).textContent);
    await select.selectOption({ label: wanted });
    await tab.waitForFunction((name) => view.camera === name, wanted);
    // The slide left and come back to.
    await tab.evaluate(() => { for (const v of [other, view]) { v.dispose(); v.element.remove(); } });
    await both();
    await tab.waitForFunction((name) => view.camera === name && other.camera && other.camera !== name, wanted);
  });
});

test("a camera that drops out is not swapped for another, and comes back", { skip: !chromium }, async () => {
  await open({ args: FAKE }, async (window) => {
    const { tab } = await window();
    await tab.evaluate(() => show({ device: null, mirror: false, crop: true, alt: "" }));
    await playing(tab);
    const shown = await tab.evaluate(() => {
      const media = navigator.mediaDevices;
      const list = media.enumerateDevices.bind(media);
      const name = view.camera;
      window.unplugged = true;
      media.enumerateDevices = async () => (await list()).filter((d) => !window.unplugged || d.label !== name);
      const [track] = view.element.shadowRoot.querySelector("video").srcObject.getTracks();
      // The list changes first, then the track ends.
      media.dispatchEvent(new Event("devicechange"));
      track.stop();
      track.dispatchEvent(new Event("ended"));
      return name;
    });
    await tab.waitForFunction((name) => view.notice === `No camera named “${name}” is connected.`, shown);
    assert.equal(await tab.getByRole("combobox", { name: "Camera" }).locator("option").count(), 2);
    await tab.evaluate(() => {
      window.unplugged = false;
      navigator.mediaDevices.dispatchEvent(new Event("devicechange"));
    });
    await playing(tab);
    assert.equal(await tab.evaluate(() => view.camera), shown);
  });
});

test("the keys are the deck's again once the list closes unchanged", { skip: !chromium }, async () => {
  await open({ args: FAKE }, async (window) => {
    const { tab } = await window();
    await tab.evaluate(() => show({ device: null, mirror: false, crop: true, alt: "" }));
    await playing(tab);
    const select = tab.getByRole("combobox", { name: "Camera" });
    await select.click();
    await tab.waitForFunction(() => view.element.shadowRoot.querySelector("select").matches(":open"));
    await tab.keyboard.press("Enter");
    await tab.waitForFunction(() => !view.element.shadowRoot.querySelector("select").matches(":open"));
    await tab.keyboard.press("Space");
    assert.deepEqual(await tab.evaluate(() => reached), ["keydown"]);
  });
});
