// Plays the online videos of `folio present`'s audience view in Chromium
// (SPEC §13.10):
//
//     node present-video.cjs <the presentation's URL with its token> <the presenter view's URL>
//
// The deck is `tests/corpus/video`, and the sites' players are stand-ins
// (`packages/test/players.mjs`). It checks that a player is shown over its
// box, that a press in it plays the video and leaves the keys to the deck,
// that the presentation's keys, the blank screen and the steps reach it,
// that a video over a poster is shown only while it is on, and that the
// presenter's view loads none. It exits with 1 and a message on standard
// error when a check fails. Needs Node.js with Playwright and Chromium.
'use strict';

const assert = require('node:assert/strict');
const { chromium } = require('playwright');

const YOUTUBE = 'aqz-KE-bpKQ';
const VIMEO = '22439234';

async function main() {
  const [url, presenterUrl] = process.argv.slice(2);
  const { fakePlayers } = await import('../../../packages/test/players.mjs');
  const browser = await chromium.launch();
  const problems = [];
  try {
    const page = await browser.newPage({ viewport: { width: 1280, height: 720 } });
    page.setDefaultTimeout(20000);
    page.on('pageerror', (e) => problems.push(String(e)));
    page.on('console', (m) => m.type() === 'error' && problems.push(m.text()));
    const { asked, player } = await fakePlayers(page);
    await page.goto(url);
    const states = (words) => page.waitForFunction(
      (w) => document.querySelector('#runtime .dynamic')?.dataset.states === w, words);
    const place = () => page.evaluate(() => `${at.slide}.${at.step}`);
    const goes = (to) => page.waitForFunction((p) => `${at.slide}.${at.step}` === p, to);

    // The player, over the box of its element, asked for with the page's
    // origin alone.
    const frame = page.locator('iframe');
    await frame.waitFor({ state: 'visible' });
    assert.equal(asked.length, 1);
    const address = new URL(asked[0].url);
    assert.equal(address.origin + address.pathname, `https://www.youtube-nocookie.com/embed/${YOUTUBE}`);
    assert.equal(asked[0].referer, `${new URL(url).origin}/`);
    const box = await page.locator('#runtime .dynamic').boundingBox();
    const shown = await frame.boundingBox();
    // As large as the picture: half of a body 864 pt wide of 960, 16:9.
    const slideWidth = 1280;
    assert.ok(Math.abs(box.width - slideWidth * 0.45) < 2, `${box.width} wide`);
    assert.ok(Math.abs(box.width / box.height - 16 / 9) < 0.02, `${box.width} by ${box.height}`);
    for (const side of ['x', 'y', 'width', 'height']) assert.ok(Math.abs(box[side] - shown[side]) < 1, side);
    if (process.env.SHOT) await page.screenshot({ path: process.env.SHOT });

    // A press in the player plays it, and the keys stay with the deck.
    const youtube = player(YOUTUBE);
    await frame.click();
    await youtube.until(true);
    await states('playing');
    assert.deepEqual((await youtube.state()).told, [], 'the player was told what it did itself');
    await page.keyboard.press('k');
    await youtube.until(false);
    await states('paused');
    await page.keyboard.press('k');
    await youtube.until(true);
    await states('playing');
    // The blank screen holds it, and its element stays as it was.
    await page.keyboard.press('b');
    await youtube.until(false);
    await page.keyboard.press('b');
    await youtube.until(true);
    await states('playing');
    // The pointer passes over it.
    await page.keyboard.press('l');
    await page.mouse.move(shown.x + shown.width / 2, shown.y + shown.height / 2);
    await page.waitForFunction(() => !document.getElementById('pointer').hidden);
    await page.keyboard.press('l');

    // Another slide: the player is gone, and the next one's waits behind
    // its poster until its step.
    await page.keyboard.press('ArrowRight');
    await goes('1.1');
    await page.waitForFunction((id) => document.querySelector('iframe')?.src.includes(id), VIMEO);
    assert.equal(youtube.there, false);
    const vimeo = player(VIMEO);
    await states('');
    assert.equal(await vimeo.shown(), false);
    await page.keyboard.press('ArrowRight');
    await goes('1.2');
    await vimeo.until(true);
    await states('playing');
    assert.equal(await vimeo.shown(), true);
    assert.equal(asked.length, 2, 'a step loaded the player again');
    // It ends at its `to`, and the poster comes back with the start ahead.
    await states('');
    await vimeo.until(false);
    assert.equal(await vimeo.shown(), false);
    assert.equal((await vimeo.state()).time, 30);
    // A press on the poster plays it, and does not move the deck.
    const poster = await page.locator('#runtime .dynamic').boundingBox();
    assert.ok(Math.abs(poster.width - box.width) < 2, `a poster ${poster.width} wide`);
    await page.mouse.click(poster.x + poster.width / 2, poster.y + poster.height / 2);
    await vimeo.until(true);
    assert.equal(await place(), '1.2');
    await page.waitForFunction(() => getComputedStyle(document.querySelector('iframe')).visibility === 'visible');

    // The presenter's view shows the still picture.
    const presenter = await browser.newPage();
    const loaded = await fakePlayers(presenter);
    await presenter.goto(presenterUrl);
    await presenter.waitForFunction(() => document.querySelector('canvas')?.width > 0);
    assert.equal(await presenter.locator('iframe').count(), 0);
    assert.equal(loaded.asked.length, 0);
    if (problems.length) throw new Error(problems.join('\n'));
  } finally {
    await browser.close();
  }
}

main().then(() => process.exit(0), (e) => {
  console.error(e.stack || e);
  process.exit(1);
});
