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
// - that page 1 of the variant is drawn exactly, with ink on it;
// - the typing path through the core process: a character typed as a
//   transaction on the buffer, to page 1 drawn again with it, ten times,
//   then undone back to the first page; a save written to the folder; and
//   a change on disk drawn through the watcher.
//
// It prints a JSON report on standard output and exits with 1 when a check
// fails. Without a display, run it under `xvfb-run`.

import { cpSync, mkdtempSync } from "node:fs";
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

type State = { revision: number; hasErrors: boolean; diagnostics: number;
  pages: { hash: string; shown: string; exact: boolean }[] };
const state = (window: BrowserWindow) =>
  page<State | null>(window, "window.folioStudio ? window.folioStudio.state() : null");
const pageOneShows = async (window: BrowserWindow, unlike?: string) => {
  const s = await state(window);
  const first = s?.pages[0];
  return !!first && first.exact && first.shown === first.hash && first.hash !== unlike;
};

async function run(): Promise<void> {
  const window = await studio.whenReady();
  report.addon = process.env.FOLIO_NODE_ADDON ?? null;
  report.osSandbox = !app.commandLine.hasSwitch("no-sandbox");

  // ---- Security ----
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
  check(bridge === "connect,onCommand,onProblem,openProject,status", `the preload exposes only its calls (${bridge})`);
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

  // ---- Page 1 ----
  if (variant !== null) await page(window, `window.folioStudio.showVariant(${JSON.stringify(variant)})`);
  if (!(await until("page 1 is drawn", () => pageOneShows(window)))) return;
  const first = (await state(window))!;
  report.pages = first.pages.length;
  report.diagnostics = first.diagnostics;
  check(!first.hasErrors, "the build has no errors");
  const ink = await page<{ width: number; height: number; dark: number }>(window, `(() => {
    const canvas = document.querySelector('.page[data-page="1"] canvas');
    const data = canvas.getContext("2d").getImageData(0, 0, canvas.width, canvas.height).data;
    let dark = 0;
    for (let i = 0; i < data.length; i += 4) {
      if (data[i + 3] > 0 && data[i] + data[i + 1] + data[i + 2] < 300) dark++;
    }
    return { width: canvas.width, height: canvas.height, dark };
  })()`);
  report.pageOne = ink;
  check(ink.width > 300 && ink.dark > 2000, "page 1 has text drawn on it");
  if (screenshot) await writeFile(screenshot, (await window.webContents.capturePage()).toPNG());
  // How long @folio/viewer takes to draw page 1 again from its caches, the
  // renderer's part of a frame (#56).
  report.drawPageOne = await page<{ p50: number; max: number }>(window, `(() => {
    const view = window.folioStudio.slots[0].view;
    const scale = (96 / 72) * window.folioStudio.zoom * (window.devicePixelRatio || 1);
    const times = [];
    for (let i = 0; i < 20; i++) {
      view.forget();
      const t0 = performance.now();
      view.draw(scale);
      times.push(performance.now() - t0);
    }
    times.sort((a, b) => a - b);
    return { p50: Math.round(times[10] * 10) / 10, max: Math.round(times[19] * 10) / 10 };
  })()`);

  // ---- Typing through the core process ----
  const typed = await page<{ transact: number[]; layout: number[]; pixels: number[] }>(window, `(async () => {
    const studio = window.folioStudio;
    const text = await studio.core.text("main.fol");
    const at = new TextEncoder().encode(text.slice(0, text.indexOf("Answer *all*"))).length;
    const out = { transact: [], layout: [], pixels: [] };
    for (let i = 0; i < 10; i++) {
      const before = studio.state().pages[0].hash;
      const t0 = performance.now();
      await studio.core.transact("main.fol", "Typing", [{ op: "insertText", at: at + i, text: "x" }], 1);
      out.transact.push(performance.now() - t0);
      for (;;) {
        await studio.painted();
        const p = studio.state().pages[0];
        if (p.hash !== before && p.shown === p.hash && p.exact) break;
      }
      out.pixels.push(performance.now() - t0);
      out.layout.push(studio.doc.elapsed);
    }
    return out;
  })()`);
  const summary = (xs: number[]) => {
    const sorted = [...xs].sort((a, b) => a - b);
    const at = (q: number) => sorted[Math.min(sorted.length - 1, Math.floor(q * sorted.length))]!;
    return { p50: Math.round(at(0.5)), p95: Math.round(at(0.95)), max: Math.round(sorted.at(-1)!) };
  };
  report.typing = {
    transact: summary(typed.transact), layout: summary(typed.layout), keystrokeToPixels: summary(typed.pixels),
  };
  // Undo is one step: the ten characters were typed in one group. The
  // list of page 1 differs from the first in its span numbers, so it is
  // the text that must be as it was.
  const typedHash = (await state(window))!.pages[0]!.hash;
  const original = await readFile(join(root, "main.fol"), "utf8");
  await page(window, "window.folioStudio.core.undo('main.fol')");
  check(await until("undo draws page 1 again", () => pageOneShows(window, typedHash)), "undo draws page 1");
  check(await page<string>(window, "window.folioStudio.core.text('main.fol')") === original,
    "undo gives the text back as it was");

  // ---- Saving and watching ----
  const disk = await readFile(join(root, "main.fol"), "utf8");
  await page(window, `(async () => {
    const studio = window.folioStudio;
    const text = await studio.core.text("main.fol");
    const at = new TextEncoder().encode(text.slice(0, text.indexOf("Answer *all*"))).length;
    await studio.core.transact("main.fol", "Typing", [{ op: "insertText", at, text: "Saved. " }], 2);
    await studio.core.save("main.fol");
  })()`);
  check(await until("the save reaches the folder", async () =>
    (await readFile(join(root, "main.fol"), "utf8")) === disk.replace("Answer *all*", "Saved. Answer *all*"), 10_000),
  "a save writes the file");
  const saved = (await state(window))!.pages[0]!.hash;
  await writeFile(join(root, "main.fol"), disk.replace("Answer *all*", "Changed on disk. Answer *all*"));
  check(await until("a change on disk is drawn", () => pageOneShows(window, saved), 20_000),
    "the watcher brings a change on disk to the page");
  check(await page<string>(window, "window.folioStudio.core.text('main.fol')")
    .then((t) => t.includes("Changed on disk.")), "the buffer reloads the change on disk");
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
