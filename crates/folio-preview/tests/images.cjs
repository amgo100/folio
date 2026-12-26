// Opens the preview viewer and checks that it draws every image of every
// page: that the area of each image item of a page's display list is not
// blank once the page is drawn. Run by `the_viewer_draws_images` in
// `preview.rs`:
//
//     node images.cjs <the preview's URL with its token> [<file> <before>]
//
// Given a file of the project, which the preview watches, and text in it,
// it then writes a paragraph before that text, which moves every page,
// and checks the pages again: their lists name the images the connection
// carried before by content hash alone, and the images are still drawn.
//
// Exits with 0 when every image was drawn, and otherwise prints why and
// exits with 1. Needs Node.js with Playwright and Chromium.
'use strict';

const fs = require('fs');
const { chromium } = require('playwright');

const TIMEOUT = 30000;

async function main() {
  const [url, file, before] = process.argv.slice(2);
  if (!url) throw new Error('usage: node images.cjs <preview URL> [<file> <before>]');
  const browser = await chromium.launch();
  const problems = [];
  try {
    const page = await browser.newPage({ viewport: { width: 900, height: 1200 } });
    page.on('pageerror', (e) => problems.push(String(e)));
    page.on('console', (m) => {
      if (m.type() === 'error') problems.push(m.text());
    });
    await page.goto(url);
    await page.locator('#status').filter({ hasText: /revision \d+/ }).waitFor({ timeout: TIMEOUT });
    let images = await drawn(page, problems);
    await exifCheck(page, problems, Boolean(file));
    if (file) {
      // The decoded images are forgotten, so that the viewer decodes them
      // again from the bytes it kept.
      const first = await page.evaluate(() => {
        imageCache.prune(new Set());
        return revision;
      });
      const text = fs.readFileSync(file, 'utf8');
      const at = text.indexOf(before);
      if (at < 0) throw new Error(`\`${before}\` is not in ${file}`);
      fs.writeFileSync(file, `${text.slice(0, at)}A paragraph that moves every page.\n\n${text.slice(at)}`);
      await page.waitForFunction((r) => revision > r, first, { timeout: TIMEOUT });
      // Some lists named their images alone, as the connection had them.
      const named = await page.evaluate(() =>
        pages.flatMap((p) => (p && p.list ? p.list.items : [])).filter((it) => it.kind === 'image' && it.known).length,
      );
      if (named === 0) problems.push('after the edit, every image was sent whole again');
      images += await drawn(page, problems);
    }
    if (problems.length) throw new Error(problems.join('\n'));
    console.log(`${images} images drawn`);
  } finally {
    await browser.close();
  }
}

// Checks that every image of every page with images is drawn; returns how
// many there are. The viewer's pages are `pages`, a binding of its script.
async function drawn(page, problems) {
  const withImages = await page.evaluate(() =>
    pages.flatMap((p, i) => (p && p.list && p.list.items.some((it) => it.kind === 'image') ? [i] : [])),
  );
  if (withImages.length === 0) throw new Error('no page has an image');
  let images = 0;
  for (const i of withImages) {
    await page.locator(`.page[data-index="${i}"]`).scrollIntoViewIfNeeded();
    // Drawn completely: every glyph and image was there.
    await page.waitForFunction((i) => pages[i].drawn > 0, i, { timeout: TIMEOUT });
    const blank = await page.evaluate((i) => {
      const { list, canvas } = pages[i];
      const scale = canvas.width / list.width;
      const ctx = canvas.getContext('2d');
      const out = [];
      for (const item of list.items) {
        if (item.kind !== 'image') continue;
        const x = Math.floor(item.rect.x * scale), y = Math.floor(item.rect.y * scale);
        const w = Math.max(1, Math.floor(item.rect.width * scale));
        const h = Math.max(1, Math.floor(item.rect.height * scale));
        const data = ctx.getImageData(x, y, w, h).data;
        let ink = 0;
        for (let p = 0; p < data.length; p += 4) {
          if (data[p] < 240 || data[p + 1] < 240 || data[p + 2] < 240) ink++;
        }
        out.push({ format: item.format, ink });
      }
      return out;
    }, i);
    for (const b of blank) {
      images++;
      if (b.ink === 0) problems.push(`page ${i + 1}: an image of format ${b.format} is blank`);
    }
  }
  return images;
}

async function exifCheck(page, problems, figures) {
  // A JPEG's pixels are decoded as stored, its Exif segment dropped by the
  // viewer's `withoutExif`, and turned by the orientation the server sends
  // (`drawOriented`), as the PDF writer turns them (SPEC §11.1).
  const exif = await page.evaluate(async () => {
    const items = pages.flatMap((p) => (p && p.list ? p.list.items : []));
    const jpeg = items.find((it) => it.kind === 'image' && it.format === 0 && it.bytes.length > 0);
    // The orientations the server sent for the JPEGs.
    const sent = items.filter((it) => it.kind === 'image' && it.format === 0).map((it) => it.orientation);
    // A picture of two pixels, red then blue, drawn 10 times larger by
    // each orientation into a box of its turned size: where each colour
    // lands, as the colour at the centre of each half of the box.
    const data = new ImageData(Uint8ClampedArray.from([255, 0, 0, 255, 0, 0, 255, 255]), 2, 1);
    const bitmap = await createImageBitmap(data);
    const drawn = {};
    for (let o = 1; o <= 8; o++) {
      const [w, h] = o >= 5 ? [10, 20] : [20, 10];
      const canvas = document.createElement('canvas');
      canvas.width = w;
      canvas.height = h;
      const ctx = canvas.getContext('2d');
      ctx.imageSmoothingEnabled = false;
      FolioViewer.drawOriented(ctx, bitmap, o, 0, 0, w, h);
      const at = (x, y) => (ctx.getImageData(x, y, 1, 1).data[0] > 128 ? 'r' : 'b');
      drawn[o] = o >= 5 ? at(5, 5) + at(5, 15) : at(5, 5) + at(15, 5);
    }
    if (!jpeg) return { sent, drawn };
    // APP1: "Exif\0\0", a little-endian TIFF header and one IFD entry,
    // the orientation (0x0112), a SHORT of 6: turned a quarter.
    const app1 = Uint8Array.from([
      0xff, 0xe1, 0x00, 0x22, 0x45, 0x78, 0x69, 0x66, 0x00, 0x00,
      0x49, 0x49, 0x2a, 0x00, 0x08, 0x00, 0x00, 0x00,
      0x01, 0x00, 0x12, 0x01, 0x03, 0x00, 0x01, 0x00, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00,
      0x00, 0x00, 0x00, 0x00,
    ]);
    const turned = new Uint8Array(jpeg.bytes.length + app1.length);
    turned.set(jpeg.bytes.subarray(0, 2));
    turned.set(app1, 2);
    turned.set(jpeg.bytes.subarray(2), 2 + app1.length);
    const size = async (bytes) => {
      const b = await createImageBitmap(new Blob([bytes], { type: 'image/jpeg' }));
      return [b.width, b.height];
    };
    return {
      sent,
      drawn,
      stored: await size(jpeg.bytes),
      turned: await size(turned),
      stripped: await size(FolioViewer.withoutExif(turned)),
    };
  });
  // Red then blue, as each orientation shows them: left to right, or top
  // to bottom for those that swap the sides.
  const expected = { 1: 'rb', 2: 'br', 3: 'br', 4: 'rb', 5: 'rb', 6: 'rb', 7: 'br', 8: 'br' };
  for (const [o, colours] of Object.entries(expected)) {
    if (exif.drawn[o] !== colours) {
      problems.push(`orientation ${o} draws ${exif.drawn[o]}, not ${colours}: ${JSON.stringify(exif.drawn)}`);
    }
  }
  // The figures corpus has a photograph stored on its side (orientation 6).
  if (figures && !exif.sent.includes(6)) {
    problems.push(`no JPEG was sent with orientation 6: ${JSON.stringify(exif.sent)}`);
  }
  if (exif.stored) {
    const [w, h] = exif.stored;
    if (w !== h && exif.turned[0] !== h) problems.push(`the Exif test image was not turned: ${JSON.stringify(exif)}`);
    if (exif.stripped[0] !== w || exif.stripped[1] !== h) {
      problems.push(`a JPEG is decoded turned by its Exif data: ${JSON.stringify(exif)}`);
    }
  }
}

main().then(
  () => process.exit(0),
  (e) => {
    console.error(String(e && e.stack ? e.stack : e));
    process.exit(1);
  },
);
