// Work is never lost without a question (#2033, SPEC §12.4), end to end:
// what is typed is saved a second after typing stops, and before a window
// closes, Studio quits, another project opens or the page loads again;
// where a file cannot be written, changed on disk under unsaved edits, or
// the core does not answer, Studio asks first. Each way out runs with the
// autosave off, so that only the way out can have saved.

import { afterEach, test } from "node:test";
import assert from "node:assert/strict";
import { cpSync, existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { launch, missing, repository } from "./harness.mjs";

const skip = missing() ?? false;
if (skip) console.log(`# skipped: ${skip}`);

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

let studio = null;
afterEach(async () => {
  await studio?.close().catch(() => {});
  studio = null;
});

/** Studio on `plain` with a word typed that is not saved. */
async function typed(options = { autosave: false }) {
  studio = await launch("plain", options);
  const { app, window, root, until, caretBefore } = studio;
  const file = join(root, "main.fol");
  const disk = readFileSync(file, "utf8");
  const word = /\n([A-Z][a-z]+ [a-z]+)/u.exec(disk)[1];
  await caretBefore(word);
  await window.keyboard.type("Kept", { delay: 20 });
  const want = disk.replace(word, `Kept${word}`);
  await until("the word is typed", (s) => s.text === want);
  const exited = new Promise((r) => app.process().once("exit", () => r(true)));
  return { ...studio, file, disk, want, word, exited, read: () => readFileSync(file, "utf8") };
}

/** Answers Studio's questions with `answers` in turn, the last again and again, and counts them. */
async function answering(app, ...answers) {
  await app.evaluate(({ dialog }, answers) => {
    globalThis.asked = [];
    dialog.showMessageBox = async (...args) => {
      const { message, detail, buttons } = args.at(-1);
      globalThis.asked.push({ message, detail, buttons });
      const answer = answers.length > 1 ? answers.shift() : answers[0];
      return { response: buttons.indexOf(answer), checkboxChecked: false };
    };
  }, answers);
}
const asked = (app) => app.evaluate(() => globalThis.asked);

/** Waits until Studio has asked `n` questions; gives them. */
async function questions(app, n) {
  for (const end = Date.now() + 20_000; Date.now() < end; await sleep(50)) {
    const all = await asked(app);
    if (all.length >= n) return all;
  }
  throw new Error(`Studio did not ask ${n} questions`);
}

const closeWindow = (app) => app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].close());
const quit = (app) => app.evaluate(({ app }) => { setTimeout(() => app.quit()); });
/** Whether `promise` settles within 20 s. */
const soon = (promise) => Promise.race([promise, sleep(20_000).then(() => false)]);

/** Ends the core process, as a crash does. */
const killCore = (app) => app.evaluate(({ app }) => {
  const core = app.getAppMetrics().find((m) => m.name === "Folio core" || m.serviceName === "Folio core");
  process.kill(core.pid, "SIGKILL");
});

/** Makes every write of a file fail, or work again. */
const failWrites = (app, fail) => app.evaluate((_electron, fail) => {
  const fs = process.getBuiltinModule("node:fs/promises");
  globalThis.realRename ??= fs.rename;
  fs.rename = fail ? async () => { throw new Error("the disk is full"); } : globalThis.realRename;
  process.getBuiltinModule("node:module").syncBuiltinESMExports();
}, fail);

test("what is typed is saved a second after typing stops, and undo still takes it back", { skip }, async () => {
  const { window, until, read, want, disk } = await typed({ autosave: true });
  await until("the window says it is saved", (s) => s.modified.length === 0, 20_000);
  for (const end = Date.now() + 5_000; read() !== want && Date.now() < end;) await sleep(50);
  assert.equal(read(), want);
  await window.keyboard.press("ControlOrMeta+KeyZ");
  await until("undo takes the word back", (s) => s.text === disk);
  for (const end = Date.now() + 10_000; read() !== disk && Date.now() < end;) await sleep(50);
  assert.equal(read(), disk);
});

test("closing the window saves what is typed", { skip }, async () => {
  const { app, read, want, disk, exited } = await typed();
  assert.equal(read(), disk);
  await answering(app, "Cancel");
  await closeWindow(app);
  assert.ok(await soon(exited), "Studio closes without a question");
  assert.equal(read(), want);
});

test("quitting saves what is typed, keys still on their way too", { skip }, async () => {
  const { app, window, read, disk, word, exited } = await typed();
  await answering(app, "Cancel");
  await window.evaluate(() => {
    const { session } = window.folioStudio;
    for (const letter of "abcdef") void session.insertText(letter);
  });
  await quit(app);
  assert.ok(await soon(exited), "Studio quits without a question");
  assert.equal(read(), disk.replace(word, `Keptabcdef${word}`));
});

test("quitting waits for a file on its way to be removed", { skip }, async () => {
  const { app, window, root, exited } = await typed();
  await window.evaluate(() => window.folioStudio.client.newFile("extra.fol", "More.\n"));
  assert.ok(existsSync(join(root, "extra.fol")));
  await app.evaluate(() => {
    const fs = process.getBuiltinModule("node:fs/promises");
    const { rm } = fs;
    fs.rm = async (...args) => {
      await new Promise((r) => setTimeout(r, 1500));
      return rm(...args);
    };
    process.getBuiltinModule("node:module").syncBuiltinESMExports();
  });
  await window.evaluate(() => window.folioStudio.client.deleteFile("extra.fol"));
  await quit(app);
  assert.ok(await soon(exited));
  assert.ok(!existsSync(join(root, "extra.fol")), "the file is gone");
});

test("a field being typed in is written before the window closes", { skip }, async () => {
  const { app, window, read, exited } = await typed();
  await answering(app, "Cancel");
  // A field that writes its edit once it is left, as the panels' do.
  await window.evaluate(() => {
    const field = document.createElement("input");
    field.id = "field";
    field.addEventListener("change", async () => {
      const { client, session } = window.folioStudio;
      await client.info();
      void session.insertText(field.value);
    });
    document.body.append(field);
    field.focus();
  });
  await window.keyboard.type("Field");
  await closeWindow(app);
  assert.ok(await soon(exited));
  assert.match(read(), /KeptField/u);
});

test("a formula's source being typed is written before the window closes", { skip }, async () => {
  studio = await launch("maths", { autosave: false });
  const { app, window, root, until } = studio;
  const file = join(root, "main.fol");
  const disk = readFileSync(file, "utf8");
  const { at, formula } = (() => {
    const found = /\$([^$\n]+)\$/u.exec(disk);
    return { at: Buffer.byteLength(disk.slice(0, found.index + 1)), formula: found[1] };
  })();
  const exited = new Promise((r) => app.process().once("exit", () => r(true)));
  await answering(app, "Cancel");
  await until("the pages are laid out", (s) => s.laidOut, 30_000);
  assert.ok(await window.evaluate((at) => window.folioStudio.math.openElement("main.fol", at), at));
  await window.evaluate(() => document.getElementById("editor").focus());
  await window.keyboard.press("F2");
  await window.waitForSelector("#math-source:not([hidden])");
  // Many changes at once: most still wait when the window closes.
  await window.evaluate((formula) => {
    const input = document.getElementById("math-source-input");
    for (let i = 1; i <= 12; i++) {
      input.value = `${formula} + ${"1".repeat(i)}`;
      input.dispatchEvent(new Event("input"));
    }
  }, formula);
  await closeWindow(app);
  assert.ok(await soon(exited), "Studio closes without a question");
  assert.equal(readFileSync(file, "utf8"), disk.replace(`$${formula}$`, `$${formula} + 111111111111$`));
});

test("text being composed is written before the window closes", { skip }, async () => {
  const { app, window, read, disk, word, exited } = await typed();
  await answering(app, "Cancel");
  const cdp = await window.context().newCDPSession(window);
  await cdp.send("Input.imeSetComposition", { text: "ż", selectionStart: 1, selectionEnd: 1 });
  await closeWindow(app);
  assert.ok(await soon(exited), "Studio closes without a question");
  assert.equal(read(), disk.replace(word, `Keptż${word}`));
});

test("another project opens once the one before is saved; the same one opens as it was saved", { skip }, async () => {
  const { app, window, until, state, root, read, want } = await typed();
  await answering(app, "Cancel");
  const other = join(root, "..", "other");
  cpSync(join(repository, "tests/corpus/exam"), other, { recursive: true });
  const open = async (folder) => {
    await app.evaluate(({ dialog }, folder) => {
      dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [folder] });
    }, folder);
    const { epoch } = await state();
    await window.locator("#open").click();
    return until(`${folder} is open`, (s) => s.epoch > epoch && s.laidOut && s.pages > 0, 90_000);
  };
  const same = await open(root);
  assert.equal(read(), want);
  assert.equal(same.text, want);
  await window.evaluate(() => window.folioStudio.session.insertText("Again "));
  await until("more is typed", (s) => s.text.includes("Again "));
  await open(other);
  assert.match(read(), /Again /u);
  assert.deepEqual(await asked(app), []);
});

test("a page loaded again keeps what was typed", { skip }, async () => {
  const { app, window, read, disk, word, exited } = await typed();
  // Electron holds the page by itself, before Playwright can answer.
  window.on("dialog", (dialog) => void dialog.dismiss().catch(() => {}));
  await answering(app, "Cancel");
  await window.evaluate(() => {
    const { session } = window.folioStudio;
    for (const letter of "abcdef") void session.insertText(letter);
    setTimeout(() => window.location.reload());
  });
  const want = disk.replace(word, `Keptabcdef${word}`);
  for (const end = Date.now() + 60_000; Date.now() < end; await sleep(100)) {
    const s = await window.evaluate(() => window.folioStudio?.state() ?? null).catch(() => null);
    if (s?.laidOut && s.text === want) break;
  }
  await closeWindow(app);
  assert.ok(await soon(exited));
  assert.equal(read(), want);
});

test("a file that cannot be written is asked about: cancel, try again, close without saving", { skip }, async () => {
  const { app, window, root, until, state, read, want, disk, exited } = await typed();
  await answering(app, "Cancel", "Try Again", "Cancel", "Close Without Saving");
  await failWrites(app, true);
  await closeWindow(app);
  const [first] = await questions(app, 1);
  assert.match(first.detail, /main\.fol was not saved: the disk is full/u);
  assert.deepEqual(first.buttons, ["Try Again", "Close Without Saving", "Cancel"]);
  const s = await until("the window is still there, unsaved", (s) => s.modified.includes("main.fol"));
  assert.equal(s.text, want);
  assert.match(await window.title(), /^• /u);
  // Quitting asks as closing does, and tries again where told to.
  await quit(app);
  await questions(app, 3);
  assert.equal(read(), disk);
  // A save asked for says why it failed, and goes on saying it.
  await until("the pages are laid out", (s) => s.laidOut);
  await window.getByRole("button", { name: "Save" }).click();
  await until("the reason is said", (s) => /the disk is full/u.test(s.status));
  await sleep(500);
  assert.match((await state()).status, /the disk is full/u);
  await closeWindow(app);
  assert.ok(await soon(exited), "closed without saving");
  assert.equal(read(), disk);
  assert.deepEqual(readdirSync(root).filter((name) => name.endsWith(".tmp")), [], "no copy is left behind");
});

test("a file is said to be saved only once the disk has it", { skip }, async () => {
  const { app, window, until, read, want, disk } = await typed();
  // Every message the status bar shows, those soon covered too.
  await window.evaluate(() => {
    const status = document.getElementById("status");
    globalThis.said = [];
    new MutationObserver(() => globalThis.said.push(status.textContent)).observe(status, { childList: true, characterData: true, subtree: true });
  });
  const said = () => window.evaluate(() => globalThis.said);
  // A slow disk that refuses the file in the end.
  const slowly = (fail) => app.evaluate((_electron, fail) => {
    const fs = process.getBuiltinModule("node:fs/promises");
    globalThis.realRename ??= fs.rename;
    fs.rename = async (...args) => {
      await new Promise((r) => setTimeout(r, 700));
      if (fail) throw new Error("the disk is full");
      return globalThis.realRename(...args);
    };
    process.getBuiltinModule("node:module").syncBuiltinESMExports();
  }, fail);
  await slowly(true);
  await window.getByRole("button", { name: "Save", exact: true }).click();
  await until("the failed save is said", (s) => /the disk is full/u.test(s.status) && s.modified.length === 1);
  assert.deepEqual((await said()).filter((text) => /^Saved/u.test(text)), []);
  assert.equal(read(), disk);
  await slowly(false);
  await window.getByRole("button", { name: "Save", exact: true }).click();
  // Pressed again while the file is on its way.
  await window.getByRole("button", { name: "Save", exact: true }).click();
  await until("the save is said", (s) => s.status === "Saved main.fol.");
  assert.equal(read(), want, "on disk by the time it is said");
  assert.ok(!(await said()).includes("Nothing to save."));
});

test("a file changed on disk is asked about, and saved over only where told to", { skip }, async () => {
  const { app, read, want, file, exited } = await typed();
  await answering(app, "Cancel", "Save Anyway");
  // Closed at once: the watcher need not have told of the change yet.
  writeFileSync(file, "Theirs.\n");
  await quit(app);
  const [first] = await questions(app, 1);
  assert.match(first.detail, /main\.fol changed on disk/u);
  assert.deepEqual(first.buttons, ["Save Anyway", "Quit Without Saving", "Cancel"]);
  assert.equal(read(), "Theirs.\n");
  await quit(app);
  assert.ok(await soon(exited));
  assert.equal(read(), want);
});

test("an autosave never writes over a file changed on disk", { skip }, async () => {
  const { window, until, read, want, file } = await typed({ autosave: true });
  await until("the word is saved", (s) => s.modified.length === 0, 20_000);
  // On disk too: the window hears of a save before its write is done.
  for (const end = Date.now() + 20_000; read() !== want && Date.now() < end;) await sleep(50);
  assert.equal(read(), want);
  // Typed and changed at once, before either is told of the other.
  await window.evaluate(() => window.folioStudio.session.insertText("Mine"));
  writeFileSync(file, "Theirs.\n");
  await until("the conflict is said", (s) => /changed on disk; your unsaved edits are kept/u.test(s.status));
  await sleep(2_500);
  assert.equal(read(), "Theirs.\n");
  const s = await until("the text here is kept", (s) => s.text.includes("KeptMine"));
  assert.deepEqual(s.modified, ["main.fol"]);
});

test("a core that stopped never keeps Studio open, and what is lost is said", { skip }, async () => {
  const { app, window, exited } = await typed();
  await answering(app, "Cancel", "Close Without Saving");
  await killCore(app);
  await window.locator("#status", { hasText: "The Folio core stopped" }).waitFor();
  await closeWindow(app);
  const [first] = await questions(app, 1);
  assert.match(first.detail, /main\.fol was not saved: the Folio core stopped/u);
  await closeWindow(app);
  assert.ok(await soon(exited));
});

test("text typed after the core stopped is asked about, and quitting without it quits", { skip }, async () => {
  const { app, window, until, exited } = await typed({ autosave: true });
  await until("the word is saved", (s) => s.modified.length === 0, 20_000);
  await killCore(app);
  await window.locator("#status", { hasText: "The Folio core stopped" }).waitFor();
  await answering(app, "Cancel", "Quit Without Saving");
  await window.locator("#editor").focus();
  await window.keyboard.type("Late");
  await quit(app);
  const [first] = await questions(app, 1);
  assert.match(first.detail, /main\.fol was not saved/u);
  await quit(app);
  assert.ok(await soon(exited));
});

test("a window that fails to hand over its edits is asked about", { skip }, async () => {
  const { app, window, exited } = await typed();
  await answering(app, "Cancel", "Close Without Saving");
  await window.evaluate(() => { window.folioStudio.flush = () => Promise.reject(new Error("refused")); });
  await closeWindow(app);
  const [first] = await questions(app, 1);
  assert.match(first.detail, /typed last may be lost/u);
  await closeWindow(app);
  assert.ok(await soon(exited));
});

test("a page that hangs is given a time limit, then asked about", { skip }, async () => {
  const { app, window, read, want, exited } = await typed();
  await answering(app, "Cancel", "Close Without Saving");
  void window.evaluate(() => { for (;;); }).catch(() => {});
  await closeWindow(app);
  const [first] = await questions(app, 1);
  assert.match(first.message, /could not save your changes in time/u);
  assert.equal(read(), want, "what the core held is saved all the same");
  await closeWindow(app);
  assert.ok(await soon(exited));
});
