// The harness of Folio Studio's end-to-end tests (#159, SPEC §14.2):
// Playwright drives Studio as a user does, through its window, its
// keyboard and the Chrome DevTools protocol's input methods.
//
// `launch(corpus)` copies a project of `tests/corpus` to a temporary
// folder and starts Studio on it (`dist/main/main.js`, so `npm run build`
// first) with the addon `FOLIO_NODE_ADDON` names. Without Playwright,
// Electron's binary, the addon or, on Linux, a display, `missing()` says
// why and the tests skip. `cargo test -p folio-node --test it studio_e2e::`
// runs them with the addon built beside the tests, under `xvfb-run` where
// there is no display.

import { cpSync, existsSync, mkdtempSync, rmSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";

const require = createRequire(import.meta.url);
const here = import.meta.dirname;
export const repository = join(here, "../..");
const main = join(here, "../dist/main/main.js");

function tools() {
  let playwright = null;
  let electron = null;
  // The workspace's playwright-core (Electron needs no browser of its
  // own), or a Playwright installed beside it.
  for (const name of ["playwright-core", "playwright"]) {
    try {
      playwright = require(name);
      break;
    } catch {
      // Not installed.
    }
  }
  try {
    electron = require("electron");
  } catch {
    // Not installed.
  }
  return { playwright, electron };
}

/** Why the tests cannot run here, or null. */
export function missing() {
  const { playwright, electron } = tools();
  if (!playwright) return "Playwright is not installed";
  if (typeof electron !== "string" || !existsSync(electron)) {
    return "Electron's binary is not installed (node node_modules/electron/install.js)";
  }
  if (!existsSync(main)) return "Studio is not built (npm run build -w @folio/studio)";
  const addon = process.env.FOLIO_NODE_ADDON;
  if (!addon || !existsSync(addon)) return "FOLIO_NODE_ADDON names no built addon";
  if (process.platform === "linux" && !process.env.DISPLAY && !process.env.WAYLAND_DISPLAY) {
    return "there is no display (run under xvfb-run)";
  }
  return null;
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/** UTF-8 bytes of a string, as the core counts offsets. */
export const bytes = (s) => Buffer.byteLength(s);

/**
 * Where `locator` stands once it has stopped moving: a panel drawn again
 * between finding an element and measuring it gives no box, and one still
 * being placed gives a box the pointer would then miss. With `scroll`, it is
 * scrolled into view first, again if a redraw takes the element away while
 * that is under way, where Playwright's own call fails.
 */
export async function steadyBox(locator, { scroll = false } = {}) {
  let last = null;
  for (const end = Date.now() + 10_000; Date.now() < end;) {
    await locator.waitFor();
    if (scroll) {
      try {
        await locator.scrollIntoViewIfNeeded();
      } catch (error) {
        if (!/not attached/u.test(String(error))) throw error;
        last = null;
        continue;
      }
    }
    const box = await locator.boundingBox();
    if (box && JSON.stringify(box) === JSON.stringify(last)) return box;
    last = box;
    await new Promise((done) => setTimeout(done, 50));
  }
  throw new Error(`${locator} never stood still: ${JSON.stringify(last)}`);
}

/**
 * Studio on a copy of `tests/corpus/<corpus>`: `{ app, window, root,
 * state, until, caretBefore, close }`. With `autosave` false, files are
 * written only by a save or as the session ends (#2033), for tests of what
 * is not saved yet. `switches` are Chromium's, such as for made-up cameras.
 */
export async function launch(corpus, { autosave = true, switches = [] } = {}) {
  const { playwright, electron } = tools();
  const dir = mkdtempSync(join(tmpdir(), "folio-e2e-"));
  const root = join(dir, "project");
  cpSync(join(repository, "tests/corpus", corpus), root, { recursive: true });
  const env = { ...process.env };
  // Electron refuses some of Node's options, and must not run as Node.
  delete env.NODE_OPTIONS;
  delete env.ELECTRON_RUN_AS_NODE;
  if (!autosave) env.FOLIO_STUDIO_AUTOSAVE = "off";
  // A profile of its own, so that what one run keeps (the window's layout,
  // #1567) does not reach the next.
  const args = [main, root, `--user-data-dir=${join(dir, "profile")}`, ...switches];
  // Chromium refuses its sandbox to root, as in a container.
  if (process.getuid?.() === 0) args.unshift("--no-sandbox");
  const app = await playwright._electron.launch({ executablePath: electron, args, env });
  const close = async () => {
    try {
      // Nobody is there to answer whether to close without saving.
      await app.evaluate(({ dialog }) => {
        dialog.showMessageBox = async () => ({ response: 1, checkboxChecked: false });
      }).catch(() => {});
      await app.close();
    } finally {
      // Windows holds the profile's files a moment after Studio has ended.
      try {
        rmSync(dir, { recursive: true, force: true, maxRetries: 20, retryDelay: 250 });
      } catch (error) {
        console.warn(`${dir} was left behind: ${error.message}`);
      }
    }
  };
  try {
    return await opened(app, root, close);
  } catch (error) {
    // A Studio that never lays out is closed, so that the test fails
    // rather than waits on it.
    await close().catch(() => {});
    throw error;
  }
}

async function opened(app, root, close) {
  const window = await app.firstWindow();
  const state = () => window.evaluate(() => window.folioStudio?.state() ?? null);
  /** Waits for `test(state)` to hold; fails with the last state after `ms`. */
  const until = async (what, test, ms = 30_000) => {
    const end = Date.now() + ms;
    let last = null;
    while (Date.now() < end) {
      last = await state();
      if (last && test(last)) return last;
      await sleep(50);
    }
    const shown = last && { ...last, text: last.text?.slice(0, 200), source: last.source?.slice(0, 200) };
    throw new Error(`timed out: ${what}\n${JSON.stringify(shown, null, 1)}`);
  };
  await until("the pages are laid out", (s) => s.laidOut && s.pages > 0, 90_000);
  await window.evaluate(() => window.folioStudio.panels.settled());
  /**
   * Puts the caret before `text` in the entry file's buffer, the page
   * editor focused; gives the buffer's text.
   */
  const caretBefore = async (text) => {
    const disk = (await state()).text;
    const at = disk.indexOf(text);
    if (at < 0) throw new Error(`\`${text}\` is not in main.fol`);
    await window.evaluate(async (offset) => {
      const studio = window.folioStudio;
      document.getElementById("editor").focus();
      await studio.session.select("main.fol", offset, offset);
      await studio.session.settled();
    }, bytes(disk.slice(0, at)));
    await window.locator("#editor").focus();
    return disk;
  };
  return { app, window, root, state, until, caretBefore, close };
}
