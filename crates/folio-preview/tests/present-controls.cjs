// Drives the dynamic elements of `folio present`'s audience view in
// Chromium (#1303, #135, #1304, #134):
//
//     node present-controls.cjs <the presentation's URL with its token> [<the presenter view's URL>]
//
// The deck is the controls deck of `preview.rs`: a slider, a stepper, a
// toggle, a choice, a button and a countdown the button starts, then a
// slide whose countdown its first step starts. It works each control with
// the mouse and the keyboard as a presenter would, and reads what the view
// shows in its accessible mirror (`#mirror`), and that the slide's canvas
// changes as a value does. It exits with 1 and a message on standard error
// when a check fails. With the presenter view's URL, it also checks that
// the presenter view's Pause button resumes the paused countdown, and that
// its current slide shows the countdown counting down (#1458). Needs
// Node.js with Playwright and Chromium.
'use strict';

const { chromium } = require('playwright');

const TIMEOUT = 30000;

async function main() {
  const [url, presenterUrl] = process.argv.slice(2);
  if (!url) throw new Error('usage: node present-controls.cjs <URL>');
  const browser = await chromium.launch();
  const problems = [];
  try {
    const page = await browser.newPage({ viewport: { width: 1280, height: 720 } });
    page.on('pageerror', (e) => problems.push(String(e)));
    await page.goto(url);
    const wait = (fn, arg, what) =>
      page.waitForFunction(fn, arg, { timeout: TIMEOUT }).catch(() => {
        throw new Error(`timed out waiting for ${what}`);
      });
    // An attribute of the `n`th mirror item of a role.
    const mirror = (role, attr, value, what) =>
      wait(([role, attr, value]) => {
        const el = document.querySelectorAll(`#mirror [role="${role}"]`)[0];
        return el && el.getAttribute(attr) === value;
      }, [role, attr, value], what);
    // The canvas, as an image, to tell a repaint.
    const canvas = () => page.evaluate(() => document.querySelector('#slide canvas').toDataURL());
    // The centre of an element's box, or a point along it, on the page.
    const at = async (index, along = 0.5) => {
      const box = await page.evaluate((i) => {
        const el = document.querySelectorAll('#runtime .dynamic')[i];
        const r = el.getBoundingClientRect();
        return { x: r.left, y: r.top, w: r.width, h: r.height };
      }, index);
      return { x: box.x + box.w * along, y: box.y + box.h / 2 };
    };

    await wait(() => document.querySelectorAll('#runtime .dynamic').length === 6, null, 'the controls');
    await mirror('slider', 'aria-valuenow', '45', 'the slider at its default');
    const before = await canvas();

    // #135: the slider dragged with the mouse to the end of its track.
    const start = await at(0, 0.02);
    const end = await at(0, 1.2);
    await page.mouse.move(start.x, start.y);
    await page.mouse.down();
    await page.mouse.move(end.x, end.y, { steps: 8 });
    await page.mouse.up();
    await mirror('slider', 'aria-valuenow', '80', 'the dragged slider');
    await wait((was) => document.querySelector('#slide canvas').toDataURL() !== was, before, 'the slider repainted');
    // The drag stayed on the slide: no move to the next.
    const place = await page.evaluate(() => at);
    if (place.slide !== 0) throw new Error('dragging the slider moved the deck');

    // Keys: the slider kept the focus, though the drag ended past its box
    // (#2120), and takes the left arrow.
    await mirror('slider', 'aria-current', 'true', 'the slider focused');
    await wait(() => document.querySelector('#runtime .dynamic.focused') !== null, null, 'the focus ring');
    await page.keyboard.press('ArrowLeft');
    await mirror('slider', 'aria-valuenow', '79', 'the slider stepped by a key');
    // The stepper: the up arrow, then a click on its left half.
    await page.keyboard.press('Tab');
    await page.keyboard.press('ArrowUp');
    await mirror('spinbutton', 'aria-valuenow', '3', 'the stepper stepped up by a key');
    const left = await at(1, 0.1);
    await page.mouse.click(left.x, left.y);
    await mirror('spinbutton', 'aria-valuenow', '2', 'the stepper stepped down by a click');
    // #1304: the toggle by Space and by a click.
    await page.keyboard.press('Tab');
    await page.keyboard.press(' ');
    await mirror('switch', 'aria-checked', 'true', 'the toggle on by a key');
    const toggle = await at(2);
    await page.mouse.click(toggle.x, toggle.y);
    await mirror('switch', 'aria-checked', 'false', 'the toggle off by a click');
    // The choice by an arrow and by a click.
    await page.keyboard.press('Tab');
    await page.keyboard.press('ArrowRight');
    await mirror('radiogroup', 'aria-valuetext', 'Mars', 'the choice moved by a key');
    const choice = await at(3);
    await page.mouse.click(choice.x, choice.y);
    await mirror('radiogroup', 'aria-valuetext', 'Moon', 'the choice moved by a click');
    // The button by Enter and by a click; its first press starts the
    // countdown (#134), which counts down on the canvas.
    await page.keyboard.press('Tab');
    await page.keyboard.press('Enter');
    await mirror('button', 'aria-valuenow', '1', 'the button pressed by a key');
    const button = await at(4);
    await page.mouse.click(button.x, button.y);
    await mirror('button', 'aria-valuenow', '2', 'the button pressed by a click');
    await wait(() => {
      const el = document.querySelector('#mirror [role="status"]');
      return el && el.getAttribute('aria-valuetext') < '01:29';
    }, null, 'the countdown counting down');
    const counting = await canvas();
    await wait((was) => document.querySelector('#slide canvas').toDataURL() !== was, counting, 'the countdown repainted');

    // Escape takes the focus away; then a click on the slide moves on,
    // and the next slide's countdown starts with its first step.
    await page.keyboard.press('Escape');
    await wait(() => document.querySelector('#runtime .dynamic.focused') === null, null, 'the focus gone');
    await page.keyboard.press('ArrowRight');
    await wait(() => document.querySelectorAll('#runtime .dynamic').length === 1, null, 'the second slide');
    await wait(() => {
      const el = document.querySelector('#mirror [role="status"]');
      return el && el.getAttribute('aria-valuetext') < '02:00';
    }, null, 'the starter counting down');
    // The pause key holds it.
    await page.keyboard.press('k');
    await wait(() => (document.querySelector('#runtime .dynamic').dataset.states || '').includes('paused'), null, 'the countdown paused');
    if (presenterUrl) {
      // The presenter view shows its Pause button as Resume, and pressing
      // it lets the countdown run again.
      const presenter = await browser.newPage({ viewport: { width: 1280, height: 720 } });
      presenter.on('pageerror', (e) => problems.push(String(e)));
      // What the view last reported it shows (`folioPresenter`).
      await presenter.addInitScript(() => {
        window.folioPresenter = (report) => { window.folioReport = report; };
      });
      await presenter.goto(presenterUrl);
      await presenter.waitForFunction(() => {
        const el = document.getElementById('pause');
        return el && !el.hidden && el.textContent === 'Resume';
      }, null, { timeout: TIMEOUT }).catch(() => {
        throw new Error('timed out waiting for the presenter view\'s Resume button');
      });
      await presenter.click('#pause');
      await wait(() => !(document.querySelector('#runtime .dynamic').dataset.states || '').includes('paused'), null, 'the countdown resumed by the presenter view');
      // #1458: the presenter view's current slide shows the countdown as
      // the audience sees it, the step's page painted for its views, and a
      // new one as it counts down.
      const shown = () => presenter.evaluate(() => (window.folioReport || {}).painted);
      await presenter.waitForFunction(() => (window.folioReport || {}).painted != null, null, { timeout: TIMEOUT })
        .catch(() => {
          throw new Error('timed out waiting for the presenter view to show the painted countdown');
        });
      const first = await shown();
      await presenter.waitForFunction((was) => {
        const now = (window.folioReport || {}).painted;
        return now != null && now !== was;
      }, first, { timeout: TIMEOUT }).catch(() => {
        throw new Error('timed out waiting for the presenter view to show the countdown counting down');
      });
      // #2166: an update that missed its frame warns the presenter, as do
      // elements stopped setting each other off; what was missed before the
      // view opened does not, nor the same count again.
      const warnings = await presenter.evaluate(() => {
        const element = document.getElementById('overflow');
        const views = (missed, cut, slide = lastViews.slide) => {
          showRuntime({ ...lastViews, slide, missed, cut });
          return element.hidden ? '' : element.textContent;
        };
        counted = null;
        for (const what of Object.keys(warned)) {
          clearTimeout(warned[what]);
          warned[what] = 0;
        }
        const other = lastViews.slide + 1;
        return {
          opened: views(3, 0),
          same: views(3, 0),
          slow: views(4, 0),
          still: views(4, 0),
          // Another slide is not the slow one.
          moved: views(4, 0, other),
          // The worse warning stays while updates come late too.
          stopped: views(5, 1, other),
          both: views(6, 1, other),
        };
      });
      const { opened, same, slow, still, moved, stopped, both } = warnings;
      if (opened || same || moved || !/late/.test(slow) || still !== slow
        || !/stopped/.test(stopped) || both !== stopped) {
        throw new Error(`the presenter view's warnings of late updates: ${JSON.stringify(warnings)}`);
      }
    }
    if (problems.length) throw new Error(problems.join('\n'));
  } finally {
    await browser.close();
  }
}

main().catch((e) => {
  console.error(String(e && e.stack || e));
  process.exit(1);
});
