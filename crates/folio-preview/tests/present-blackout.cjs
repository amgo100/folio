// Steps through a deck with black steps (`#blackout`, SPEC §10.1) in both
// views of `folio present` in Chromium:
//
//     node present-blackout.cjs <the presentation's URL with its token> <the presenter view's URL>
//
// Step 2 of the first slide is black, and the second slide is black as a
// whole. It checks that the audience then sees black alone, that the slide's
// video waits and goes on, and that the presenter reads the notes and a mark
// that the Blank button has no part in. It exits with 1 and a message on
// standard error when a check fails. Needs Node.js with Playwright and
// Chromium.
'use strict';

const assert = require('node:assert/strict');
const { chromium } = require('playwright');

const YOUTUBE = 'aqz-KE-bpKQ';

async function main() {
  const [url, presenterUrl] = process.argv.slice(2);
  const { fakePlayers } = await import('../../../packages/test/players.mjs');
  const browser = await chromium.launch();
  const problems = [];
  try {
    const open = async (address) => {
      const page = await browser.newPage({ viewport: { width: 1280, height: 720 } });
      page.setDefaultTimeout(20000);
      page.on('pageerror', (e) => problems.push(String(e)));
      page.on('console', (m) => m.type() === 'error' && problems.push(m.text()));
      const { asked, player } = await fakePlayers(page);
      await page.goto(address);
      return { page, asked, player };
    };
    const { page, asked, player } = await open(url);
    const presenter = (await open(presenterUrl)).page;
    // Waits until the slide's canvas is black all over, or is not.
    const black = (on) => page.waitForFunction((on) => {
      const canvas = document.querySelector('#slide canvas');
      if (!canvas?.width) return false;
      const { data } = canvas.getContext('2d').getImageData(0, 0, canvas.width, canvas.height);
      let dark = true;
      for (let i = 0; i < data.length && dark; i += 4) dark = data[i] + data[i + 1] + data[i + 2] === 0;
      return dark === on;
    }, on);
    const mark = (text) => presenter.waitForFunction((text) => {
      const mark = document.getElementById('blanked');
      return (mark.hidden ? '' : mark.textContent) === text;
    }, text);
    const notes = (text) => presenter.waitForFunction(
      (text) => document.getElementById('notes').textContent === text, text);
    const off = 'Screen off on this step';

    const frame = page.locator('iframe');
    await frame.waitFor({ state: 'visible' });
    await black(false);
    await mark('');
    await frame.click();
    const youtube = player(YOUTUBE);
    await youtube.until(true);

    await page.keyboard.press('ArrowRight');
    await black(true);
    await youtube.until(false);
    await frame.waitFor({ state: 'hidden' });
    await mark(off);
    await notes('General.Drop them.');
    // The Blank button's mark is the presenter's own, and lifting it does
    // not start the video.
    await page.keyboard.press('b');
    await mark('The audience screen is blank');
    await page.keyboard.press('b');
    await mark(off);
    assert.equal((await youtube.state()).playing, false);

    await page.keyboard.press('ArrowRight');
    await black(false);
    await youtube.until(true);
    await frame.waitFor({ state: 'visible' });
    await mark('');
    await notes('General.');
    assert.equal(asked.length, 1, 'the black step loaded the player again');

    // A stop between slides, with nothing of the slide before.
    await page.keyboard.press('ArrowRight');
    await black(true);
    await frame.waitFor({ state: 'detached' });
    await mark(off);
    await notes('Hand out the sheets.');
    await page.keyboard.press('ArrowLeft');
    await black(false);
    await mark('');
    if (problems.length) throw new Error(problems.join('\n'));
  } finally {
    await browser.close();
  }
}

main().then(() => process.exit(0), (e) => {
  console.error(e.stack || e);
  process.exit(1);
});
