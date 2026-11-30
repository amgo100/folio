// Opens the preview viewer and checks that it fetches an SVG figure again
// when the fonts of SVG text change (#532). Run by
// `the_viewer_fetches_figures_again` in `preview.rs`:
//
//     node figures.cjs <the preview's URL with its token> <file> <from> <to>
//
// Once the viewer has fetched a figure from `/figure/`, it replaces `from`
// with `to` in the file, which the preview watches, and waits until the
// viewer fetches the figure again and gets another SVG.
//
// Exits with 0 when it does, and otherwise prints why and exits with 1.
// Needs Node.js with Playwright and Chromium.
'use strict';

const fs = require('fs');
const { chromium } = require('playwright');

const TIMEOUT = 30000;

async function main() {
  const [url, file, from, to] = process.argv.slice(2);
  if (!to) throw new Error('usage: node figures.cjs <preview URL> <file> <from> <to>');
  const browser = await chromium.launch();
  const problems = [];
  try {
    const page = await browser.newPage({ viewport: { width: 900, height: 1200 } });
    page.on('pageerror', (e) => problems.push(String(e)));
    // The bodies of the figures fetched, in order.
    const figures = [];
    let arrived = () => {};
    page.on('response', async (response) => {
      if (!new URL(response.url()).pathname.startsWith('/figure/')) return;
      // A response the browser closed under it is no figure.
      const body = await response.text().catch(() => null);
      if (body === null) return;
      figures.push(body);
      arrived();
    });
    const fetched = (count) =>
      new Promise((resolve, reject) => {
        const timer = setTimeout(
          () => reject(new Error(`${figures.length} figures fetched, not ${count}`)),
          TIMEOUT,
        );
        const check = () => {
          if (figures.length < count) return;
          clearTimeout(timer);
          resolve();
        };
        arrived = check;
        check();
      });
    await page.goto(url);
    await fetched(1);
    const text = fs.readFileSync(file, 'utf8');
    if (!text.includes(from)) throw new Error(`\`${from}\` is not in ${file}`);
    fs.writeFileSync(file, text.replace(from, to));
    await fetched(2);
    if (figures[1] === figures[0]) problems.push('the figure fetched again is the same SVG');
  } catch (e) {
    problems.push(String(e));
  } finally {
    await browser.close();
  }
  if (problems.length > 0) {
    console.log(problems.join('\n'));
    process.exit(1);
  }
}

main().catch((e) => {
  console.log(String(e));
  process.exit(1);
});
