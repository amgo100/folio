// Checks the viewer's baseline-grid overlay (SPEC §7.3) in Chromium. Run by
// `the_viewer_shows_the_baseline_grid` in `preview.rs`:
//
//     node grid.cjs <the preview's URL with its token>
//
// The grid starts hidden. The Grid button shows each page's grid: faint
// lines every step from its first line, over the area the server names,
// and a red line where a body line is off the grid; the `g` key hides it
// again, and it is remembered across a reload. Exits with 0 when all of
// that holds, and otherwise prints why and exits with 1. Needs Node.js with
// Playwright and Chromium.
'use strict';

const { chromium } = require('playwright');

const TIMEOUT = 30000;

function check(ok, message) {
  if (!ok) throw new Error(message);
}

// The grid lines and off-grid lines of the first page, with the top of
// each line's box on the page and the page's zoom.
async function lines(page) {
  return page.evaluate(() => {
    const el = document.querySelector('#pages .page[data-index="0"]');
    const svg = el.querySelector('svg.grid');
    if (!svg) return null;
    const box = el.getBoundingClientRect();
    const zoom = box.width / svg.viewBox.baseVal.width;
    const at = (cls) =>
      [...svg.querySelectorAll(`line.${cls}`)].map((l) => ({
        y: Number(l.getAttribute('y1')),
        // Where it is drawn, in points from the page's top.
        drawn: (l.getBoundingClientRect().top + l.getBoundingClientRect().bottom) / 2 - box.top,
        stroke: getComputedStyle(l).stroke,
      }));
    return { zoom, grid: at('grid-line'), off: at('off-line') };
  });
}

async function main() {
  const url = process.argv[2];
  if (!url) throw new Error('usage: node grid.cjs <preview URL>');
  const browser = await chromium.launch();
  try {
    const page = await browser.newPage({ viewport: { width: 1000, height: 1300 } });
    const problems = [];
    page.on('pageerror', (e) => problems.push(String(e)));
    await page.goto(url);
    await page.locator('#status').filter({ hasText: /revision \d+/ }).waitFor({ timeout: TIMEOUT });
    await page.locator('#pages .page canvas').first().waitFor({ timeout: TIMEOUT });

    check((await lines(page)) === null, 'the grid is hidden at first');
    check((await page.locator('#grid').getAttribute('aria-pressed')) === 'false', 'the button is off');

    await page.locator('#grid').click();
    const shown = await lines(page);
    check(shown !== null, 'the Grid button shows the grid');
    check((await page.locator('#grid').getAttribute('aria-pressed')) === 'true', 'the button is on');
    check(shown.grid.length > 10, `grid lines are drawn: ${shown.grid.length}`);
    // A step apart, at the zoom the page is shown at.
    const step = shown.grid[1].y - shown.grid[0].y;
    check(Math.abs(step - 14) < 1e-3, `the lines are 14pt apart: ${step}`);
    for (const line of shown.grid.slice(0, 5)) {
      check(Math.abs(line.drawn - line.y * shown.zoom) < 2, `a grid line is drawn where it is: ${JSON.stringify(line)}`);
    }
    check(shown.off.length > 0, 'the lines off the grid are marked');
    check(/rgba?\(214, 40, 40/.test(shown.off[0].stroke), `in red: ${shown.off[0].stroke}`);
    for (const off of shown.off) {
      const fromGrid = (off.y - shown.grid[0].y) / step;
      check(Math.abs(fromGrid - Math.round(fromGrid)) > 1e-3, `an off-grid line is off the grid: ${off.y}`);
    }

    // Remembered across a reload.
    await page.reload();
    await page.locator('#status').filter({ hasText: /revision \d+/ }).waitFor({ timeout: TIMEOUT });
    await page.locator('#pages .page svg.grid').first().waitFor({ timeout: TIMEOUT });

    await page.locator('body').press('g');
    check((await lines(page)) === null, 'the g key hides the grid');
    check(problems.length === 0, `the viewer threw: ${problems.join('; ')}`);
  } finally {
    await browser.close();
  }
}

main().catch((e) => {
  console.error(String(e && e.stack ? e.stack : e));
  process.exit(1);
});
