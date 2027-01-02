// Reads the speaker notes of a deck in the presenter view of `folio present`
// (SPEC §11.4) in Chromium:
//
//     node present-notes.cjs <the presenter view's URL>
//
// It checks that the notes keep their emphasis, lists and formulas, and that
// the view was sent no source of a formula. It exits with 1 and a message on
// standard error when a check fails. Needs Node.js with Playwright and
// Chromium.
'use strict';

const assert = require('node:assert/strict');
const { chromium } = require('playwright');

async function main() {
  const [url] = process.argv.slice(2);
  const browser = await chromium.launch();
  const problems = [];
  try {
    const page = await browser.newPage({ viewport: { width: 1280, height: 720 } });
    page.setDefaultTimeout(20000);
    page.on('pageerror', (e) => problems.push(String(e)));
    page.on('console', (m) => m.type() === 'error' && problems.push(m.text()));
    const sent = [];
    page.on('websocket', (ws) => ws.on('framereceived', ({ payload }) => {
      if (typeof payload === 'string') sent.push(payload);
    }));
    await page.goto(url);
    const notes = page.locator('#notes');
    await notes.locator('strong').waitFor();
    assert.equal(await notes.locator('strong').textContent(), 'slowly');
    assert.equal(await notes.locator('em').textContent(), 'ask');
    assert.equal(await notes.locator('ol > li').count(), 2);
    assert.equal(await notes.locator('ol > li ul > li').count(), 1);
    assert.equal(await notes.locator('li math mi').first().textContent(), 'F');
    assert.equal(await notes.locator('math[display=block] msup').count(), 1);
    // A browser that knows MathML sets a fraction's parts one below the other.
    const [over, under] = await notes.locator('math mfrac > *').evaluateAll(
      (parts) => parts.map((part) => part.getBoundingClientRect().top));
    assert.ok(under > over, `a fraction at ${over} and ${under}`);
    const message = sent.find((text) => text.startsWith('{"type":"notes"'));
    assert.ok(message && !message.includes('"source"'), 'the notes name a source');
    if (process.env.FOLIO_SHOT) await page.screenshot({ path: process.env.FOLIO_SHOT });
    // The notes of the next step alone follow.
    await page.keyboard.press('ArrowRight');
    await page.waitForFunction(() => document.getElementById('notes').textContent === 'Plain.');
    assert.deepEqual(problems, []);
  } finally {
    await browser.close();
  }
}

main().catch((error) => {
  console.error(error);
  process.exit(1);
});
