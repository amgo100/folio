// Typing, undo and redo in Folio Studio, end to end (#159, SPEC §14.2):
// keys typed on the page through the keyboard reach the buffer, the
// source pane and the pages; Ctrl+Z and Ctrl+Shift+Z take them back and
// make them again a word at a time, with the source the same as before at
// each end of the round trip; a save writes exactly what is shown.

import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";

import { bytes, launch, missing } from "./harness.mjs";

const skip = missing() ?? false;
if (skip) console.log(`# skipped: ${skip}`);

let studio;
before(async () => { if (!skip) studio = await launch("acceptance", { autosave: false }); });
after(async () => { await studio?.close(); });

const MARK = "Answer *all*";
const typedAt = (disk, word) => disk.replace(MARK, `${word}${MARK}`);
const shows = (text) => (s) => s.text === text && s.source === text && s.laidOut;

test("keys typed on the page change the source, and undo and redo round-trip it", { skip }, async () => {
  const { window, root, until, caretBefore } = studio;
  const disk = await caretBefore(MARK);
  assert.equal(disk, await readFile(join(root, "main.fol"), "utf8"));
  await window.keyboard.type("Note", { delay: 30 });
  const typed = typedAt(disk, "Note");
  let s = await until("the typing reaches the buffer and the source pane", shows(typed));
  assert.ok(s.modified.includes("main.fol"));
  assert.equal(await readFile(join(root, "main.fol"), "utf8"), disk, "nothing is written before a save");

  // One undo takes the typed word back (a word is one step); the source
  // is as it was.
  await window.keyboard.press("ControlOrMeta+KeyZ");
  await until("undo takes the word back", shows(disk));
  // Redo makes it again, and undo again takes it back: the round trip
  // ends where it started, twice.
  await window.keyboard.press("ControlOrMeta+Shift+KeyZ");
  await until("redo types the word again", shows(typed));
  await window.keyboard.press("ControlOrMeta+KeyZ");
  await until("a second undo takes it back", shows(disk));
  await window.keyboard.press("ControlOrMeta+Shift+KeyZ");
  s = await until("a second redo types it again", shows(typed));
  assert.ok(s.pageOne?.exact || s.pages > 0);
});

test("a deletion and a newline undo one at a time, in order", { skip }, async () => {
  const { window, until, caretBefore, state } = studio;
  const start = (await state()).text;
  await caretBefore(MARK);
  // The caret is before the mark in the buffer as edited by the test before.
  await window.keyboard.press("Backspace");
  const deleted = start.replace(`Note${MARK}`, `Not${MARK}`);
  await until("Backspace deletes a letter", shows(deleted));
  await window.keyboard.press("Enter");
  await until("Enter splits the paragraph", (s) => s.text !== deleted && s.text.length > deleted.length && s.laidOut);
  await window.keyboard.press("ControlOrMeta+KeyZ");
  await until("undo takes the split back", shows(deleted));
  await window.keyboard.press("ControlOrMeta+KeyZ");
  await until("undo takes the deletion back", shows(start));
});

test("text typed after Enter at a paragraph's end is a paragraph of its own (#2027)", { skip }, async () => {
  const { window, until, caretBefore, state } = studio;
  const start = (await state()).text;
  const at = start.indexOf(MARK);
  const paragraph = start.slice(at, start.indexOf("\n\n", at));
  await caretBefore(start.slice(at));
  await window.evaluate(async (end) => {
    const { session } = window.folioStudio;
    await session.select("main.fol", end, end);
    await session.settled();
  }, bytes(start.slice(0, at) + paragraph));
  await window.keyboard.press("Enter");
  await window.keyboard.type("Two words", { delay: 30 });
  await until("the text stands between the paragraphs", shows(start.replace(paragraph, `${paragraph}\n\nTwo words`)));
  for (let i = 0; i < 6 && (await state()).text !== start; i++) await window.keyboard.press("ControlOrMeta+KeyZ").then(() =>
    window.evaluate(() => window.folioStudio.session.settled()));
  await until("undo takes them back", shows(start));
});

test("letters typed right beside bold text are kept (#2067)", { skip }, async () => {
  const { window, until, caretBefore, state } = studio;
  const start = (await state()).text;
  const bold = start.replace(MARK, "Answer *allx* yz");
  // From outside the word: a space typed after it and deleted again.
  await caretBefore(start.slice(start.indexOf(MARK) + MARK.length, start.indexOf(MARK) + MARK.length + 12));
  await window.keyboard.type(" ", { delay: 30 });
  await window.keyboard.press("Backspace");
  await until("the space goes again", shows(start));
  await window.keyboard.type("x yz", { delay: 30 });
  await until("the letter joins the bold word, what follows the space does not", shows(bold));
  for (let i = 0; i < 6 && (await state()).text !== start; i++) await window.keyboard.press("ControlOrMeta+KeyZ").then(() =>
    window.evaluate(() => window.folioStudio.session.settled()));
  await until("undo takes them back", shows(start));

  await caretBefore("*all*");
  await window.keyboard.type("xy", { delay: 30 });
  await until("letters before it join it in order", shows(start.replace("*all*", "*xyall*")));
  await window.keyboard.press("ControlOrMeta+KeyZ");
  await until("undo takes the word back", shows(start));
});

test("deleting the space beside bold text joins the words and keeps it bold (#2083)", { skip }, async () => {
  const { window, until, caretBefore, state } = studio;
  const start = (await state()).text;
  const rest = start.slice(start.indexOf(MARK) + MARK.length);
  assert.match(rest, /^ \p{L}/u, "a word follows the bold one");
  const joined = start.replace(MARK + rest.slice(0, 2), `Answer #strong[all]${rest[1]}`);
  await caretBefore(rest.slice(1, 12));
  await window.keyboard.press("Backspace");
  await until("the words join, the first still bold", (s) => s.text === joined && s.laidOut);
  await window.keyboard.press("ControlOrMeta+KeyZ");
  await until("undo brings the space back", shows(start));
  await caretBefore("*all*");
  await window.keyboard.press("Backspace");
  await until("the word before joins it too", (s) => s.text === start.replace(MARK, "Answer#strong[all]") && s.laidOut);
  await window.keyboard.press("ControlOrMeta+KeyZ");
  await until("undo brings that space back", shows(start));
});

test("a selection that reaches into bold text or over it is deleted, cut, typed and pasted over (#2098)", { skip }, async () => {
  const { app, window, until, caretBefore, state } = studio;
  const start = (await state()).text;
  const settle = () => window.evaluate(() => window.folioStudio.session.settled());
  // From before the mark, "Answer all" and as many letters as asked,
  // selected with the keyboard.
  const select = async (letters) => {
    await caretBefore(MARK);
    for (let i = 0; i < letters; i++) await window.keyboard.press("Shift+ArrowRight");
    await settle();
  };
  const back = async (what) => {
    await settle();
    await window.keyboard.press("ControlOrMeta+KeyZ");
    await until(`one undo takes ${what} back`, shows(start));
  };
  // Into the bold word: its first letter goes with the word before it, and
  // what is left stands right behind the word typed in the first test.
  assert.ok(start.includes(`Note${MARK}`));
  const into = start.replace(MARK, "#strong[ll]");
  const over = start.replace(MARK, "");
  for (const [letters, made] of [["Answer a".length, into], ["Answer all".length, over]]) {
    for (const key of ["Backspace", "Delete", "ControlOrMeta+KeyX"]) {
      await select(letters);
      await window.keyboard.press(key);
      await until(`${key} deletes ${letters} letters`, shows(made));
      await back(key);
    }
  }
  assert.equal(await app.evaluate(({ clipboard }) => clipboard.readText()), "Answer all");
  await select("Answer a".length);
  await window.keyboard.type("new", { delay: 30 });
  await until("typing takes its place", shows(start.replace(MARK, "new#strong[ll]")));
  await back("the typing");
  await app.evaluate(({ clipboard }) => clipboard.writeText("some"));
  await select("Answer all".length);
  await window.keyboard.press("ControlOrMeta+KeyV");
  await until("a paste takes its place", shows(start.replace(MARK, "some")));
  await back("the paste");
  // The bold word alone: the word typed over it is bold.
  await caretBefore("*all*");
  for (let i = 0; i < 3; i++) await window.keyboard.press("Shift+ArrowRight");
  await settle();
  await window.keyboard.type("both", { delay: 30 });
  await until("the word typed over a bold one is bold", shows(start.replace(MARK, "Answer *both*")));
  await back("the word");
});

test("cut, copy and paste work on the page from the keyboard", { skip }, async () => {
  const { app, window, until, caretBefore, state } = studio;
  const start = (await state()).text;
  const settle = () => window.evaluate(() => window.folioStudio.session.settled());
  const clipboard = async (want) => {
    let got;
    for (const end = Date.now() + 10_000; Date.now() < end; await new Promise((r) => setTimeout(r, 50))) {
      got = await app.evaluate(({ clipboard }) => clipboard.readText());
      if (got === want) return;
    }
    assert.equal(got, want);
  };
  await app.evaluate(({ clipboard }) => clipboard.writeText("one"));
  await caretBefore(MARK);
  await window.keyboard.press("ControlOrMeta+KeyV");
  await until("the text is pasted", shows(typedAt(start, "one")));
  for (let i = 0; i < 2; i++) await window.keyboard.press("Shift+ArrowLeft");
  await settle();
  await window.keyboard.press("ControlOrMeta+KeyC");
  await clipboard("ne");
  await window.keyboard.press("Shift+ArrowLeft");
  await settle();
  await window.keyboard.press("ControlOrMeta+KeyX");
  await until("the selection is cut", shows(start));
  await clipboard("one");
  for (let i = 0; i < 2; i++) {
    await window.keyboard.press("ControlOrMeta+KeyZ");
    await settle();
  }
  await until("undo takes both steps back", shows(start));

  // Pasted at once, a cut brings back what it took, not what the clipboard
  // held before.
  await app.evaluate(({ clipboard }) => clipboard.writeText("old"));
  await caretBefore(MARK);
  for (let i = 0; i < 4; i++) await window.keyboard.press("Shift+ArrowRight");
  await settle();
  await window.evaluate(() => {
    const editor = document.getElementById("editor");
    const old = new DataTransfer();
    old.setData("text/plain", "old");
    for (const [type, clipboardData] of [["cut", new DataTransfer()], ["paste", old]]) {
      editor.dispatchEvent(new ClipboardEvent(type, { clipboardData, bubbles: true, cancelable: true }));
    }
  });
  await settle();
  await clipboard("Answ");
  assert.equal((await state()).text, start);
  for (let i = 0; i < 2; i++) {
    await window.keyboard.press("ControlOrMeta+KeyZ");
    await settle();
  }
  await until("undo takes both steps back", shows(start));

  // A cut that is refused, across paragraphs, leaves the clipboard as it was.
  const kept = "kept";
  await app.evaluate(({ clipboard }, text) => clipboard.writeText(text), kept);
  await window.evaluate(async () => {
    const { session } = window.folioStudio;
    await session.selectAll();
    await session.settled();
  });
  await window.keyboard.press("ControlOrMeta+KeyX");
  await until("the refusal is said", (s) => /^Nothing was cut/u.test(s.status));
  await settle();
  assert.equal((await state()).text, start);
  assert.equal(await app.evaluate(({ clipboard }) => clipboard.readText()), kept);

  // Copied before the pages show what was typed.
  await caretBefore(MARK);
  await window.keyboard.type("word");
  for (let i = 0; i < 4; i++) await window.keyboard.press("Shift+ArrowLeft");
  await window.keyboard.press("ControlOrMeta+KeyC");
  await clipboard("word");
  await settle();
  await window.keyboard.press("ControlOrMeta+KeyZ");
  await until("undo takes the word back", shows(start));

  // A formula open for editing takes no clipboard, nor does the page then.
  await window.evaluate(() => window.folioStudio.command("formula"));
  const opened = await until("a formula is open", (s) => s.text !== start && s.laidOut);
  await window.keyboard.press("ControlOrMeta+KeyV");
  await new Promise((r) => setTimeout(r, 300));
  await settle();
  assert.equal((await state()).text, opened.text);
  await window.keyboard.press("Escape");
  for (let i = 0; i < 4 && (await state()).text !== start; i++) {
    await window.keyboard.press("ControlOrMeta+KeyZ");
    await settle();
  }
  await until("undo takes the formula away", shows(start));
});

test("bold text and formulas are copied, cut and pasted as they are (#2027)", { skip }, async () => {
  const { app, window, until, caretBefore, state } = studio;
  const start = (await state()).text;
  const settle = () => window.evaluate(() => window.folioStudio.session.settled());
  const plain = () => app.evaluate(({ clipboard }) => clipboard.readText());
  // A formula beside the bold word.
  const added = "$a + b$ ";
  await window.evaluate(async ([at, text]) => {
    await window.folioStudio.session.edit("main.fol", "Add", [{ op: "editSource", range: { start: at, end: at }, text }]);
  }, [bytes(start.slice(0, start.indexOf(MARK))), added]);
  await settle();
  const doc = start.replace(MARK, `${added}${MARK}`);
  await until("the formula is there", shows(doc));
  const select = async (from, to) => {
    await window.evaluate(async ([a, b]) => {
      await window.folioStudio.session.select("main.fol", a, b);
      await window.folioStudio.session.settled();
    }, [bytes(doc.slice(0, doc.indexOf(from))), bytes(doc.slice(0, doc.indexOf(to) + to.length))]);
    await window.locator("#editor").focus();
  };
  const whole = `${added}${MARK}`;
  await select(added, MARK);
  await window.keyboard.press("ControlOrMeta+KeyC");
  // At once, before the core has given the markup.
  await window.keyboard.press("ArrowRight");
  await window.keyboard.press("ControlOrMeta+KeyV");
  await until("the copy is pasted with its look", (s) => s.text.includes(`${MARK}${whole}`) && s.laidOut);
  // Other programs have the text.
  assert.match(await plain(), /a \+ b Answer all$/u);
  await window.keyboard.press("ControlOrMeta+KeyV");
  await until("and again", (s) => s.text.includes(`${MARK}${whole}${whole}`) && s.laidOut);
  for (let i = 0; i < 2; i++) {
    await window.keyboard.press("ControlOrMeta+KeyZ");
    await settle();
  }
  await until("undo takes both back", shows(doc));
  // A formula is cut, by the keyboard and by the menu's command.
  for (const cut of [
    () => window.keyboard.press("ControlOrMeta+KeyX"),
    () => app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].webContents.cut()),
  ]) {
    await select("$a + b$", "$a + b$");
    await cut();
    await until("the formula is cut", shows(doc.replace("$a + b$", "")));
    await window.keyboard.press("ControlOrMeta+KeyV");
    await until("and pasted back", shows(doc));
    for (let i = 0; i < 2; i++) {
      await window.keyboard.press("ControlOrMeta+KeyZ");
      await settle();
    }
  }
  // What another program copies since is what is pasted, though its text is the same.
  await select(MARK, MARK);
  await window.keyboard.press("ControlOrMeta+KeyC");
  await settle();
  await app.evaluate(({ clipboard }) => clipboard.writeText("Answer all"));
  await window.keyboard.press("ArrowRight");
  await window.keyboard.press("ControlOrMeta+KeyV");
  await until("plain text stays plain", (s) => /Answer (?:\*allAnswer all\*|\*all\*Answer all)/u.test(s.text) && s.laidOut);
  for (let i = 0; i < 2; i++) {
    await window.keyboard.press("ControlOrMeta+KeyZ");
    await settle();
  }
  await until("undo takes it all back", shows(start));
});

test("the semantic toolbar makes the caret's paragraph a heading, as one undo step", { skip }, async () => {
  const { window, until, caretBefore, state } = studio;
  const start = (await state()).text;
  await caretBefore(MARK);
  const bar = window.getByRole("toolbar", { name: "Semantic toolbar" });
  await bar.getByRole("button", { name: "H2", exact: true }).click();
  const line = (s) => s.text.split("\n").find((l) => l.includes(MARK));
  await until("the paragraph becomes a heading", (s) => line(s)?.startsWith("== ") && s.laidOut);
  assert.equal(await bar.getByRole("button", { name: "H2", exact: true }).getAttribute("aria-pressed"), "true");
  await window.keyboard.press("ControlOrMeta+KeyZ");
  await until("undo makes it a paragraph again", shows(start));
});

test("the local formatting panel makes a part bold with a tracked override, as one undo step", { skip }, async () => {
  const { window, until, caretBefore, state } = studio;
  const start = (await state()).text;
  // The part's call, which can carry overrides: its paragraph is markup.
  await caretBefore("part(marks: 2)[\n    Calculate");
  const panel = window.locator("#local-formatting");
  const bold = panel.getByRole("button", { name: "Bold" });
  await bold.waitFor();
  await bold.click();
  await until("the part's call gets a tracked override",
    (s) => s.text.includes("#part(marks: 2, override: (font-weight: 700))[\n    Calculate") && s.laidOut);
  await window.waitForFunction(() => document.getElementById("local-formatting")
    ?.shadowRoot?.querySelector("[data-key=bold]")?.getAttribute("aria-pressed") === "true");
  await window.locator("#editor").focus();
  await window.keyboard.press("ControlOrMeta+KeyZ");
  await until("undo takes it away", shows(start));
});

test("a save writes the text that is shown", { skip }, async () => {
  const { window, root, until, state } = studio;
  const shown = (await state()).text;
  // The Save button: the menu's Ctrl+S is the system's, which synthetic
  // keys do not reach.
  await window.getByRole("button", { name: "Save" }).click();
  await until("the save ends", (s) => s.modified.length === 0, 10_000);
  // The core has the save; the main process writes the file just after.
  const onDisk = () => readFile(join(root, "main.fol"), "utf8");
  for (const end = Date.now() + 10_000; await onDisk() !== shown && Date.now() < end;) await new Promise((r) => setTimeout(r, 50));
  assert.equal(await onDisk(), shown);
});

test("a file changed on disk under unsaved edits is said until it is saved (#1930)", { skip }, async () => {
  const { window, root, until, caretBefore, state } = studio;
  const kept = /^main\.fol changed on disk; your unsaved edits are kept/u;
  await caretBefore("Calculate");
  await window.keyboard.type("Mine ");
  await until("the edit is laid out", (s) => s.text.includes("Mine Calculate") && s.laidOut);
  const path = join(root, "main.fol");
  await writeFile(path, `${await readFile(path, "utf8")}\n// Theirs.\n`);
  await until("the conflict is said", (s) => kept.test(s.status));
  // Neither what the window does with the change nor the next layout covers it.
  await window.keyboard.type("too ");
  await until("the next edit is laid out", (s) => s.text.includes("Mine too Calculate") && s.laidOut);
  assert.match((await state()).status, kept);
  await window.getByRole("button", { name: "Save" }).click();
  await until("the save ends it", (s) => s.modified.length === 0 && !kept.test(s.status));
  // The main process writes the file just after the core has the save.
  for (const end = Date.now() + 10_000; /Theirs/u.test(await readFile(path, "utf8")) && Date.now() < end;) await new Promise((r) => setTimeout(r, 50));
  // Said again by a second change, and ended by a save another window makes.
  await caretBefore("Mine");
  await window.keyboard.type("Still ");
  await until("the edit is laid out", (s) => s.text.includes("Still Mine") && s.laidOut);
  await writeFile(path, `${await readFile(path, "utf8")}\n// Theirs again.\n`);
  await until("the conflict is said again", (s) => kept.test(s.status));
  await window.evaluate(async () => {
    const event = { state: await window.folioStudio.client.save("main.fol") };
    await window.folioStudio.receive({ kind: "saved", path: "main.fol", event });
  });
  await caretBefore("Still");
  await window.keyboard.type("And ");
  await until("the next edit is said as usual", (s) => /unsaved changes$/u.test(s.status) && s.modified.length === 1);
});
