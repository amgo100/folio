// Checks that a built `folio` presents a deck live (#2029): starts
// `folio present` on a copy of the acceptance lesson, opens its audience
// and presenter views in a headless browser, and checks that a key moves
// both on a step, that a countdown counts down and that a slider draws its
// live region again. scripts/release/build-windows.ps1 runs it on the
// optimised `folio.exe`.
//
// Usage: node scripts/release/check-present.mjs <folio> [<browser executable>]
// Without a browser named, it uses Microsoft Edge, which every Windows has.
import { spawn } from "node:child_process";
import { cpSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";

const repository = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const [folio, executablePath] = process.argv.slice(2);
if (!folio) {
  console.error("usage: node scripts/release/check-present.mjs <folio> [<browser executable>]");
  process.exit(2);
}
const TIMEOUT = 60_000;
const dir = mkdtempSync(join(tmpdir(), "folio-present-"));
const project = join(dir, "lesson");
cpSync(join(repository, "tests/corpus/lesson"), project, { recursive: true });

const server = spawn(resolve(folio), ["present", "--root", project], { stdio: ["ignore", "pipe", "pipe"] });
let output = "";
const ended = new Promise((_, failed) => {
  server.on("error", failed);
  server.on("exit", (code) => failed(new Error(`folio present ended (${code})`)));
});
/** The addresses `folio present` prints: the audience's and the presenter's. */
const addresses = new Promise((done, failed) => {
  const timer = setTimeout(() => failed(new Error("folio present printed no addresses")), TIMEOUT);
  const read = (chunk) => {
    output += chunk;
    const urls = output.match(/http:\/\/127\.0\.0\.1:\d+\/\S*\?token=\w+(?=\s)/gu) ?? [];
    if (urls.length >= 2) {
      clearTimeout(timer);
      done(urls);
    }
  };
  server.stdout.on("data", read);
  server.stderr.on("data", read);
});

async function check() {
  const [audienceUrl, presenterUrl] = await addresses;
  const browser = await chromium.launch(executablePath ? { executablePath } : { channel: "msedge" });
  try {
    const audience = await browser.newPage({ viewport: { width: 1280, height: 720 } });
    const presenter = await browser.newPage({ viewport: { width: 1280, height: 720 } });
    const problems = [];
    for (const page of [audience, presenter]) page.on("pageerror", (e) => problems.push(String(e)));
    await audience.goto(audienceUrl);
    await presenter.goto(presenterUrl);
    const wait = (page, what, test, arg = null) => page.waitForFunction(test, arg, { timeout: TIMEOUT }).catch(() => {
      throw new Error(`timed out waiting for ${what}`);
    });
    const drawn = () => audience.evaluate(() => document.querySelector("#slide canvas").toDataURL());
    const place = (page) => page.evaluate(() => JSON.stringify(at));

    for (const page of [audience, presenter]) {
      await wait(page, "the first slide", () => typeof at === "object" && at?.slide === 0 && document.querySelector("canvas"));
    }
    const first = await place(audience);
    await audience.keyboard.press("ArrowRight");
    for (const page of [audience, presenter]) {
      await wait(page, "the next step in both views", (was) => JSON.stringify(at) !== was, first);
    }

    // On through the deck to its first countdown, then to its first slider.
    const forwardTo = async (role) => {
      for (let steps = 0; steps < 200; steps += 1) {
        // The server's answer for the step shown, which fills the mirror.
        await wait(audience, "the step's controls", () => runtime?.slide === at.slide && runtime.step === at.step);
        if (await audience.locator(`#mirror [role="${role}"]`).count() > 0) return;
        const was = await place(audience);
        await audience.keyboard.press("ArrowRight");
        await wait(audience, "the next step", (was) => JSON.stringify(at) !== was, was);
      }
      throw new Error(`no slide has a ${role}`);
    };
    await forwardTo("status");
    // Past the slide's first paints, so that only the clock changes it.
    await audience.waitForTimeout(1500);
    const full = await drawn();
    await wait(audience, "the countdown to count", (was) => document.querySelector("#slide canvas").toDataURL() !== was, full);
    await forwardTo("slider");
    await wait(audience, "the slider", () => document.querySelector('#mirror [role="slider"]').getAttribute("aria-valuenow") === "45");
    const before = await drawn();
    await audience.keyboard.press("Tab");
    await audience.keyboard.press("End");
    await wait(audience, "the slider at its end", () => document.querySelector('#mirror [role="slider"]').getAttribute("aria-valuenow") === "80");
    await wait(audience, "the graph drawn again", (was) => document.querySelector("#slide canvas").toDataURL() !== was, before);
    if (problems.length > 0) throw new Error(`the page threw: ${problems.join("; ")}`);
  } finally {
    await browser.close();
  }
}

let failure = null;
try {
  await Promise.race([check(), ended]);
} catch (e) {
  failure = e;
}
server.removeAllListeners("exit");
if (server.exitCode === null && server.signalCode === null) {
  const gone = new Promise((r) => server.once("exit", r));
  server.kill();
  await gone;
}
rmSync(dir, { recursive: true, force: true, maxRetries: 20, retryDelay: 250 });
if (failure) {
  console.error(`folio present: ${failure.message}\n${output}`);
  process.exit(1);
}
console.log("folio present shows the lesson: both views move on, the countdown counts and the slider draws its graph again");
process.exit(0);
