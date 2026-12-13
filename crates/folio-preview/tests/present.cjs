// Drives `folio present`'s audience view in Chromium:
//
//     node present.cjs <the presentation's URL with its token> <steps>
//
// It opens two windows on the presentation, waits until the first shows
// the first step without holes, then steps forward <steps> times in the
// first with the right arrow key, waiting a moment between steps as a
// presenter would. Each step must be drawn in the key's own task, without
// holes, within one frame at 60 Hz (SPEC §14.1), and the second window
// must follow to the same place. It also checks the blank key and going
// back. It prints `step <slide> <step> <ms>` for each step and exits with
// 1 and a message on standard error when a check fails. Needs Node.js
// with Playwright and Chromium.
'use strict';

const { chromium } = require('playwright');

const TIMEOUT = 30000;
// One frame at 60 Hz, in milliseconds.
const FRAME = 1000 / 60;

async function open(browser, url, problems) {
  const page = await browser.newPage({ viewport: { width: 1280, height: 720 } });
  page.on('pageerror', (e) => problems.push(String(e)));
  const reports = [];
  let wake = null;
  await page.exposeFunction('folioPresented', (state) => {
    reports.push(state);
    if (wake) wake();
  });
  // Waits for a report that `accept` takes.
  page.until = async (accept, what) => {
    const deadline = Date.now() + TIMEOUT;
    for (;;) {
      const found = reports.find(accept);
      if (found) return found;
      if (Date.now() > deadline) throw new Error(`timed out waiting for ${what}`);
      await new Promise((resolve) => {
        wake = resolve;
        setTimeout(resolve, 100);
      });
    }
  };
  page.reports = reports;
  await page.goto(url);
  return page;
}

async function main() {
  const [url, count] = process.argv.slice(2);
  if (!url || !count) throw new Error('usage: node present.cjs <URL> <steps>');
  const browser = await chromium.launch();
  const problems = [];
  try {
    const a = await open(browser, url, problems);
    const b = await open(browser, url, problems);
    await a.until((r) => r.slide === 0 && r.step === 1 && !r.holes, 'the first step');
    await b.until((r) => r.slide === 0 && r.step === 1, 'the first step in the second window');
    const late = [];
    for (let i = 0; i < Number(count); i++) {
      // Time for the view to fetch what the next slides need, as a
      // presenter talks over each step.
      await a.waitForTimeout(400);
      a.reports.length = 0;
      await a.keyboard.press('ArrowRight');
      const r = await a.until((r) => r.ms !== null, `step ${i + 2}`);
      console.log(`step ${r.slide} ${r.step} ${r.ms.toFixed(2)}${r.holes ? ' holes' : ''}`);
      if (r.holes || r.ms > FRAME) late.push(`slide ${r.slide + 1} step ${r.step}: ${r.ms.toFixed(1)} ms${r.holes ? ', with holes' : ''}`);
      await b.until((s) => s.slide === r.slide && s.step === r.step, `slide ${r.slide + 1} step ${r.step} in the second window`);
    }
    if (late.length) throw new Error(`steps not drawn within a frame: ${late.join('; ')}`);
    // Back one step.
    const before = a.reports[a.reports.length - 1];
    a.reports.length = 0;
    await a.keyboard.press('ArrowLeft');
    const back = await a.until((r) => r.ms !== null, 'the step back');
    if (back.slide === before.slide && back.step === before.step) throw new Error('the left arrow did not go back');
    // The blank key blanks every window.
    await a.keyboard.press('b');
    await b.waitForFunction(() => !document.getElementById('blank').hidden, null, { timeout: TIMEOUT });
    await a.keyboard.press('b');
    await b.waitForFunction(() => document.getElementById('blank').hidden, null, { timeout: TIMEOUT });
    if (problems.length) throw new Error(problems.join('\n'));
  } finally {
    await browser.close();
  }
}

main().catch((e) => {
  console.error(String(e && e.stack || e));
  process.exit(1);
});
