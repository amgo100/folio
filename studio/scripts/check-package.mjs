// Checks a packaged Folio Studio (#158; docs/studio-packaging.md): starts
// its executable, as installed, on a copy of a corpus project and waits
// until the window has laid its pages out, which takes the staged modules,
// the addon outside the asar archive and the renderer's build. The
// window's state is read over the Chrome DevTools protocol, since the
// packaged app's fuses turn off the inspector that Playwright's Electron
// driver uses.
//
// Usage: node scripts/check-package.mjs <executable> [<corpus project>]
import { spawn } from "node:child_process";
import { cpSync, existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const repository = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const [executable, corpus = "acceptance"] = process.argv.slice(2);
if (!executable || !existsSync(executable)) {
  console.error("usage: node scripts/check-package.mjs <executable> [<corpus project>]");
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
const args = [project, `--user-data-dir=${profile}`, "--remote-debugging-port=0"];
// Chromium refuses its sandbox to root, as in a container.
if (process.getuid?.() === 0) args.push("--no-sandbox");
const app = spawn(resolve(executable), args, { env, stdio: ["ignore", "pipe", "pipe"] });
let output = "";
let ended = null;
app.stdout.on("data", (d) => { output += d; });
app.stderr.on("data", (d) => { output += d; });
app.on("error", (e) => { ended = String(e); });
app.on("exit", (code, signal) => { ended ??= `Studio ended (${signal ?? code})`; });

/** The value of `expression` in Studio's window, or null while there is none. */
async function evaluate(expression) {
  // Chromium writes the port it chose, then the browser's path.
  const file = join(profile, "DevToolsActivePort");
  if (!existsSync(file)) return null;
  const port = Number(readFileSync(file, "utf8").split("\n")[0]);
  if (!port) return null;
  const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  const page = targets.find((t) => t.type === "page" && t.url.startsWith("folio-studio:"));
  if (!page) return null;
  const socket = new WebSocket(page.webSocketDebuggerUrl);
  try {
    return await new Promise((done, failed) => {
      const timer = setTimeout(() => failed(new Error("the window did not answer")), 10_000);
      socket.onerror = () => { clearTimeout(timer); failed(new Error("the window's debugger refused")); };
      socket.onopen = () => socket.send(JSON.stringify({
        id: 1, method: "Runtime.evaluate", params: { expression, returnByValue: true, awaitPromise: true },
      }));
      socket.onmessage = (m) => { clearTimeout(timer); done(JSON.parse(m.data).result?.result?.value ?? null); };
    });
  } finally {
    socket.close();
  }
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
console.log(`The packaged Studio opened ${corpus}: ${state.pages} pages`);
process.exit(0);
