// The document's properties as the dialog reads and writes them (#160).

import assert from "node:assert/strict";
import { test } from "node:test";

import { docCall, docCallsAt, docChanges, subjectText, titleText } from "../dist/renderer/document.js";

test("the fields written are shown as text", () => {
  assert.equal(titleText("[Physics: Paper 1]"), "Physics: Paper 1");
  // Its escapes read, and a title written again as it was.
  assert.equal(titleText("[Physics: Paper 2 \\[mechanics\\]]"), "Physics: Paper 2 [mechanics]");
  assert.equal(titleText("[Physics:\n  Paper 1]"), "Physics: Paper 1");
  // Formatted, or an expression: not changed by the dialog.
  assert.equal(titleText("[Physics: *Paper* 1]"), null);
  assert.equal(titleText("title-of(x)"), null);
  assert.equal(titleText(null), "");
  assert.equal(subjectText('"Waves \\"and\\" sound\\tand \\u{e9}"'), 'Waves "and" sound and é');
  assert.equal(subjectText("meta.subject"), null);
});

test("only what changed is written", () => {
  const now = { title: "[Physics: Paper 1]", subject: '"Waves"' };
  assert.deepEqual(docChanges(now, { title: "Physics: Paper 1", subject: "Waves" }), { title: undefined, subject: undefined });
  assert.deepEqual(docChanges(now, { title: "Paper *2*", subject: "" }), { title: "[Paper \\*2\\*]", subject: null });
  // What the dialog cannot show is left, and line breaks are no change.
  assert.deepEqual(docChanges({ title: "[*Bold*]", subject: '"A\\nB"' }, { title: "x", subject: "A B" }),
    { title: undefined, subject: undefined });
  assert.deepEqual(docChanges({ title: "[A \\[b\\]]", subject: null }, { title: "A [c]", subject: "" }),
    { title: "[A \\[c\\]]", subject: undefined });
  assert.deepEqual(docChanges({ title: null, subject: null }, { title: "", subject: "Sound" }),
    { title: undefined, subject: '"Sound"' });
});

test("a file without the call starts with one", () => {
  assert.equal(docCall({ title: "Notes", subject: "" }), "#doc(title: [Notes])\n\n");
  assert.equal(docCall({ title: "", subject: "" }), null);
  assert.deepEqual(docCallsAt("/*\n#doc(\n*/\n#doc(title: [é])"), [3, 12]);
  assert.deepEqual(docCallsAt("é #doc()"), []);
});
