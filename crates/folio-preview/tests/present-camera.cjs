// Shows the cameras of `folio present`'s audience view in Chromium (SPEC
// §13.10):
//
//     node present-camera.cjs <the presentation's URL with its token> <the presenter view's URL>
//
// The deck is `tests/corpus/camera`, and the cameras are the two Chromium
// makes up. It checks that the camera named is shown over its box, that it
// is off on a blank screen, on a step without it and on another slide, that
// the keys stay with the deck, and that the presenter's view turns none on.
// It exits with 1 and a message on standard error when a check fails. Needs
// Node.js with Playwright and Chromium.
'use strict';

const assert = require('node:assert/strict');
const { chromium } = require('playwright');

// Notes every camera opened, to count those that are on.
const count = () => {
  window.tracks = [];
  const media = navigator.mediaDevices;
  const open = media.getUserMedia.bind(media);
  media.getUserMedia = async (wanted) => {
    if (wanted.audio) throw new Error('the microphone was asked for');
    const stream = await open(wanted);
    window.tracks.push(...stream.getTracks());
    return stream;
  };
  window.on = () => window.tracks.filter((t) => t.readyState === 'live').map((t) => t.label);
};

async function main() {
  const [url, presenterUrl] = process.argv.slice(2);
  const browser = await chromium.launch({
    args: ['--use-fake-device-for-media-stream=device-count=2', '--use-fake-ui-for-media-stream'],
  });
  const problems = [];
  try {
    const page = await browser.newPage({ viewport: { width: 1280, height: 720 } });
    page.setDefaultTimeout(20000);
    page.on('pageerror', (e) => problems.push(String(e)));
    page.on('console', (m) => m.type() === 'error' && problems.push(m.text()));
    await page.addInitScript(count);
    await page.goto(url);
    const shows = (name) => page.waitForFunction((name) => {
      const video = document.querySelector('.folio-camera')?.shadowRoot.querySelector('video');
      return video?.videoWidth > 0 && String(window.on()) === name;
    }, name);
    const off = () => page.waitForFunction(() => window.on().length === 0);
    const goes = (to) => page.waitForFunction((p) => `${at.slide}.${at.step}` === p, to);

    await shows('fake_device_1');
    const camera = page.locator('.folio-camera');
    const box = await page.locator('#runtime .dynamic').boundingBox();
    const shown = await camera.boundingBox();
    for (const side of ['x', 'y', 'width', 'height']) assert.ok(Math.abs(box[side] - shown[side]) < 1, side);
    if (process.env.SHOT) await page.screenshot({ path: process.env.SHOT });

    await page.keyboard.press('b');
    await off();
    await page.keyboard.press('b');
    await shows('fake_device_1');

    // Another camera chosen by hand, after which the keys move the deck.
    await camera.hover();
    await page.getByRole('combobox', { name: 'Camera' }).selectOption({ label: 'fake_device_0' });
    await shows('fake_device_0');
    assert.equal(await page.evaluate(() => `${at.slide}.${at.step}`), '0.1');
    await page.keyboard.press('ArrowRight');
    await goes('1.1');
    await off();
    assert.equal(await camera.count(), 0);
    await page.keyboard.press('ArrowRight');
    await goes('1.2');
    await page.waitForFunction(() => window.on().length === 1);
    assert.equal(await page.getByRole('img', { name: 'The bench' }).count() > 0, true);

    const presenter = await browser.newPage();
    await presenter.addInitScript(count);
    await presenter.goto(presenterUrl);
    await presenter.waitForFunction(() => document.querySelector('canvas')?.width > 0);
    assert.equal(await presenter.locator('.folio-camera').count(), 0);
    assert.equal(await presenter.evaluate(() => window.tracks.length), 0);
    if (problems.length) throw new Error(problems.join('\n'));
  } finally {
    await browser.close();
  }
}

main().then(() => process.exit(0), (e) => {
  console.error(e.stack || e);
  process.exit(1);
});
