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
//
//     node present.cjs effects <the audience view's URL> <the presenter view's URL> <effects>
//
// steps through the whole deck in the audience view, with the presenter
// view and a second audience view that prefers reduced motion following
// it, and checks the effects that play (`effects.js`, #1302): those of the
// audience view and the presenter view must be <effects>, comma-separated
// as `effects.js` names them, in order (the look an emphasis leaves out,
// `emphasis-from`, not counted); those of the reduced-motion view the same
// with wipes, fly-ins and zooms as fades and no growing or pulsing. Each
// must play over several frames, the canvas must change while it plays,
// its first frame must be drawn within three frames at 60 Hz and each
// later one within two, which leaves room for a loaded machine: a frame
// takes a few milliseconds. Where `grow` holds a word enlarged, a view that
// joins then must show the same.
//
//     node present.cjs deck-effects <the audience view's URL> <the presenter view's URL> <effects>
//
// steps forward through any deck to its end and checks which effects both
// views play, not how long their frames take.
//
//     node present.cjs sync <the audience view's URL>
//
// opens two audience views on the controls deck of `preview.rs` and drags
// the slider in the first (#137): while the mouse is held, each value the
// first window shows must reach the second, and when it is let go both
// must show the same value and the same canvas.
//
//     node present.cjs pages <the audience view's URL> <the presenter view's URL>
//
// goes through `tests/corpus/longslides` by the right arrow key and back by
// the left (#2044): each page of its long slides must be shown, the presenter
// view must follow and name the page and what comes next, the slider on a
// second page must move by the mouse there, and the animation on another
// play once its page is shown.
//
//     node present.cjs animation <the audience view's URL> <slide> <steps>
//
// runs the animations of a slide in the audience view and checks that they
// play at 60 fps from the table the server sent once (#1306); see
// `animation()` below.
'use strict';

const { chromium } = require('playwright');

const TIMEOUT = 30000;
// One frame at 60 Hz, in milliseconds.
const FRAME = 1000 / 60;

// `late` names a script of the page that arrives late, after a connection
// made before it would be open.
async function open(browser, url, problems, report = 'folioPresented', options = {}, late = null) {
  const page = await browser.newPage({ viewport: { width: 1280, height: 720 }, ...options });
  if (late) {
    await page.route((at) => at.pathname === late, async (route) => {
      await new Promise((resolve) => setTimeout(resolve, 500));
      await route.continue();
    });
  }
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
      if (Date.now() > deadline) throw new Error(`timed out waiting for ${what}; last: ${JSON.stringify(reports.slice(-3))}`);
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

const same = (a, b) => a && b && a.slide === b.slide && a.step === b.step && a.part === b.part;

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

// Keeps what `effects.js` reports in a window.
async function playedIn(page) {
  page.played = [];
  await page.exposeFunction('folioEffects', (r) => page.played.push(r));
}

// Waits until the effects of a window's last move have ended, if any
// started.
async function settle(page) {
  await page.waitForTimeout(250);
  const deadline = Date.now() + TIMEOUT;
  for (;;) {
    const last = page.played[page.played.length - 1];
    if (!last || ['end', 'stopped', 'error'].includes(last.phase)) return;
    if (Date.now() > deadline) throw new Error('timed out waiting for effects to end');
    await page.waitForTimeout(50);
  }
}

// The effects a window played, in order, and the problems of their
// frames.
function played(page, what, late) {
  const names = [];
  let current = null;
  for (const r of page.played) {
    if (r.phase === 'error') {
      late.push(`${what}: an effect failed: ${r.error}`);
      continue;
    }
    if (r.phase === 'start') {
      current = { start: r, probes: new Set([r.probe]) };
      names.push(...r.effects.filter((e) => !e.startsWith('emphasis-from:')));
      if (r.setup > 3 * FRAME) late.push(`${what}: ${r.effects} took ${r.setup.toFixed(1)} ms to start`);
      continue;
    }
    if (!current) continue;
    current.probes.add(r.probe);
    if (r.phase === 'end' || r.phase === 'stopped') {
      const label = `${what}, slide ${r.slide + 1} step ${r.step}, ${r.effects}`;
      if (r.phase === 'stopped') late.push(`${label}: stopped before its end`);
      if (r.frames < 3) late.push(`${label}: ${r.frames} frames`);
      if (r.worst > 2 * FRAME) late.push(`${label}: a frame took ${r.worst.toFixed(1)} ms`);
      if (current.probes.size < 2) late.push(`${label}: the canvas did not change`);
      current = null;
    }
  }
  return names;
}

async function effects() {
  const [, audienceUrl, presenterUrl, list] = process.argv.slice(2);
  const expected = list.split(',');
  const reduced = expected
    .filter((e) => !/:(grow|pulse)$/.test(e))
    .map((e) => e.replace(/:(wipe|fly-in|zoom)$/, ':fade'));
  const browser = await chromium.launch();
  const problems = [];
  try {
    const a = await open(browser, audienceUrl, problems);
    const p = await open(browser, presenterUrl, problems, 'folioPresenter');
    const r = await open(browser, audienceUrl, problems, 'folioPresented', { reducedMotion: 'reduce' });
    for (const page of [a, p, r]) await playedIn(page);
    await a.until((x) => x.slide === 0 && x.step === 1 && !x.holes, 'the first step');
    await r.until((x) => x.slide === 0 && x.step === 1, 'the first step in the reduced-motion view');
    // What the effects show over the page, or null where they show nothing.
    const over = (page) => page.evaluate(() => (effectCanvas.hidden ? null : effectCanvas.toDataURL()));
    let held = 0;
    const moves = await a.evaluate(() => steps.reduce((n, k) => n + Math.max(1, k), 0) - 1);
    for (let i = 0; i < moves; i++) {
      await a.waitForTimeout(300);
      a.reports.length = 0;
      await a.keyboard.press('ArrowRight');
      const at = await a.until((x) => x.ms !== null, `move ${i + 1}`);
      await r.until((x) => x.slide === at.slide && x.step === at.step, `move ${i + 1} in the reduced-motion view`);
      await p.until((x) => x.slide === at.slide && x.step === at.step, `move ${i + 1} in the presenter view`);
      await Promise.all([settle(a), settle(p), settle(r)]);
      const picture = await over(a);
      if (!picture) continue;
      held++;
      if (await over(r)) problems.push('the reduced-motion view shows something grown');
      const joined = await open(browser, audienceUrl, problems);
      await joined.until((x) => same(x, at) && !x.holes, 'the step a view joins at');
      await joined.waitForTimeout(250);
      if (await over(joined) !== picture) problems.push(`a view that joins at ${JSON.stringify([at.slide, at.step])} does not show what grow holds`);
      await joined.close();
    }
    if (!held) problems.push('nothing in the deck grows');
    const late = [];
    const views = [[a, 'the audience view', expected], [p, 'the presenter view', expected], [r, 'the reduced-motion view', reduced]];
    for (const [page, what, want] of views) {
      const names = played(page, what, late);
      console.log(`${what}: ${names.join(' ')}`);
      if (names.join(',') !== want.join(',')) {
        problems.push(`${what} played ${names.join(',')}, not ${want.join(',')}`);
      }
    }
    problems.push(...late);
    if (problems.length) throw new Error(problems.join('\n'));
  } finally {
    await browser.close();
  }
}

// A whole deck, stepped forward to its end: both views must play <effects>.
async function deckEffects() {
  const [, audienceUrl, presenterUrl, list] = process.argv.slice(2);
  const browser = await chromium.launch();
  const problems = [];
  try {
    const a = await open(browser, audienceUrl, problems);
    const p = await open(browser, presenterUrl, problems, 'folioPresenter');
    for (const page of [a, p]) await playedIn(page);
    let at = await p.until((x) => x.slide === 0 && x.step === 1, 'the first step in the presenter view');
    await a.until((x) => x.slide === 0 && x.step === 1 && !x.holes, 'the first step');
    while (at.next) {
      const next = at.next;
      a.reports.length = 0;
      p.reports.length = 0;
      await a.keyboard.press('ArrowRight');
      await a.until((x) => same(x, next) && !x.holes, JSON.stringify(next));
      at = await p.until((x) => same(x, next), `${JSON.stringify(next)} in the presenter view`);
      await Promise.all([settle(a), settle(p)]);
    }
    for (const [page, what] of [[a, 'the audience view'], [p, 'the presenter view']]) {
      const names = played(page, what, []).join(',');
      console.log(`${what}: ${names}`);
      if (names !== list) problems.push(`${what} played ${names}, not ${list}`);
      for (const r of page.played) if (r.phase === 'error') problems.push(`${what}: an effect failed: ${r.error}`);
    }
    if (problems.length) throw new Error(problems.join('\n'));
  } finally {
    await browser.close();
  }
}

// Notes that move on while the slide stays: each press shows those of its
// step, and the audience view keeps its picture.
async function stagedNotes() {
  const [, url, presenterUrl] = process.argv.slice(2);
  const browser = await chromium.launch();
  const problems = [];
  try {
    const a = await open(browser, url, problems);
    const p = await open(browser, presenterUrl, problems, 'folioPresenter');
    const canvas = () => a.evaluate(() => document.querySelector('#slide canvas').toDataURL());
    const shows = (step, notes) => p.until(
      (r) => r.slide === 0 && r.step === step && JSON.stringify(r.notes) === JSON.stringify(notes),
      `the notes of step ${step}`,
    );
    await a.until((r) => r.slide === 0 && r.step === 1 && !r.holes, 'the first step');
    await shows(1, ['General.']);
    const before = await canvas();
    for (const [step, note] of [[2, 'Second.'], [3, 'Third.']]) {
      a.reports.length = 0;
      await a.keyboard.press('ArrowRight');
      await a.until((r) => r.step === step && !r.holes, `step ${step}`);
      await shows(step, ['General.', note]);
      const text = await p.$eval('#notes', (e) => e.textContent);
      if (text !== `General.${note}`) problems.push(`the notes of step ${step} read ${text}`);
      if (await canvas() !== before) problems.push(`step ${step} changed the slide`);
    }
    p.reports.length = 0;
    await a.keyboard.press('ArrowLeft');
    await shows(2, ['General.', 'Second.']);
    if (problems.length) throw new Error(problems.join('\n'));
  } finally {
    await browser.close();
  }
}

async function longSlides() {
  const [, url, presenterUrl] = process.argv.slice(2);
  const browser = await chromium.launch();
  const problems = [];
  const places = [
    [0, 1, 0], [1, 1, 0], [1, 2, 0], [1, 2, 1], [2, 1, 0], [2, 1, 1], [2, 2, 1],
    [3, 1, 0], [3, 1, 1], [4, 1, 0],
  ].map(([slide, step, part]) => ({ slide, step, part }));
  try {
    const a = await open(browser, url, problems);
    const p = await open(browser, presenterUrl, problems, 'folioPresenter');
    const animated = [];
    await a.exposeFunction('folioAnimated', (r) => animated.push(r));
    const canvas = () => a.evaluate(() => document.querySelector('#slide canvas').toDataURL());
    // Presses a key and waits until both views show the place.
    const press = async (key, place) => {
      a.reports.length = 0;
      p.reports.length = 0;
      await a.keyboard.press(key);
      await a.until((r) => same(r, place) && !r.holes, `${JSON.stringify(place)} after ${key}`);
      return p.until((r) => same(r, place), `${JSON.stringify(place)} in the presenter view`);
    };
    await a.until((r) => same(r, places[0]) && !r.holes, 'the first slide');
    await p.until((r) => same(r, places[0]) && r.outline, 'the first slide in the presenter view');
    for (let i = 1; i < places.length; i++) {
      const before = await canvas();
      const shown = await press('ArrowRight', places[i]);
      if (i + 1 < places.length ? !same(shown.next, places[i + 1]) : shown.next !== null) {
        throw new Error(`what comes after ${JSON.stringify(places[i])} is ${JSON.stringify(shown.next)}`);
      }
      if (i === 3) {
        // The second page of the second slide, told apart from its steps.
        if (await canvas() === before) throw new Error('the second page looks like the first');
        const text = await p.textContent('#place');
        if (!text.includes('step 2 of 2') || !text.includes('page 2 of 2')) throw new Error(`the place reads ${text}`);
      }
      if (i === 2) {
        const label = await p.textContent('#next-label');
        if (label !== 'Next: page 2 of 2') throw new Error(`what comes next reads ${label}`);
      }
      if (i === 4 && await a.evaluate(() => document.querySelectorAll('#runtime .dynamic').length)) {
        throw new Error('the slider is on the page before its own');
      }
      if (i === 5) {
        const value = () => a.evaluate(() => document.querySelector('#mirror [role="slider"]')?.getAttribute('aria-valuenow'));
        await a.waitForFunction(() => document.querySelector('#runtime .dynamic'), null, { timeout: TIMEOUT });
        if (await value() !== '30') throw new Error(`the slider starts at ${await value()}`);
        const box = await a.locator('#runtime .dynamic').boundingBox();
        await a.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
        await a.mouse.down();
        await a.mouse.move(box.x + box.width + 5, box.y + box.height / 2, { steps: 4 });
        await a.mouse.up();
        await a.waitForFunction(() => document.querySelector('#mirror [role="slider"]')?.getAttribute('aria-valuenow') === '60', null, { timeout: TIMEOUT });
        // Escape gives the arrow keys back to the deck.
        await a.keyboard.press('Escape');
      }
      if (i === 7) {
        await a.waitForTimeout(300);
        if (animated.some((r) => r.slide === 3)) throw new Error('the animation runs before its page is shown');
      }
      if (i === 8) {
        for (const end = Date.now() + TIMEOUT; !animated.some((r) => r.slide === 3 && r.part === 1);) {
          if (Date.now() > end) throw new Error('the animation on the second page does not play');
          await a.waitForTimeout(50);
        }
      }
    }
    for (let i = places.length - 2; i >= 0; i--) await press('ArrowLeft', places[i]);
    // End is the deck's last place and Home its first; back from a slide
    // jumped to by its number is the last page of the slide before.
    await press('End', places[places.length - 1]);
    await press('Home', places[0]);
    await a.keyboard.press('3');
    await press('Enter', places[4]);
    await press('ArrowLeft', places[3]);
    if (problems.length) throw new Error(problems.join('\n'));
  } finally {
    await browser.close();
  }
}

async function sync() {
  const [, url] = process.argv.slice(2);
  const browser = await chromium.launch();
  const problems = [];
  try {
    const a = await open(browser, url, problems);
    const b = await open(browser, url, problems);
    const value = (page) => page.evaluate(() => {
      const el = document.querySelector('#mirror [role="slider"]');
      return el ? el.getAttribute('aria-valuenow') : null;
    });
    const canvas = (page) => page.evaluate(() => document.querySelector('#slide canvas').toDataURL());
    // Waits until both windows show the same value twice in a row, and
    // returns it.
    const synced = async (what, accept = () => true) => {
      const deadline = Date.now() + TIMEOUT;
      let was = null;
      for (;;) {
        const [va, vb] = [await value(a), await value(b)];
        if (va !== null && va === vb && va === was && accept(va)) return va;
        if (Date.now() > deadline) throw new Error(`timed out waiting for ${what}: ${va} and ${vb}`);
        was = va;
        await a.waitForTimeout(50);
      }
    };
    for (const page of [a, b]) {
      await page.waitForFunction(() => document.querySelectorAll('#runtime .dynamic').length === 6, null, { timeout: TIMEOUT });
    }
    const first = await synced('the slider at its default', (v) => v === '45');
    const box = await a.evaluate(() => {
      const r = document.querySelectorAll('#runtime .dynamic')[0].getBoundingClientRect();
      return { x: r.left, y: r.top, w: r.width, h: r.height };
    });
    const y = box.y + box.h / 2;
    await a.mouse.move(box.x + 1, y);
    await a.mouse.down();
    // The drag, a few points at a time, with the mouse held: the second
    // window follows each value the first shows.
    const seen = [first];
    for (const along of [0.2, 0.35, 0.5, 0.65, 0.8, 0.95, 1.2]) {
      await a.mouse.move(box.x + box.w * along, y, { steps: 4 });
      const v = await synced(`the slider ${Math.round(along * 100)}% along`, (v) => v !== seen[seen.length - 1]);
      console.log(`slider ${v}`);
      seen.push(v);
    }
    await a.mouse.up();
    const end = await synced('the slider let go', (v) => v === '80');
    if (new Set(seen).size < 5) throw new Error(`too few values followed: ${seen.join(' ')}`);
    // The same page in both: the painted page, drawn once its glyphs are
    // here.
    const deadline = Date.now() + TIMEOUT;
    for (;;) {
      const [ca, cb] = [await canvas(a), await canvas(b)];
      if (ca === cb) break;
      if (Date.now() > deadline) throw new Error(`the windows show different slides at ${end}`);
      await a.waitForTimeout(100);
    }
    if (problems.length) throw new Error(problems.join('\n'));
  } finally {
    await browser.close();
  }
}

// Runs an animation in the audience view (#1306): goes to the slide before
// slide <slide> (counted from 0) by typing its number and Enter, which has
// the server sample the next slide's animations, waits until the view has
// that table, every frame of it, goes to slide <slide> the same way and
// steps forward <steps> times, which starts the animation; then records each frame `animate.js` draws
// until the animation ends. It must play at 60 fps, never slower than 30
// fps, the hard limit (SPEC §14.1): no frame more than two frames at 60 Hz
// after the one before, and frames drawn within half a frame. On an idle
// machine it draws every frame of the table a frame apart; the test suite
// runs other browsers beside it, so it allows a quarter of a frame more
// on average and a quarter of the table's frames left out, a loaded
// machine's skipped frames. Draw times are wall times, which a loaded
// machine stretches when it takes the page's thread away for a moment, so
// the half frame binds 95 in 100 of the draws, and every draw must still
// end within the frame it was drawn for (#1441). The server must send no
// page while it plays. It prints `animation <frames> <average ms> <worst
// ms> <median draw ms> <95th percentile draw ms> <worst draw ms>`.
async function animation() {
  const [, url, slideArg, stepsArg] = process.argv.slice(2);
  const slide = Number(slideArg);
  const steps = Number(stepsArg || 0);
  const browser = await chromium.launch();
  const problems = [];
  try {
    // The last script arrives late: the view must still ask for the tables.
    const a = await open(browser, url, problems, 'folioPresented', {}, '/animate.js');
    const drawn = [];
    await a.exposeFunction('folioAnimated', (r) => drawn.push(r));
    await a.until((r) => r.slide === 0 && r.step === 1 && !r.holes, 'the first step without holes');
    if (slide > 1) {
      for (const key of String(slide)) await a.keyboard.press(key);
      await a.keyboard.press('Enter');
      await a.until((r) => r.slide === slide - 1 && r.step === 1, `slide ${slide}`);
    }
    await a.waitForFunction((s) => {
      const table = animationTables.get(s);
      return !!table && table.animations.every((x) => x.lists.every((l) => l.slice(0, -1).every(Boolean)));
    }, slide, { timeout: TIMEOUT });
    const table = await a.evaluate((s) => animationTables.get(s).animations.map((x) => ({
      frames: x.frames, duration: x.duration,
    })), slide);
    // Painted pages that reach the view while it plays.
    await a.evaluate(() => {
      window.paintedWhilePlaying = 0;
      const plain = runtimePage;
      runtimePage = (...args) => { window.paintedWhilePlaying++; return plain(...args); };
    });
    for (const key of String(slide + 1)) await a.keyboard.press(key);
    await a.keyboard.press('Enter');
    await a.until((r) => r.slide === slide && r.step === 1, `slide ${slide + 1}`);
    for (let i = 0; i < steps; i++) {
      await a.keyboard.press('ArrowRight');
      await a.until((r) => r.slide === slide && r.step === i + 2, `step ${i + 2}`);
    }
    drawn.length = 0;
    const longest = Math.max(...table.map((x) => x.duration));
    // Until the last frame of the table is drawn, or past the duration.
    const deadline = Date.now() + longest + 5000;
    for (;;) {
      const last = drawn[drawn.length - 1];
      if (last && last.frames.every((k, i) => k >= table[i].frames)) break;
      if (Date.now() > deadline) throw new Error(`the animation did not end: ${drawn.length} frames drawn`);
      await a.waitForTimeout(100);
    }
    // The frames while it moved: from the first that moved on from frame
    // 0 to the first at the end.
    const playing = drawn.filter((r) => r.slide === slide);
    const gaps = [];
    for (let i = 1; i < playing.length; i++) gaps.push(playing[i].at - playing[i - 1].at);
    const span = playing[playing.length - 1].at - playing[0].at;
    const average = span / Math.max(1, gaps.length);
    const worst = Math.max(0, ...gaps);
    const draws = playing.map((r) => r.ms).sort((x, y) => x - y);
    // The draw time that `share` of the draws take at most.
    const percentile = (share) => draws.length ? draws[Math.ceil(share * draws.length) - 1] : 0;
    const medianDraw = percentile(0.5);
    const slowDraw = percentile(0.95);
    const worstDraw = Math.max(0, ...draws);
    const distinct = new Set(playing.map((r) => r.frames.join(','))).size;
    const wanted = table.reduce((n, x) => n + x.frames, 0);
    console.log(`animation ${playing.length} ${average.toFixed(2)} ${worst.toFixed(2)} ${medianDraw.toFixed(2)} ${slowDraw.toFixed(2)} ${worstDraw.toFixed(2)}`);
    const late = [];
    if (average > FRAME * 1.25) late.push(`${average.toFixed(1)} ms a frame on average`);
    if (worst > 2 * FRAME + 1) late.push(`a frame ${worst.toFixed(1)} ms after the one before`);
    if (slowDraw > FRAME / 2) late.push(`one frame in 20 took ${slowDraw.toFixed(1)} ms or more to draw`);
    if (worstDraw > FRAME) late.push(`a frame took ${worstDraw.toFixed(1)} ms to draw`);
    if (distinct < wanted * 0.75) late.push(`${distinct} of ${wanted} frames drawn`);
    const painted = await a.evaluate(() => window.paintedWhilePlaying);
    if (painted) late.push(`${painted} pages painted by the server while it played`);
    if (late.length) throw new Error(`the animation did not play at 60 fps: ${late.join('; ')}`);
    if (problems.length) throw new Error(problems.join('\n'));
  } finally {
    await browser.close();
  }
}

async function main() {
  if (process.argv[2] === 'animation') return animation();
  if (process.argv[2] === 'presenter') return presenterView();
  if (process.argv[2] === 'sync') return sync();
  if (process.argv[2] === 'pages') return longSlides();
  if (process.argv[2] === 'notes') return stagedNotes();
  if (process.argv[2] === 'effects') return effects();
  if (process.argv[2] === 'deck-effects') return deckEffects();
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
      await b.until((s) => same(s, r), `slide ${r.slide + 1} step ${r.step} in the second window`);
    }
    if (late.length) throw new Error(`steps not drawn within a frame: ${late.join('; ')}`);
    // Back one step.
    const before = a.reports[a.reports.length - 1];
    a.reports.length = 0;
    await a.keyboard.press('ArrowLeft');
    const back = await a.until((r) => r.ms !== null, 'the step back');
    if (same(back, before)) throw new Error('the left arrow did not go back');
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
