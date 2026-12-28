// The export dialog's reading of builds and reports (#1571), and where a
// presentation starts: what the dialog and Present compute without a window.

import assert from "node:assert/strict";
import { test } from "node:test";

import {
  buildName, checklist, chosenBuilds, fileLines, leakSummary, reportLines, stateText, summary,
} from "../dist/renderer/export.js";
import { slideStep } from "../dist/shared/messages.js";

const pdf = { variant: "exam", version: null, target: "pdf" };
const docx = { variant: "exam", version: null, target: "docx" };
const pptx = { variant: "markscheme", version: null, target: "pptx" };

const file = (build, more = {}) => ({ build, path: `out/${build.variant}.${build.target}`, errors: 0, warnings: 0, problem: null,
  leaks: "passed", leakMessages: [], diagnostics: [], report: null, ms: 1, ...more });

test("the checklist has a row per variant with its targets, and the versions", () => {
  const a = { variant: "exam", version: "A", target: "pdf" };
  const b = { variant: "exam", version: "B", target: "pdf" };
  const ma = { variant: "markscheme", version: "A", target: "docx" };
  assert.deepEqual(checklist([a, b, ma]), {
    variants: [{ variant: "exam", targets: ["pdf"] }, { variant: "markscheme", targets: ["docx"] }],
    versions: ["A", "B"],
  });
  // A version or a cell unticked leaves its builds out.
  const off = new Set([JSON.stringify(["version", "B"]), JSON.stringify(["cell", "markscheme", "docx"])]);
  assert.deepEqual(chosenBuilds([a, b, ma], off), [a]);
  assert.deepEqual(chosenBuilds([pdf, docx], new Set()), [pdf, docx]);
  assert.equal(buildName({ variant: "markscheme", version: "B", target: "pptx" }), "Markscheme · B · PowerPoint");
  assert.equal(buildName({ variant: null, version: null, target: "docx" }), "Document · Word");
});

test("an export report lists only what differs from the pages", () => {
  const lines = reportLines([
    { kind: "unsupported", property: "baseline-grid", element: "doc", count: 3 },
    { kind: "direct", property: "space-before", element: "p", reason: "no-export-name", count: 1 },
    { kind: "style", name: "Question", styles: "paragraph" },
    { kind: "picture", element: "draw", reason: "a label holding an image", count: 1 },
    { kind: "from-pages", element: "callout", count: 2 },
    { kind: "font", family: "Inter", embedded: true },
    { kind: "font", family: "Garamond", embedded: false },
    { kind: "animation", slide: 4, title: "Range", still: [{ element: "animate", reason: "start" }] },
    { kind: "animation", slide: 5, title: null, still: [] },
  ]);
  assert.deepEqual(lines, [
    "baseline-grid on doc is left out (3×)",
    "draw is drawn as a picture: a label holding an image",
    "callout is framed as Folio's pages break it, so it can drift after edits in Word (2×)",
    "The font Garamond is not embedded: readers need it installed",
    "Slide 4 (Range): 1 thing PowerPoint does not play",
  ]);
  const f = file(docx, { report: [{ kind: "font", family: "Garamond", embedded: false }],
    diagnostics: [{ severity: "warning", code: "x", message: "careful", at: "main.fol, line 3", hints: ["Look again."] }] });
  assert.deepEqual(fileLines(f), ["The font Garamond is not embedded: readers need it installed",
    "Warning: careful (main.fol, line 3). Look again."]);
});

test("the leak check's answers are summed over the files", () => {
  assert.equal(leakSummary([]).state, "none");
  assert.deepEqual(leakSummary([file(pdf), file(docx)]), { state: "passed", found: [], passed: 2 });
  assert.equal(leakSummary([file(pdf, { leaks: "unchecked" })]).state, "unchecked");
  const leaked = leakSummary([file(pdf), file(pptx, { path: null, leaks: "leaked", leakMessages: ["an answer"] })]);
  assert.deepEqual(leaked, { state: "leaked", found: ["Markscheme · PowerPoint: an answer"], passed: 1 });
  // A file the check could not search whole is no pass, and no leak.
  assert.deepEqual(leakSummary([file(pdf), file(pptx, { leaks: "incomplete", leakMessages: ["unreadable"] })]),
    { state: "incomplete", found: ["Markscheme · PowerPoint: unreadable"], passed: 1 });
});

test("a build's state and the export's summary say what was written", () => {
  assert.equal(stateText({ state: "idle" }), "not exported yet");
  assert.equal(stateText({ state: "building" }), "building…");
  assert.match(stateText({ state: "done", file: file(pdf, { warnings: 2 }), at: 0 }), /^written at .+, 2 warnings$/u);
  assert.equal(stateText({ state: "done", file: file(pdf, { path: null, problem: "1 error" }), at: 0 }), "not written: 1 error");
  const pin = { pinned: "0.1.0", compiler: "0.0.0", matches: false };
  assert.equal(summary({ pin, files: [file(pdf), file(docx, { path: null, problem: "1 error" })] }, 3),
    "Exported out/exam.pdf. Not exported: Exam · Word (1 error). Stopped before 1 more. "
    + "Built with Folio 0.0.0, not the pinned 0.1.0: the output may differ.");
});

test("a presentation starts where the window asks, if that is a place", () => {
  assert.deepEqual(slideStep({ slide: 3, step: 2 }), { slide: 3, step: 2, part: 0 });
  assert.deepEqual(slideStep({ slide: 3, step: 2, part: 1 }), { slide: 3, step: 2, part: 1 });
  assert.equal(slideStep({ slide: 3, step: 2, part: -1 }), null);
  assert.equal(slideStep({ slide: 3, step: 0 }), null);
  assert.equal(slideStep({ slide: -1, step: 1 }), null);
  assert.equal(slideStep({ slide: 1.5, step: 1 }), null);
  assert.equal(slideStep(null), null);
  assert.equal(slideStep("2"), null);
});
