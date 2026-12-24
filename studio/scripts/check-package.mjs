// Checks a packaged Folio Studio (#158; docs/studio-packaging.md): starts
// its executable, as installed, on a copy of a corpus project and waits
// until the window has laid its pages out, which takes the staged modules,
// the addon outside the asar archive and the renderer's build. The
// window's state is read over the Chrome DevTools protocol, since the
// packaged app's fuses turn off the inspector that Playwright's Electron
// driver uses. With `--present`, it then presents the project's deck (*View
// > Present*) and moves it on by a key in the presenter window, which both
// windows must follow (#2029).
//
// Usage: node scripts/check-package.mjs <executable> [<corpus project>] [--present]
import { spawn } from "node:child_process";
import { cpSync, existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const repository = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const args = process.argv.slice(2);
const present = args.includes("--present");
const [executable, corpus = "acceptance"] = args.filter((a) => a !== "--present");
if (!executable || !existsSync(executable)) {
  console.error("usage: node scripts/check-package.mjs <executable> [<corpus project>] [--present]");
  process.exit(2);
}

const DEADLINE = 120_000;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const dir = mkdtempSync(join(tmpdir(), "folio-package-"));
const project = join(dir, "project");
const profile = join(dir, "profile");
cpSync(join(repository, "tests/corpus", corpus), project, { recursive: true });

const env = { ...process.env, FOLIO_STUDIO_UPDATES: "off" };
// What a checkout's run would be told: the package has to find its own.
for (const name of ["FOLIO_NODE_ADDON", "FOLIO_DICTIONARIES", "NODE_OPTIONS", "ELECTRON_RUN_AS_NODE"]) delete env[name];
const options = [project, `--user-data-dir=${profile}`, "--remote-debugging-port=0"];
// Chromium refuses its sandbox to root, as in a container.
if (process.getuid?.() === 0) options.push("--no-sandbox");
const app = spawn(resolve(executable), options, { env, stdio: ["ignore", "pipe", "pipe"] });
let output = "";
let ended = null;
app.stdout.on("data", (d) => { output += d; });
app.stderr.on("data", (d) => { output += d; });
app.on("error", (e) => { ended = String(e); });
app.on("exit", (code, signal) => { ended ??= `Studio ended (${signal ?? code})`; });

/** The answer to a DevTools command in the window whose address `match` accepts, or null while there is none. */
async function ask(match, method, params) {
  // Chromium writes the port it chose, then the browser's path.
  const file = join(profile, "DevToolsActivePort");
  if (!existsSync(file)) return null;
  const port = Number(readFileSync(file, "utf8").split("\n")[0]);
  if (!port) return null;
  const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  const page = targets.find((t) => t.type === "page" && t.url.startsWith("folio-studio:") && match(t.url));
  if (!page) return null;
  const socket = new WebSocket(page.webSocketDebuggerUrl);
  try {
    return await new Promise((done, failed) => {
      const timer = setTimeout(() => failed(new Error("the window did not answer")), 10_000);
      socket.onerror = () => { clearTimeout(timer); failed(new Error("the window's debugger refused")); };
      socket.onopen = () => socket.send(JSON.stringify({
        id: 1, method, params,
      }));
      socket.onmessage = (m) => { clearTimeout(timer); done(JSON.parse(m.data).result ?? null); };
    });
  } finally {
    socket.close();
  }
}

/** The value of `expression` in Studio's window, or in the one `match` accepts, or null while there is none. */
async function evaluate(expression, match = (url) => !url.includes("present.html")) {
  const params = { expression, returnByValue: true, awaitPromise: true };
  return (await ask(match, "Runtime.evaluate", params))?.result?.value ?? null;
}

let state = null;
let last = null;
for (const end = Date.now() + DEADLINE; Date.now() < end && ended === null; await sleep(500)) {
  try {
    state = await evaluate(`(() => {
      const s = window.folioStudio?.state();
      return s ? { laidOut: s.laidOut, pages: s.pages, status: s.status } : null;
    })()`);
    last = null;
  } catch (e) {
    last = String(e);
  }
  if (state?.laidOut && state.pages > 0) break;
}
const opened = Boolean(state?.laidOut && state.pages > 0);

/** Presents the deck and moves it on a step; what went wrong, or null. */
async function presenting() {
  const role = (name) => (url) => url.includes("present.html") && url.includes(name);
  const place = (name) => evaluate("JSON.stringify(window.folioPresent?.window.state?.state.place ?? null)", role(name));
  const places = async () => {
    try {
      return [await place("audience"), await place("presenter")];
    } catch {
      return [null, null];
    }
  };
  const both = async (test) => {
    let seen = [null, null];
    for (const end = Date.now() + DEADLINE; Date.now() < end && ended === null; await sleep(250)) {
      seen = await places();
      if (seen.every((p) => p && p !== "null") && seen[0] === seen[1] && test(seen[0])) return seen[0];
    }
    throw new Error(`the windows are at ${seen.join(" and ")}`);
  };
  try {
    await evaluate("window.folioStudio.command('present')");
    const first = await both(() => true);
    const key = { key: "ArrowRight", code: "ArrowRight", windowsVirtualKeyCode: 39 };
    await ask(role("presenter"), "Input.dispatchKeyEvent", { type: "keyDown", ...key });
    await ask(role("presenter"), "Input.dispatchKeyEvent", { type: "keyUp", ...key });
    const next = await both((p) => p !== first);
    console.log(`The packaged Studio presents ${corpus}: from ${first} to ${next} in both windows`);
    return null;
  } catch (e) {
    return String(e);
  }
}
const problem = opened && present ? await presenting() : null;

if (ended === null) {
  const gone = new Promise((r) => app.once("exit", r));
  app.kill();
  await Promise.race([gone, sleep(10_000)]);
  if (app.exitCode === null && app.signalCode === null) app.kill("SIGKILL");
}
// Windows holds the profile's files a moment after the process has gone.
try {
  rmSync(dir, { recursive: true, force: true, maxRetries: 20, retryDelay: 250 });
} catch (e) {
  console.warn(`${dir} was left behind: ${e.message}`);
}
if (!opened) {
  console.error(`The packaged Studio did not lay ${corpus} out: ${JSON.stringify({ state, ended, last })}\n${output}`);
  process.exit(1);
}
if (problem) {
  console.error(`The packaged Studio did not present ${corpus}: ${problem}\n${output}`);
  process.exit(1);
}
console.log(`The packaged Studio opened ${corpus}: ${state.pages} pages`);
process.exit(0);
