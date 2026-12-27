// Studio's smoke test, run by Electron (#145, #55):
//
//     electron dist/main/smoke.js <project> [variant] [--screenshot page1.png]
//
// It copies the project to a temporary folder, starts Studio on it with the
// addon `FOLIO_NODE_ADDON` names, and checks in the running window:
//
// - the security settings: context isolation, a sandboxed renderer without
//   Node, the content security policy (on the page and on every answer of
//   the app's scheme: no inline script, no eval, no network), no remote
//   content, no navigation away and no new windows, links to the web handed
//   to the system browser;
// - that page 1 of the build is drawn exactly in the page editor, with ink
//   on it, beside the panels (inspector, diagnostics, source pane);
// - editing in place: ten characters typed as key presses into page 1 at
//   the caret, each through EditContext and the core process's buffer to
//   the source pane and page 1 drawn again; one undo taking the word back;
//   a save writing the file to the folder; and a change on disk reloaded
//   into the buffer, the source pane and the page through the watcher;
// - styling (#152): the style editor follows the caret to a heading and
//   changes the look of headings in the stylesheet's rule, the content
//   left as it was, and the master editor lists the page masters; the
//   step editor is mounted, hidden where the build has no slides;
// - variants and targets (#153): the mark scheme beside the exam, an edit
//   in either view reaching the other, and the Word outline of the exam
//   with its paragraphs' Word styles;
// - Edit source (#157): a right-click on the caret's text opens the pages'
//   menu, whose entry shows in the source pane where it is written;
// - accessibility and export (#158): the page in view mirrored for screen
//   readers, the command palette opened by its keys, filtered and run, and
//   every build exported to the folder.
// - drawings (#156): a drawing added to the source, opened by a double
//   click on its arrow, its start dragged on the page into the source, a
//   rectangle drawn with the drawing tools and deleted (#160);
// - formulas (#155): a formula added to the source, opened by a double
//   click, a square typed into it by keys, the formula and its caret
//   spoken, its source edited in the source field, and a new formula put
//   at the page's caret by Format > Formula;
// - presentation mode (#154): the mark scheme's deck presented, its
//   presenter and audience windows moved on together by a key, started
//   from a slide (#1571), and ended by Escape.
//
// It prints a JSON report on standard output and exits with 1 when a check
// fails. Without a display, run it under `xvfb-run`.

import { cpSync, existsSync, mkdtempSync, statSync } from "node:fs";
import { readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { app, type BrowserWindow, session } from "electron";

import { Studio } from "./app.js";
import { CSP, ORIGIN } from "./security.js";

// The arguments after this script's path; Chromium's switches may stand anywhere.
const script = fileURLToPath(import.meta.url);
const args = process.argv.slice(process.argv.findIndex((a) => resolve(a) === script) + 1)
  .filter((a) => !a.startsWith("--") || a === "--screenshot");
const shotAt = args.indexOf("--screenshot");
const screenshot = shotAt >= 0 ? args.splice(shotAt, 2)[1] : undefined;
const [source, variant = null] = args;
if (!source) {
  console.error("usage: electron dist/main/smoke.js <project> [variant] [--screenshot file.png]");
  process.exit(2);
}

const failures: string[] = [];
const check = (ok: boolean, what: string) => { if (!ok) failures.push(what); };
const report: Record<string, unknown> = { failures };
const opened: string[] = [];

// Synchronously, so that Studio starts before the app is ready.
const dir = mkdtempSync(join(tmpdir(), "folio-studio-"));
const root = join(dir, "project");
cpSync(source, root, { recursive: true });

// The test saves by itself, and checks what is not saved yet.
process.env.FOLIO_STUDIO_AUTOSAVE = "off";
const studio = new Studio({ project: root, show: true, openExternal: (url) => opened.push(url) });
studio.start();

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** Runs a script in the page's world and gives its value. */
function page<T>(window: BrowserWindow, script: string): Promise<T> {
  return window.webContents.executeJavaScript(script, true) as Promise<T>;
}

/** Waits for `test` to hold, polling, for at most `ms`. */
async function until(what: string, test: () => Promise<boolean>, ms = 60_000): Promise<boolean> {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (await test()) return true;
    await sleep(50);
  }
  failures.push(`timed out: ${what}`);
  return false;
}

type State = {
  epoch: number; revision: number; laidOut: boolean; pages: number; modified: string[];
  text: string | null; source: string | null; diagnostics: number; status: string; inspector: string;
  pageOne: { exact: boolean; dark: number; width: number; paints: number } | null;
  edited: { path: string; range: { start: number; end: number } } | null;
  mirror: { page: number; text: string; html: string } | null;
  palette: string[] | null;
  touches: { kind: string; path: string | null; detail: string | null }[];
  squiggles: number; overlaid: number; misspellings: string[]; suggestions: string[] | null;
  comments: { text: string; resolved: boolean }[]; highlights: number;
  definitions: { name: string; params: string | null; expr: string; value: string | null }[];
  styled: { name: string; formatting: string; rules: number } | null; masters: number;
  stepEditor: { slides: number; error: string | null } | null;
  view: string; outline: { paragraphs: number; styles: string[] } | null;
  compare: { variant: string | null; laidOut: boolean; pages: number; text: string | null } | null;
};
const state = (window: BrowserWindow) =>
  page<State | null>(window, "window.folioStudio ? window.folioStudio.state() : null");
/** Page 1 drawn exactly from the text as it stands, after `paints` paints. */
const pageOneShows = async (window: BrowserWindow, paints = 0) => {
  const s = await state(window);
  return !!s?.pageOne && s.laidOut && s.pageOne.exact && s.pageOne.paints > paints;
};

/** Presses a key in the window, as the keyboard does. */
function press(window: BrowserWindow, key: string): void {
  window.webContents.sendInputEvent({ type: "keyDown", keyCode: key });
  if (key.length === 1) window.webContents.sendInputEvent({ type: "char", keyCode: key });
  window.webContents.sendInputEvent({ type: "keyUp", keyCode: key });
}

/** Every check, in order: each part goes on from the window as the one before left it. */
async function run(): Promise<void> {
  const window = await studio.whenReady();
  report.addon = process.env.FOLIO_NODE_ADDON ?? null;
  report.osSandbox = !app.commandLine.hasSwitch("no-sandbox");

  await checkSecurity(window);
  if (!(await drawPageOne(window))) return;
  const typed = await typeOnPage(window);
  if (typed === null) return;
  const changed = await saveAndWatch(window, typed);
  await checkSpelling(window, changed);
  await comment(window);
  await defineValue(window);
  const content = await styleHeading(window);
  await compareVariants(window, content);
  await showWordOutline(window);
  await showHidden(window);
  await editSource(window, content);
  await mirrorPage(window);
  await usePalette(window);
  await exportAll(window);
  await editDrawing(window, content);
  await editFormula(window);
  await present();
}

/** Isolation, the sandbox, the content security policy and the way out to the web. */
async function checkSecurity(window: BrowserWindow): Promise<void> {
  // The preferences Electron reports where it does, else those the window was made with.
  const contents = window.webContents as unknown as { getLastWebPreferences?: () => Electron.WebPreferences | null };
  const prefs = contents.getLastWebPreferences?.() ?? studio.preferences.get(window) ?? {};
  report.preferencesFrom = contents.getLastWebPreferences ? "electron" : "studio";
  check(prefs.contextIsolation === true, "context isolation is on");
  check(prefs.sandbox === true, "the renderer is sandboxed");
  check(prefs.nodeIntegration === false, "no Node integration in the renderer");
  check(prefs.nodeIntegrationInWorker === false, "no Node integration in workers");
  check(prefs.webviewTag === false, "no <webview>");
  await until("the renderer starts", async () => (await state(window)) !== null);
  const globals = await page<string[]>(window,
    "[typeof require, typeof process, typeof module, typeof Buffer, typeof global]");
  check(globals.every((g) => g === "undefined"), `no Node globals in the page (${globals.join(", ")})`);
  const bridge = await page<string>(window, "Object.keys(window.studio).sort().join()");
  check(bridge === "about,chooseFile,components,connect,endPresentation,newProject,onCommand,onFlush,onPresentationEnded,onProblem,openProject,present,status,templates", `the preload exposes only its calls (${bridge})`);
  const answer = await session.defaultSession.fetch(`${ORIGIN}/index.html`);
  check(answer.headers.get("content-security-policy") === CSP, "the app's scheme answers with the policy");
  check((await session.defaultSession.fetch(`${ORIGIN}/../main/app.js`)).status === 404,
    "the app's scheme serves nothing outside the build");
  check(await page<boolean>(window, `(() => {
    const s = document.createElement("script");
    s.textContent = "window.inlineRan = true";
    document.head.append(s);
    return window.inlineRan === undefined;
  })()`), "inline script is refused");
  check(await page<boolean>(window, "(() => { try { eval('1'); return false; } catch { return true; } })()"),
    "eval is refused");
  check(await page<boolean>(window, "fetch('https://example.com/').then(() => false, () => true)"),
    "the page cannot reach the network");
  check(await page<boolean>(window, `new Promise((resolve) => {
    const image = new Image();
    image.onload = () => resolve(false);
    image.onerror = () => resolve(true);
    image.src = "https://example.com/remote.png";
  })`), "remote images are refused");
  check(await page<boolean>(window, "window.open('https://example.com/opened') === null"),
    "the page opens no window");
  await page(window, "void (location.href = 'https://example.com/navigated')");
  await sleep(300);
  check(window.webContents.getURL() === `${ORIGIN}/index.html`, "the page cannot navigate away");
  check(opened.includes("https://example.com/opened") && opened.includes("https://example.com/navigated"),
    `links to the web go to the system browser (${opened.join(", ")})`);
}

/** Page 1 drawn beside the panels, with nothing modified; whether there is a page to go on with. */
async function drawPageOne(window: BrowserWindow): Promise<boolean> {
  if (variant !== null) {
    await page(window, `window.folioStudio.panels.builds.choose({ variant: ${JSON.stringify(variant)} })`);
  }
  if (!(await until("page 1 is drawn", () => pageOneShows(window)))) {
    report.state = await state(window);
    return false;
  }
  await until("the panels are ready", async () => (await page<boolean>(window,
    "window.folioStudio.panels.settled().then(() => true)")));
  const first = (await state(window))!;
  report.pages = first.pages;
  report.diagnostics = first.diagnostics;
  report.pageOne = first.pageOne;
  check(first.pageOne!.width > 300 && first.pageOne!.dark > 2000, "page 1 has text drawn on it");
  check(first.source !== null && first.source === first.text, "the source pane shows the entry's buffer");
  check(first.modified.length === 0, "nothing is modified yet");
  if (screenshot) await writeFile(screenshot, (await window.webContents.capturePage()).toPNG());
  return true;
}

/** The keys pressed on page 1. */
const KEYS = 20;

/**
 * `KEYS` characters typed at the caret of page 1, reaching the source, and the
 * word undone in one step; the text typed, or null where a key was not drawn.
 */
async function typeOnPage(window: BrowserWindow): Promise<string | null> {
  const disk = await readFile(join(root, "main.fol"), "utf8");
  const at = Buffer.byteLength(disk.slice(0, disk.indexOf("Answer *all*")));
  await page(window, `(async () => {
    const studio = window.folioStudio;
    document.getElementById("editor").focus();
    await studio.session.select("main.fol", ${at}, ${at});
    await studio.session.settled();
  })()`);
  await until("the inspector shows the caret's element", async () => (await state(window))!.inspector !== "");
  window.focus();
  window.webContents.focus();
  await watchTyping(window);
  for (let i = 0; i < KEYS; i++) {
    press(window, "x");
    // Each keystroke is drawn before the next, so that none merge; a quick
    // typist's keys come 120 ms apart, within the pause before the full
    // layout, so the next one starts from the fast path's page.
    const drawn = await until(`key press ${i + 1} reaches the page`, async () =>
      (await page<number>(window, "window.typingSamples.length")) > i, 20_000);
    if (!drawn) return null;
    await sleep(120);
  }
  await reportTyping(window);
  const want = disk.replace("Answer *all*", `${"x".repeat(KEYS)}Answer *all*`);
  check(await until("the full layout follows the typing", async () => {
    const s = (await state(window))!;
    return s.text === want && s.laidOut && !!s.pageOne?.exact;
  }, 20_000), "the pages are laid out in full after a pause in typing");
  const typed = want;
  check(await until("the source pane shows the typing", async () => (await state(window))!.source === typed, 5_000),
    "typing on the page changes the source");
  check((await state(window))!.modified.includes("main.fol"), "the buffer is modified");
  check(await readFile(join(root, "main.fol"), "utf8") === disk, "nothing is written before a save");
  await undoTyping(window, disk);
  return typed;
}

/**
 * Each key event's time, the time the canvas of the page it changed was
 * painted with it (SPEC §12.4, #147), by the paint's own timestamp, and
 * the start of the next frame, when the frame with the paint has been
 * presented, as packages/editor/test/typing.mjs times them: the first
 * paint of that page (of any page, for an edit without the fast path's
 * page) after the session's change that shows a new list. Whether the edit took
 * the typing fast path is whether its event brought a page.
 */
async function watchTyping(window: BrowserWindow): Promise<void> {
  await page(window, `(() => {
    const studio = window.folioStudio;
    const editor = document.getElementById("editor");
    window.typingSamples = [];
    let pending = null;
    // The sample still waiting for its paint: a newer edit ends its wait,
    // and it counts as not drawn.
    let waiting = null;
    editor.addEventListener("keydown", (e) => {
      pending = { key: e.timeStamp, fast: false };
    }, { capture: true });
    studio.session.subscribe((change) => {
      if (!pending || change.kind !== "text") return;
      if (waiting) waiting();
      const sample = pending;
      pending = null;
      sample.fast = Boolean(change.event && change.event.page);
      // The paint that shows the edit: the next list of the fast path's
      // page, or without it (or with a page not made yet) any page's.
      const pages = [...editor.shadowRoot.querySelectorAll("folio-page")];
      const fast = sample.fast && change.event.page.index < pages.length;
      const index = fast ? change.event.page.index : null;
      const watched = index === null ? pages : pages.slice(index, index + 1);
      // Any list after the edit holds it: the fast path's page or a layout's.
      const before = pages.map((p) => p.list);
      const shows = (p) => p.list !== before[pages.indexOf(p)];
      const stop = (painted) => {
        for (const page of watched) page.removeEventListener("folio-painted", done);
        waiting = null;
        sample.painted = painted;
        if (painted === null) {
          sample.drawn = null;
          window.typingSamples.push(sample);
          return;
        }
        // The pixels are on screen once the frame the paint was made in is
        // presented: at the start of the next frame.
        requestAnimationFrame(() => {
          sample.drawn = performance.now();
          window.typingSamples.push(sample);
        });
      };
      const done = (e) => {
        if (e.detail.current && shows(e.currentTarget)) stop(e.detail.time);
      };
      for (const page of watched) page.addEventListener("folio-painted", done);
      waiting = () => stop(null);
    });
  })()`);
}

/** How long the keys took to be drawn, and that each took the typing fast path. */
async function reportTyping(window: BrowserWindow): Promise<void> {
  type Sample = { key: number; painted: number; drawn: number; fast: boolean };
  const all = await page<(Omit<Sample, "drawn" | "painted"> & { drawn: number | null; painted: number | null })[]>(
    window, "window.typingSamples");
  const samples = all.filter((s): s is Sample => s.drawn !== null && s.painted !== null);
  const summary = (xs: number[]) => {
    const sorted = [...xs].sort((a, b) => a - b);
    const q = (p: number) => sorted[Math.min(sorted.length - 1, Math.ceil(p * sorted.length) - 1)]!;
    return { p50: Math.round(q(0.5) * 10) / 10, p95: Math.round(q(0.95) * 10) / 10, max: Math.round(sorted.at(-1)! * 10) / 10 };
  };
  // Two frames at 60 Hz (§14.1). The time is reported, not checked: a
  // machine loaded by other tests, as under scripts/check.sh, takes longer.
  const twoFrames = Math.round((2000 / 60) * 10) / 10;
  // The criterion is timed to the paint (#147); the start of the next
  // frame, once the frame holding the paint has been presented, beside it.
  const times = samples.map((s) => Math.round((s.painted - s.key) * 10) / 10);
  const keyPressToPaint = summary(times);
  const keyPressToNextFrame = summary(samples.map((s) => s.drawn - s.key));
  const fast = samples.filter((s) => s.fast).length;
  report.typing = { keystrokes: samples.length, fastPath: fast, keyPressToPaint, keyPressToNextFrame, twoFrames,
    withinTwoFrames: keyPressToPaint.p95 <= twoFrames, times };
  check(samples.length === KEYS, `every keystroke is drawn (${samples.length} of ${KEYS})`);
  check(fast === samples.length, `every keystroke takes the typing fast path (${fast} of ${samples.length})`);
}

/** Undo takes the typed word back in one step. */
async function undoTyping(window: BrowserWindow, disk: string): Promise<void> {
  await page(window, "window.folioStudio.command('undo')");
  check(await until("undo takes the word back", async () => {
    const s = (await state(window))!;
    return s.text === disk && s.source === disk && s.laidOut;
  }, 20_000), "undo restores the text");
}

/** The word typed again and saved, and a change on disk reloaded; the text then. */
async function saveAndWatch(window: BrowserWindow, typed: string): Promise<string> {
  await page(window, "window.folioStudio.command('redo')");
  await until("redo types the word again", async () => (await state(window))!.text === typed, 20_000);
  await page(window, "window.folioStudio.save()");
  check(await until("the save reaches the folder", async () =>
    (await readFile(join(root, "main.fol"), "utf8")) === typed, 10_000), "a save writes the file");
  check(await until("nothing is modified after the save", async () => (await state(window))!.modified.length === 0,
    5_000), "a save leaves nothing modified");
  const paints = (await state(window))!.pageOne!.paints;
  const changed = typed.replace("Answer *all*", "Changed on disk. Answer *all*");
  await writeFile(join(root, "main.fol"), changed);
  check(await until("a change on disk reaches the buffer", async () => {
    const s = (await state(window))!;
    return s.text === changed && s.source === changed;
  }, 20_000), "the buffer and the source pane reload a change on disk");
  check(await until("a change on disk is drawn", () => pageOneShows(window, paints), 20_000),
    "the watcher brings a change on disk to the page");
  return changed;
}

/**
 * The exam has two words the dictionary lacks, "constantan" and
 * "antinodes": each is marked with a squiggle after the layout.
 */
async function checkSpelling(window: BrowserWindow, changed: string): Promise<void> {
  check(await until("misspelled words are marked", async () => {
    const s = (await state(window))!;
    return s.laidOut && s.misspellings.includes("antinodes") && s.squiggles >= 2 && s.overlaid >= 1;
  }, 20_000), "misspelled words are marked with squiggles on their pages");
  const spelled = (await state(window))!;
  report.spelling = { misspellings: spelled.misspellings, squiggles: spelled.squiggles };
  const inWord = Buffer.byteLength(changed.slice(0, changed.indexOf("antinodes") + 3));
  await page(window, `window.folioStudio.session.select("main.fol", ${inWord}, ${inWord})`);
  check(await until("suggestions are offered for the word at the caret", async () =>
    ((await state(window))!.suggestions ?? []).length > 0, 10_000), "the caret in a misspelled word offers suggestions");
  const suggestions = (await state(window))!.suggestions ?? [];
  (report.spelling as Record<string, unknown>).suggestions = suggestions;
  if (suggestions.length > 0) {
    await page(window, `document.querySelector("#spelling .suggestions button").click()`);
    const corrected = changed.replace("antinodes", suggestions[0]!);
    check(await until("a suggestion corrects the word", async () => {
      const s = (await state(window))!;
      // Checked again after the correction: the other word is still marked.
      return s.text === corrected && s.source === corrected && s.laidOut && !s.misspellings.includes("antinodes")
        && s.misspellings.includes("constantan") && s.squiggles >= s.misspellings.length;
    }, 20_000), "choosing a suggestion corrects the word and its squiggle goes");
  }
}

/**
 * A comment on the selected word is written in the source as a remark,
 * listed in the panel and drawn over the page; undo takes it away.
 */
async function comment(window: BrowserWindow): Promise<void> {
  const uncommented = (await state(window))!.text!;
  const word = uncommented.indexOf("Changed on disk");
  const wordStart = Buffer.byteLength(uncommented.slice(0, word));
  await page(window, `window.folioStudio.session.select("main.fol", ${wordStart}, ${wordStart + 7})`);
  await page(window, "window.folioStudio.comments.add('Is this right?')");
  check(await until("the comment is written, listed and drawn", async () => {
    const s = (await state(window))!;
    return s.text !== null && /Changed(\}\?|\/\*\?) [^*]*Is this right\? \*\//u.test(s.text) && s.laidOut
      && s.comments.some((c) => c.text === "Is this right?") && s.highlights >= 1;
  }, 20_000), "a comment on the selection is written in the source and drawn over its page");
  report.comments = { highlights: (await state(window))!.highlights };
  await page(window, "window.folioStudio.command('undo')");
  check(await until("undo takes the comment away", async () => {
    const s = (await state(window))!;
    return s.text === uncommented && s.laidOut && s.comments.length === 0 && s.highlights === 0;
  }, 20_000), "undo takes the comment and its highlight away");
}

/**
 * A constant is defined from the Definitions panel, typed into its
 * fields, set again as an expression whose value the panel shows, and
 * undone, without the source pane (#160).
 */
async function defineValue(window: BrowserWindow): Promise<void> {
  const undefined_ = (await state(window))!.text!;
  await page(window, "window.folioStudio.command('define-value')");
  const defined = await page<boolean>(window, `(() => {
    const panel = document.getElementById("definitions").shadowRoot;
    const name = panel.querySelector('input[data-key^="new-name:"]');
    const value = panel.querySelector('textarea[data-key^="expr:new:"]');
    if (!name || !value) return false;
    name.value = "speed";
    name.dispatchEvent(new Event("input"));
    value.value = "12";
    value.dispatchEvent(new Event("input"));
    panel.querySelector('button[data-key^="save:new:"]').click();
    return true;
  })()`);
  check(defined, "Format > New Definition opens the Definitions panel's fields");
  check(await until("the definition is written and listed", async () => {
    const s = (await state(window))!;
    return s.text !== null && s.text.includes("#let speed = 12\n") && s.laidOut
      && s.definitions.some((d) => d.name === "speed" && d.value === "12");
  }, 20_000), "a definition typed into the panel is written in the source and listed with its value");
  const reset = await page<boolean>(window, `(() => {
    const panel = document.getElementById("definitions").shadowRoot;
    const row = [...panel.querySelectorAll('button[part="definition"]')].find((b) => b.textContent.startsWith("speed = 12"));
    if (!row) return false;
    row.click();
    document.getElementById("definitions").draw();
    const value = panel.querySelector('textarea[data-key^="expr:"]');
    value.value = "6 * 2.5";
    value.dispatchEvent(new Event("input"));
    value.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter" }));
    return true;
  })()`);
  check(reset, "a definition's row opens its fields");
  check(await until("the definition is set as an expression", async () => {
    const s = (await state(window))!;
    return s.text !== null && s.text.includes("#let speed = 6 * 2.5\n")
      && s.definitions.some((d) => d.name === "speed" && /^15(\.0)?$/u.test(d.value ?? ""));
  }, 20_000), "setting a definition to an expression shows what it evaluates to");
  report.definitions = (await state(window))!.definitions;
  await page(window, "window.folioStudio.command('undo')");
  await page(window, "window.folioStudio.command('undo')");
  check(await until("undo takes the definition away", async () => {
    const s = (await state(window))!;
    return s.text === undefined_ && s.laidOut && !s.definitions.some((d) => d.name === "speed");
  }, 20_000), "undo takes both definition edits back");
}

/**
 * The caret in a heading: the style editor shows its rules, and setting
 * the heading rule's size edits the stylesheet, never the content (#152).
 * Gives the content.
 */
async function styleHeading(window: BrowserWindow): Promise<string> {
  const content = (await state(window))!.text!;
  const inHeading = Buffer.byteLength(content.slice(0, content.indexOf("= Data and formulae") + 4));
  await page(window, `window.folioStudio.session.select("main.fol", ${inHeading}, ${inHeading})`);
  check(await until("the style editor shows the heading", async () => {
    const styled = (await state(window))!.styled;
    return styled?.name === "heading" && styled.rules > 0;
  }, 20_000), "the style editor follows the caret to a heading and lists its rules");
  const styled = (await state(window))!.styled;
  report.styling = { element: styled, masters: (await state(window))!.masters };
  check((await state(window))!.masters > 0, "the master editor lists the project's masters");
  // The step editor (#154) is mounted, and hidden for a build without slides.
  check(await page<boolean>(window, `(() => {
    const editor = document.getElementById("step-editor");
    return editor.model === window.folioStudio.stepEditor && editor.getBoundingClientRect().width === 0;
  })()`) && (await state(window))!.stepEditor?.slides === 0, "the step editor is mounted and hidden for a paper");
  const made = await page<boolean>(window, `(async () => {
    const editor = window.folioStudio.styleEditor;
    const rule = editor.element.rules.find((r) => r.selector === "heading");
    return rule ? editor.setProperty(rule, "font-size", "16pt") : false;
  })()`);
  check(made, "the heading rule takes a new font size");
  check(await until("the stylesheet holds the new size", async () => {
    const sheet = await page<string | null>(window, 'window.folioStudio.session.text("styles/paper.fsty")');
    const s = (await state(window))!;
    return (sheet ?? "").includes("font-size: 16pt") && s.modified.includes("styles/paper.fsty") && s.laidOut;
  }, 20_000), "the style editor's change is in the stylesheet's buffer, laid out again");
  check((await state(window))!.text === content, "changing a heading's look leaves the content as it was");
  return content;
}

/** The mark scheme beside the exam: an edit in either reaches the other (#153). */
async function compareVariants(window: BrowserWindow, content: string): Promise<void> {
  await page(window, 'window.folioStudio.compareWith("markscheme")');
  check(await until("the mark scheme is laid out beside the exam", async () => {
    const c = (await state(window))!.compare;
    return c?.variant === "markscheme" && c.laidOut && c.pages > 0 && c.text === content;
  }, 30_000), "another variant is laid out beside the first");
  const besideAt = Buffer.byteLength(content.slice(0, content.indexOf("= Data and formulae")));
  await page(window, `window.folioStudio.compare.session.edit("main.fol", "Type",
    [{ op: "editSource", range: { start: ${besideAt}, end: ${besideAt} }, text: "Seen beside. " }])`);
  const beside = content.replace("= Data and formulae", "Seen beside. = Data and formulae");
  check(await until("an edit beside reaches the first view", async () => {
    const s = (await state(window))!;
    return s.text === beside && s.source === beside && s.laidOut && !!s.compare?.laidOut;
  }, 30_000), "an edit in the variant beside reaches the first view and its source");
  await page(window, `window.folioStudio.session.edit("main.fol", "Type",
    [{ op: "editSource", range: { start: ${besideAt}, end: ${besideAt + Buffer.byteLength("Seen beside. ")} }, text: "" }])`);
  check(await until("an edit in the first view reaches the one beside", async () => {
    const s = (await state(window))!;
    return s.text === content && s.compare?.text === content && !!s.compare.laidOut;
  }, 30_000), "an edit in the first view reaches the variant beside");
  await page(window, "window.folioStudio.compareWith(null)");
}

/** The exam's paragraphs with their Word styles (#153). */
async function showWordOutline(window: BrowserWindow): Promise<void> {
  await page(window, 'window.folioStudio.setView("outline")');
  check(await until("the Word outline is shown", async () => {
    const o = (await state(window))!.outline;
    return o !== null && o.paragraphs > 10 && o.styles.includes("Question");
  }, 30_000), "the Word outline lists the exam's paragraphs with their Word styles");
  report.outline = (await state(window))!.outline;
  await page(window, 'window.folioStudio.setView("pages")');
}

/**
 * With "Show hidden" ticked the exam's pages hold the mark scheme's
 * answers too, faded: more to draw; unticked, the exam's own pages again
 * (#153).
 */
async function showHidden(window: BrowserWindow): Promise<void> {
  const shownItems = "window.folioStudio.session.view().lists.reduce((n, l) => n + l.items.length, 0)";
  check(await until("the exam is laid out", async () => (await state(window))!.laidOut, 30_000), "the exam is laid out");
  const own = await page<number>(window, shownItems);
  await page(window, "window.folioStudio.hidden.set(true)");
  check(await until("the hidden content is faded in", async () =>
    (await state(window))!.laidOut && await page<number>(window, shownItems) > own, 30_000),
  "Show hidden lays the exam out with what it hides");
  await page(window, "window.folioStudio.hidden.set(false)");
  check(await until("the exam's own pages are back", async () =>
    (await state(window))!.laidOut && await page<number>(window, shownItems) === own, 30_000),
  "unticking Show hidden lays out the exam's own pages again");
}

/**
 * A right-click on the caret's text opens the pages' menu; its entry
 * opens the source pane where that text is written (#157).
 */
async function editSource(window: BrowserWindow, content: string): Promise<void> {
  const menuOpened = await page<boolean>(window, `(() => {
    const studio = window.folioStudio;
    const view = studio.session.view();
    const caret = view.caret;
    if (!caret) return false;
    const pages = studio.editor.shadowRoot.querySelectorAll("folio-page");
    const box = pages[caret.page].getBoundingClientRect();
    const list = view.lists[caret.page];
    const x = box.left + (caret.x + 1) * box.width / list.width;
    const y = box.top + (caret.y + caret.height / 2) * box.height / list.height;
    pages[caret.page].dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, composed: true, cancelable: true,
      clientX: x, clientY: y, button: 2 }));
    return !document.getElementById("page-menu").hidden;
  })()`);
  check(menuOpened, "a right-click on the pages opens their menu");
  await page(window, 'document.getElementById("edit-source").click()');
  check(await until("Edit source opens the source pane at the text", async () => {
    const s = (await state(window))!;
    if (!s.edited) return false;
    const { path, range } = s.edited;
    const written = Buffer.from(s.text ?? "").subarray(range.start, range.end).toString();
    const pane = await page<number>(window, 'document.getElementById("source").editor.state.selection.main.from');
    report.editSource = { path, written };
    return path === "main.fol" && written.length > 0 && content.includes(written)
      && pane === Buffer.from(s.text ?? "").subarray(0, range.start).toString().length;
  }, 10_000), "Edit source shows where the right-clicked text is written");
}

/** The page in view as a document of the semantic tree, for screen readers (#158). */
async function mirrorPage(window: BrowserWindow): Promise<void> {
  check(await until("the mirror reads the page in view", async () => {
    const m = (await state(window))!.mirror;
    return m !== null && m.text.includes("Physics: Paper 1") && /<h[1-6]>|role="heading"/u.test(m.html)
      && m.html.includes("<table>") && m.html.includes("<li>");
  }, 20_000), "the page in view is mirrored for screen readers: its title, lists and questions");
  const mirrored = (await state(window))!.mirror!;
  report.mirror = { page: mirrored.page, text: mirrored.text.slice(0, 200) };
  check(await page<boolean>(window, `(() => {
    const m = document.getElementById("mirror");
    return m.getAttribute("aria-label").startsWith("Text of page ") && m.getBoundingClientRect().width <= 1;
  })()`), "the mirror is named for its page and hidden from sight");
}

/** The command palette opened by its keys, filtered and run (#158). */
async function usePalette(window: BrowserWindow): Promise<void> {
  await page(window, "window.folioStudio.editor.focus()");
  window.webContents.sendInputEvent({ type: "keyDown", keyCode: "P", modifiers: ["control", "shift"] });
  window.webContents.sendInputEvent({ type: "keyUp", keyCode: "P", modifiers: ["control", "shift"] });
  check(await until("the palette opens", async () => ((await state(window))!.palette ?? []).length > 10, 5_000),
    "Ctrl+Shift+P opens the command palette");
  const titles = (await state(window))!.palette!;
  report.palette = titles.length;
  check(["File: Save", "File: Export All Builds", "View: Word Outline", "Format: Heading 1", "View: Show markscheme Beside"]
    .every((t) => titles.includes(t)), "the palette lists the window's actions, views, variants and exports");
  for (const ch of "actual size") press(window, ch);
  check(await until("typing filters the palette", async () => {
    const shown = (await state(window))!.palette;
    return shown !== null && shown[0] === "View: Actual Size";
  }, 5_000), "typing in the palette finds a command by its words");
  await page(window, "window.folioStudio.setZoom(1.5)");
  press(window, "Return");
  check(await until("Enter runs the command", async () =>
    (await state(window))!.palette === null && await page<number>(window, "window.folioStudio.zoom") === 1, 5_000),
    "Enter runs the command found and closes the palette");
}

/** Every build exported to the folder (#158). */
async function exportAll(window: BrowserWindow): Promise<void> {
  const exported = await page<{ files: { path: string | null; problem: string | null }[] }>(window,
    "window.folioStudio.exportBuilds(null)");
  const paths = exported.files.map((f) => f.path).filter((p): p is string => p !== null);
  report.exported = exported.files;
  check(paths.length > 0 && paths.every((p) => p.startsWith("out/")), "export writes the builds to the manifest's paths");
  check(await until("the exports reach the folder", async () =>
    paths.every((p) => existsSync(join(root, p)) && statSync(join(root, p)).size > 0), 20_000),
    "the exported files are in the project folder");
}

// Client coordinates of a page point, and a pointer event there.
const POINTER = `const studio = window.folioStudio;
  const at = (page, x, y) => {
    const el = studio.editor.shadowRoot.querySelectorAll("folio-page")[page];
    const box = el.getBoundingClientRect();
    const list = studio.session.view().lists[page];
    return { el, x: box.left + x * box.width / list.width, y: box.top + y * box.height / list.height };
  };
  const send = (type, page, x, y, Kind = PointerEvent) => {
    const p = at(page, x, y);
    p.el.dispatchEvent(new Kind(type, { bubbles: true, composed: true, cancelable: true, clientX: p.x, clientY: p.y,
      button: 0, buttons: type === "pointerup" ? 0 : 1, pointerId: 1, isPrimary: true }));
  };`;

/** The drawing's arrow on its page, in points, and the length of its unit. */
type Arrow = { page: number; from: { x: number; y: number }; to: { x: number; y: number }; unit: number };

/**
 * A drawing added at the end, opened by a double click on its arrow, its
 * start dragged one unit to the right: the new coordinates in the source
 * (#156). A rectangle and a baseline are drawn with the drawing's tools.
 */
async function editDrawing(window: BrowserWindow, content: string): Promise<void> {
  const drawn = "\n#draw(unit: 1cm)[#arrow((0, 0), (2, 0))]\n";
  const drawAt = Buffer.byteLength(content);
  await page(window, `window.folioStudio.session.edit("main.fol", "Type",
    [{ op: "editSource", range: { start: ${drawAt}, end: ${drawAt} }, text: ${JSON.stringify(drawn)} }])`);
  check(await until("the drawing is laid out", async () => {
    const s = (await state(window))!;
    return s.text === content + drawn && s.laidOut;
  }, 30_000), "a drawing added to the source is laid out");
  const arrow = await page<Arrow | null>(window, `(async () => {
    const studio = window.folioStudio;
    const g = await studio.client.graphic(studio.client.build, "main.fol", ${drawAt + 2});
    const part = g?.parts.find((p) => p.element === "arrow");
    return part ? { page: g.page, from: part.points[0].page, to: part.points[1].page, unit: g.unit[0] } : null;
  })()`);
  check(arrow !== null, "the core reads the drawing as parts");
  if (arrow) {
    const dragged = await dragArrow(window, content, drawn, arrow);
    await drawRectangle(window, content, dragged, drawAt);
    await setBaseline(window, drawAt);
    await page(window, `document.getElementById("editor").dispatchEvent(new KeyboardEvent("keydown",
      { key: "Escape", bubbles: true, composed: true }))`);
    check(await page<boolean>(window, "window.folioStudio.drawing?.open === false"), "Escape closes the drawing");
    check(await page<boolean>(window, `document.querySelector(".drawing-tools") === null`),
      "the drawing tools go with the drawing");
  }
}

/** The drawing opened by a double click and its arrow dragged; the text then. */
async function dragArrow(window: BrowserWindow, content: string, drawn: string, arrow: Arrow): Promise<string> {
  const middle = { x: (arrow.from.x + arrow.to.x) / 2, y: (arrow.from.y + arrow.to.y) / 2 };
  await page(window, `(() => { ${POINTER}
    send("dblclick", ${arrow.page}, ${middle.x}, ${middle.y}, MouseEvent);
  })()`);
  check(await until("a double click opens the drawing", async () =>
    page<boolean>(window, "window.folioStudio.drawing?.open === true"), 10_000), "a double click on a drawing opens it");
  await page(window, `(() => { ${POINTER}
    send("pointerdown", ${arrow.page}, ${arrow.from.x}, ${arrow.from.y});
    send("pointermove", ${arrow.page}, ${arrow.from.x + arrow.unit}, ${arrow.from.y});
    send("pointerup", ${arrow.page}, ${arrow.from.x + arrow.unit}, ${arrow.from.y});
  })()`);
  const dragged = content + drawn.replace("#arrow((0, 0)", "#arrow((1, 0)");
  check(await until("the drag is written", async () => {
    const s = (await state(window))!;
    report.drawing = { text: s.text?.slice(content.length) ?? null,
      status: await page<string>(window, 'document.getElementById("status").textContent') };
    return s.text === dragged && s.source === dragged && s.laidOut;
  }, 30_000), "dragging an arrow's end writes its new coordinates to the source");
  return dragged;
}

/**
 * The drawing tools (#160): the toolbar's Rectangle, a click in the
 * drawing making one at the arrow's head, then Delete taking it away.
 */
async function drawRectangle(window: BrowserWindow, content: string, dragged: string, drawAt: number): Promise<void> {
  check(await page<boolean>(window, `document.querySelector(".drawing-tools")?.getAttribute("role") === "toolbar"`),
    "the drawing tools show while a drawing is open");
  // The head as the drawing now stands: the drag moved its box.
  await page(window, `(async () => { ${POINTER}
    const g = await studio.client.graphic(studio.client.build, "main.fol", ${drawAt + 2});
    const head = g.parts.find((p) => p.element === "arrow").points[1].page;
    document.querySelector('.drawing-tools button[data-tool="rect"]').click();
    send("pointerdown", g.page, head.x, head.y);
    send("pointerup", g.page, head.x, head.y);
  })()`);
  const boxed = dragged.replace("(2, 0))", "(2, 0))\n  #shape(rect((2, 0), (4, 1)))\n");
  check(await until("the rectangle is written", async () => {
    const s = (await state(window))!;
    report.drawingTools = { text: s.text?.slice(content.length) ?? null,
      status: await page<string>(window, 'document.getElementById("status").textContent'),
      tool: await page<string>(window, 'document.querySelector(".drawing-tools [aria-pressed=true]")?.dataset.tool ?? null') };
    return s.text === boxed && s.laidOut;
  }, 30_000), "a click with the Rectangle tool writes a rectangle in the drawing");
  // It is selected once the drawing is read again, after its text shows;
  // Delete's button turns on with it.
  check(await until("the rectangle is selected", async () =>
    page<boolean>(window, `document.querySelector('.drawing-tools [data-tool="delete"]')?.disabled === false`), 30_000),
    "the new rectangle is selected");
  await page(window, `document.getElementById("editor").dispatchEvent(new KeyboardEvent("keydown",
    { key: "Delete", bubbles: true, composed: true }))`);
  check(await until("the rectangle is deleted", async () => {
    const s = (await state(window))!;
    return s.text !== boxed && s.text?.includes("#shape") === false && s.laidOut;
  }, 30_000), "Delete takes the selected part away");
}

/** The drawing's own baseline (#965): the toolbar's Baseline, a click at the arrow's height. */
async function setBaseline(window: BrowserWindow, drawAt: number): Promise<void> {
  await page(window, `(async () => { ${POINTER}
    const g = await studio.client.graphic(studio.client.build, "main.fol", ${drawAt + 2});
    const tail = g.parts.find((p) => p.element === "arrow").points[0].page;
    document.querySelector('.drawing-tools button[data-tool="baseline"]').click();
    send("pointerdown", g.page, tail.x, tail.y);
    send("pointerup", g.page, tail.x, tail.y);
  })()`);
  check(await until("the baseline is written", async () => {
    const s = (await state(window))!;
    return s.text?.includes("#draw(unit: 1cm, baseline: 0)[") === true && s.laidOut;
  }, 30_000), "a click with the Baseline tool writes the drawing's baseline");
}

/** A point of a page, in points from its top-left corner. */
type Spot = { page: number; x: number; y: number };

/**
 * A formula added at the end, opened by a double click on it, a square
 * typed after its last item by keys: the structure in the source (#155).
 */
async function editFormula(window: BrowserWindow): Promise<void> {
  const before = (await state(window))!.text ?? "";
  const formula = "\nThe sum $a + b$ here.\n";
  const formulaAt = Buffer.byteLength(before);
  await page(window, `window.folioStudio.session.edit("main.fol", "Type",
    [{ op: "editSource", range: { start: ${formulaAt}, end: ${formulaAt} }, text: ${JSON.stringify(formula)} }])`);
  check(await until("the formula is laid out", async () => {
    const s = (await state(window))!;
    return s.text === before + formula && s.laidOut;
  }, 30_000), "a formula added to the source is laid out");
  const glyph = await page<Spot | null>(window, `(async () => {
    const studio = window.folioStudio;
    // The formula may stand on a page out of view.
    await studio.session.showRange("main.fol", ${formulaAt}, ${formulaAt + Buffer.byteLength(formula)});
    const map = studio.session.caretMap;
    const file = map.paths.indexOf("main.fol");
    const s = map.segments.find((s) => s.file === file && s.start >= ${formulaAt + Buffer.byteLength("\nThe sum $")}
      && s.end <= ${formulaAt + Buffer.byteLength("\nThe sum $a + b")});
    if (!s) return null;
    const line = map.lines[s.line];
    return { page: line.page, x: (s.left + s.right) / 2, y: (line.top + line.bottom) / 2 };
  })()`);
  check(glyph !== null, "the formula's glyphs are on the caret map");
  if (glyph) {
    await typeSquare(window, before, glyph);
    await hearFormula(window);
    await editFormulaSource(window);
    await insertFormula(window);
  }
}

/** The formula opened by a double click, and a square typed into it by keys. */
async function typeSquare(window: BrowserWindow, before: string, glyph: Spot): Promise<void> {
  await page(window, `(() => {
    const studio = window.folioStudio;
    const el = studio.editor.shadowRoot.querySelectorAll("folio-page")[${glyph.page}];
    const box = el.getBoundingClientRect();
    const list = studio.session.view().lists[${glyph.page}];
    el.dispatchEvent(new MouseEvent("dblclick", { bubbles: true, composed: true, cancelable: true,
      clientX: box.left + ${glyph.x} * box.width / list.width, clientY: box.top + ${glyph.y} * box.height / list.height }));
  })()`);
  check(await until("a double click opens the formula", async () =>
    page<boolean>(window, "window.folioStudio.math?.open === true"), 10_000), "a double click on a formula opens it");
  for (const key of ["End", "^", "2"]) {
    await page(window, `document.getElementById("editor").dispatchEvent(new KeyboardEvent("keydown",
      { key: ${JSON.stringify(key)}, bubbles: true, composed: true, cancelable: true }))`);
  }
  check(await until("the square is written", async () => {
    const s = (await state(window))!;
    const written = (s.text ?? "").slice(before.length);
    report.formula = { text: written, status: await page<string>(window, 'document.getElementById("status").textContent') };
    return /\$a \+ b\^\(?2\)?\$/.test(written) && s.source === s.text && s.laidOut;
  }, 30_000), "keys typed into a formula write its structure to the source");
}

/**
 * A screen reader hears the formula in words once the pages are laid
 * out again, and the caret as it moves.
 */
async function hearFormula(window: BrowserWindow): Promise<void> {
  const said = () => page<string>(window, 'document.getElementById("math-speech")?.textContent ?? ""');
  check(await until("the formula is spoken", async () => {
    report.formulaSpeech = await said();
    return /^Formula: a plus b squared/u.test(report.formulaSpeech as string);
  }, 30_000), "the formula open is spoken in words");
  await page(window, `document.getElementById("editor").dispatchEvent(new KeyboardEvent("keydown",
    { key: "Home", bubbles: true, composed: true, cancelable: true }))`);
  check(await until("the caret is spoken", async () => (await said()) === "In the formula, at the start", 10_000),
    "the caret of the formula is spoken as it moves");
}

/** F2 edits the formula as source; Enter goes back to structure. */
async function editFormulaSource(window: BrowserWindow): Promise<void> {
  await page(window, `document.getElementById("editor").dispatchEvent(new KeyboardEvent("keydown",
    { key: "F2", bubbles: true, composed: true, cancelable: true }))`);
  check(await until("the source bar opens", async () =>
    page<boolean>(window, '!document.getElementById("math-source").hidden && document.activeElement?.id === "math-source-input"'),
  10_000), "F2 opens the formula's source with the keyboard in it");
  await page(window, `(() => {
    const input = document.getElementById("math-source-input");
    input.value = input.value.replace("b^2", "b^3");
    input.dispatchEvent(new Event("input"));
  })()`);
  check(await until("the source is written", async () => /\$a \+ b\^3\$/.test((await state(window))!.text ?? ""), 10_000),
    "the formula's source field writes the source");
  await page(window, `document.getElementById("math-source-input").dispatchEvent(new KeyboardEvent("keydown",
    { key: "Enter", bubbles: true, cancelable: true }))`);
  check(await until("structure again", async () =>
    page<boolean>(window, 'document.getElementById("math-source").hidden && window.folioStudio.math?.open === true'),
  10_000), "Enter in the source field goes back to editing by structure");
  await page(window, `document.getElementById("editor").dispatchEvent(new KeyboardEvent("keydown",
    { key: "Escape", bubbles: true, composed: true }))`);
  check(await until("the formula closes", async () =>
    page<boolean>(window, "window.folioStudio.math?.open === false"), 10_000), "Escape closes the formula");
}

/** Format > Formula puts a new formula at the page's caret. */
async function insertFormula(window: BrowserWindow): Promise<void> {
  const text = (await state(window))!.text ?? "";
  const at = Buffer.byteLength(text.slice(0, text.lastIndexOf("here.")));
  await page(window, `window.folioStudio.session.select("main.fol", ${at}, ${at})`);
  await page(window, `window.folioStudio.command("formula")`);
  check(await until("a new formula opens", async () =>
    page<boolean>(window, "window.folioStudio.math?.open === true"), 10_000), "Format > Formula opens a new formula");
  await page(window, `document.getElementById("editor").dispatchEvent(new KeyboardEvent("keydown",
    { key: "x", bubbles: true, composed: true, cancelable: true }))`);
  check(await until("the new formula is typed", async () => {
    const typed = (await state(window))!.text ?? "";
    report.newFormula = typed.slice(typed.lastIndexOf("\n", typed.lastIndexOf("here.")));
    return /\$x\$ ?here\./u.test(typed);
  }, 10_000), "a new formula is typed into by keys");
  await page(window, `document.getElementById("editor").dispatchEvent(new KeyboardEvent("keydown",
    { key: "Escape", bubbles: true, composed: true }))`);
}

/** The place in the deck a presentation window shows, as JSON. */
const placeOf = (w: BrowserWindow) =>
  page<string>(w, "JSON.stringify(window.folioPresent?.window.state?.state.place ?? null)");

/**
 * The mark scheme's deck presented: the presenter view and the audience
 * on its first slide, a key moving both, Escape ending it (#154).
 */
async function present(): Promise<void> {
  studio.presenting.start("markscheme");
  const presenter = studio.presenting.window("presenter");
  const audience = studio.presenting.window("audience");
  check(presenter !== null && audience !== null, "presenting opens a presenter and an audience window");
  if (presenter && audience) {
    check(await until("the presenter view shows the first slide", async () => {
      report.presenting = await page<string>(presenter, `(window.folioPresent?.placeText ?? "")
        + (document.getElementById("error").hidden ? "" : " / " + document.getElementById("error").textContent)`);
      return /^Slide 1 of \d+/u.test(report.presenting as string);
    }, 60_000), "the presenter view shows the deck's first slide");
    check(await until("the audience shows the first slide", async () =>
      (await placeOf(audience)) === JSON.stringify({ slide: 0, step: 1, part: 0 }), 30_000), "the audience window shows the first slide");
    presenter.focus();
    press(presenter, "Right");
    check(await until("a key moves both windows", async () => {
      const [a, p] = [await placeOf(audience), await placeOf(presenter)];
      report.presentedPlace = a;
      return a !== JSON.stringify({ slide: 0, step: 1, part: 0 }) && a === p;
    }, 30_000), "a key in the presenter view moves both windows on");
    check(await until("the next step is drawn", async () =>
      page<boolean>(presenter, "!!document.getElementById('next').list || !document.getElementById('last').hidden"), 30_000),
    "the presenter view shows the next step");
    await presentAgain(presenter, audience);
    await presentFromSlide();
  }
}

/** Presenting again starts at the deck's first step. */
async function presentAgain(presenter: BrowserWindow, audience: BrowserWindow): Promise<void> {
  studio.presenting.start("markscheme");
  const again = studio.presenting.window("audience");
  check(again !== null && again !== audience && await until("a new presentation starts at the start", async () =>
    (await placeOf(again!)) === JSON.stringify({ slide: 0, step: 1, part: 0 }), 60_000),
  "presenting again starts a new session at the first step");
  check(audience.isDestroyed() && presenter.isDestroyed(), "presenting again closes the windows before");
}

/** Present from the window's slide (#1571): the session starts there. */
async function presentFromSlide(): Promise<void> {
  studio.presenting.start("markscheme", { slide: 1, step: 1 });
  const from = studio.presenting.window("audience");
  check(from !== null && await until("a presentation starts at the slide asked", async () =>
    (await placeOf(from!)) === JSON.stringify({ slide: 1, step: 1, part: 0 }), 60_000),
  "a presentation started from a slide shows that slide first");
  if (from) press(from, "Escape");
  check(await until("Escape ends the presentation", async () => !studio.presenting.running, 10_000),
    "Escape in a presentation window ends the presentation");
}

// Not top-level await: Electron emits `ready` only once the main module has
// been evaluated.
void (async () => {
  try {
    await run();
  } catch (e) {
    failures.push(`the smoke test threw: ${e instanceof Error ? e.stack ?? e.message : String(e)}`);
  }
  console.log(JSON.stringify(report, null, 2));
  await rm(dir, { recursive: true, force: true }).catch(() => {});
  app.exit(failures.length === 0 ? 0 : 1);
})();
