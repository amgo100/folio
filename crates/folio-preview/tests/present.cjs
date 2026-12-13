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
//
//     node present.cjs presenter <the audience view's URL> <the presenter view's URL>
//
// opens the audience view and the presenter view: the presenter view must
// show the current step and the next, the slide's speaker notes and the
// time, which the first move starts, move the audience view by key, from its navigator and with its
// blank button, and follow the audience view.
'use strict';

const { chromium } = require('playwright');

const TIMEOUT = 30000;
// One frame at 60 Hz, in milliseconds.
const FRAME = 1000 / 60;

async function open(browser, url, problems, report = 'folioPresented') {
  const page = await browser.newPage({ viewport: { width: 1280, height: 720 } });
  page.on('pageerror', (e) => problems.push(String(e)));
  const reports = [];
  let wake = null;
  await page.exposeFunction(report, (state) => {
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

const same = (a, b) => a && b && a.slide === b.slide && a.step === b.step;

async function presenterView() {
  const [, audienceUrl, presenterUrl] = process.argv.slice(2);
  const browser = await chromium.launch();
  const problems = [];
  try {
    const a = await open(browser, audienceUrl, problems);
    const p = await open(browser, presenterUrl, problems, 'folioPresenter');
    // The first step, the next drawn beside it, and the slide's notes.
    const first = await p.until((r) => r.slide === 0 && r.step === 1 && r.outline && (!r.next || r.nextShown), 'the first step, the next and the notes');
    const notes = await p.evaluate(() => [...document.querySelectorAll('#notes p')].map((e) => e.textContent));
    if (first.notes.length ? notes.join('\n') !== first.notes.join('\n') : notes.length !== 1) {
      throw new Error(`the notes shown are not the slide's: ${JSON.stringify(notes)}`);
    }
    if (!/^\d+:\d\d$/.test(await p.textContent('#clock'))) throw new Error('no time shown');
    // The presenter moves on; the audience follows.
    const next = first.next;
    p.reports.length = 0;
    await p.keyboard.press('ArrowRight');
    const moved = await p.until((r) => same(r, next), 'the next step in the presenter view');
    await a.until((r) => same(r, moved), 'the next step in the audience view');
    // The navigator moves both to a slide's first step.
    const buttons = await p.$$('#navigator li button');
    if (buttons.length < 2) throw new Error(`the navigator lists ${buttons.length} slides`);
    const last = buttons.length - 1;
    await buttons[last].click();
    await p.until((r) => r.slide === last && r.step === 1, 'the last slide in the presenter view');
    await a.until((r) => r.slide === last && r.step === 1, 'the last slide in the audience view');
    const current = await p.$$eval('#navigator [aria-current="true"]', (e) => e.length);
    if (current !== 1) throw new Error('the navigator does not mark the current slide');
    // The audience view moves the presenter view.
    a.reports.length = 0;
    await a.keyboard.press('Home');
    await p.until((r) => r.slide === 0 && r.step === 1, 'the first slide again in the presenter view');
    // The blank button blanks the audience view.
    await p.click('#blank');
    await a.waitForFunction(() => !document.getElementById('blank').hidden, null, { timeout: TIMEOUT });
    await p.click('#blank');
    await a.waitForFunction(() => document.getElementById('blank').hidden, null, { timeout: TIMEOUT });
    // The moves started the timer; it pauses.
    await p.waitForFunction(() => !document.getElementById('clock').classList.contains('paused'), null, { timeout: TIMEOUT });
    await p.click('#clock-run');
    await p.waitForFunction(() => document.getElementById('clock').classList.contains('paused'), null, { timeout: TIMEOUT });
    // Space after a click on a button moves on, and does not press it again.
    const before = p.reports[p.reports.length - 1];
    p.reports.length = 0;
    await p.keyboard.press(' ');
    await p.until((r) => !same(r, before), 'a move on Space after a click on a button');
    if (!(await p.$eval('#clock', (e) => e.classList.contains('paused')))) throw new Error('Space pressed the timer button again');
    if (problems.length) throw new Error(problems.join('\n'));
  } finally {
    await browser.close();
  }
}

async function main() {
  if (process.argv[2] === 'presenter') return presenterView();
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
