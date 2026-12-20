// The document's properties as the dialog reads and writes them (#160).

import assert from "node:assert/strict";
import { test } from "node:test";

import { docCall, docCallAt, docChanges, subjectText, titleText } from "../dist/renderer/document.js";

test("the fields written are shown as text", () => {
  assert.equal(titleText("[Physics: Paper 1]"), "Physics: Paper 1");
  assert.equal(titleText("title-of(x)"), "title-of(x)");
  assert.equal(titleText(null), "");
  assert.equal(subjectText('"Waves \\"and\\" sound"'), 'Waves "and" sound');
  assert.equal(subjectText("subject"), "subject");
});

test("only what changed is written", () => {
  const now = { title: "[Physics: Paper 1]", subject: '"Waves"' };
  assert.deepEqual(docChanges(now, { title: "Physics: Paper 1", subject: "Waves" }), { title: undefined, subject: undefined });
  assert.deepEqual(docChanges(now, { title: "Paper *2*", subject: "" }), { title: "[Paper \\*2\\*]", subject: null });
  assert.deepEqual(docChanges({ title: null, subject: null }, { title: "", subject: "Sound" }),
    { title: undefined, subject: '"Sound"' });
});

test("a file without the call starts with one", () => {
  assert.equal(docCall({ title: "Notes", subject: "" }), "#doc(title: [Notes])\n\n");
  assert.equal(docCall({ title: "", subject: "" }), null);
  assert.equal(docCallAt("// x\n#doc(title: [é])"), 5);
  assert.equal(docCallAt("é #doc()"), null);
});
