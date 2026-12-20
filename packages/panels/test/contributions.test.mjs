// Components' Studio contributions (#1563) on the stand-in core
// (`toy.mjs`), with `contributions` answered from its text as the exam
// answers them: read for the build edited and again after edits and when
// the build changes, a variant's role found by name, a summary row leading
// to where its instance is written, after an edit too, and the commands inserting an entry
// and setting a field of the element around the caret.

import { afterEach, test } from "node:test";
import assert from "node:assert/strict";

import { EditorSession } from "@folio/editor";
import { ContributionsModel, Panels } from "../src/index.ts";
import { calls, toyPanels } from "./toy.mjs";

const MAIN = "#question(marks: 3)[\n#part(marks: 1)[Find the force.]\n]\n";

const errors = [];
afterEach(() => {
  const failures = errors.splice(0);
  assert.deepEqual(failures, [], "no call failed");
});

/** The exam's contributions, from the toy core's text. */
function contributions(editing, asked) {
  return (build, lang) => {
    asked.push([build.variant, lang]);
    const text = editing.files.get("main.fol");
    const found = calls(text).filter((c) => c.name === "question" || c.name === "part");
    const marks = (c) => c.fields.find(([n]) => n === "marks")?.[1] ?? "";
    const total = found.filter((c) => c.name === "part").reduce((n, c) => n + Number(marks(c)), 0);
    return {
      status: [{ component: "exam", name: "total-marks", label: lang === "pl" ? "Punkty" : "Marks", value: String(total) }],
      panels: [{
        component: "exam", name: "questions", title: "Questions", columns: ["No.", "Marks"],
        rows: found.map((c, i) => ({
          element: `exam.${c.name}`, depth: c.name === "part" ? 1 : 0, cells: [String(i + 1), marks(c)],
          location: { path: "main.fol", bytes: { start: c.start + 1, end: c.end } },
        })),
      }],
      commands: [
        { component: "exam", name: "insert-question", label: "Question", action: { kind: "insert", entry: "question" } },
        { component: "exam", name: "two-marks", label: "Two marks", action: { kind: "setField", element: "part", field: "marks", value: "2" } },
      ],
      roles: [
        { component: "exam", variant: "exam", label: "Paper", colour: "#2f5bd3" },
        { component: "exam", variant: "markscheme", label: "Mark scheme", colour: "#b4540a" },
      ],
    };
  };
}

async function setup() {
  const { editing, panels: core } = toyPanels({ "main.fol": MAIN });
  const asked = [];
  core.contributions = contributions(editing, asked);
  core.insertMenu = () => [{
    label: "Question", detail: "component `exam`", entry: "question", element: "question", kind: "block",
    fields: [["marks", "1"]], body: "Question text.", required: [{ name: "marks", type: "int" }], shape: "blocks",
    wraps: false, source: null,
  }];
  const session = new EditorSession(editing);
  session.onError = (e) => errors.push(e);
  const panels = new Panels(session, core, { variant: "exam" }, { checkDelay: 0, caretDelay: 0 });
  const events = [];
  panels.subscribe((e) => (e.kind === "error" ? errors.push(e.error) : events.push(e)));
  await session.open("main.fol");
  await panels.refreshAll();
  await panels.settled();
  const model = new ContributionsModel(panels, { delay: 0 });
  model.onError = (e) => errors.push(e);
  await model.refresh();
  return { session, panels, editing, model, asked, events };
}

const wait = (ms = 20) => new Promise((r) => setTimeout(r, ms));

test("contributions are read for the build edited, and again after edits and another build", async () => {
  const { session, panels, model, asked } = await setup();
  assert.ok(model.supported);
  assert.equal(model.current.status[0].value, "1");
  assert.deepEqual(asked.at(-1), ["exam", "en"]);
  assert.equal(model.role("markscheme").label, "Mark scheme");
  assert.equal(model.role("exam").colour, "#2f5bd3");
  assert.equal(model.role("notes"), null);
  assert.equal(model.role(null), null);

  // An edit: read again once edits pause.
  const text = session.text("main.fol");
  await session.edit("main.fol", "Marks", [{ op: "editSource", range: { start: text.indexOf("1)"), end: text.indexOf("1)") + 1 }, text: "4" }]);
  await wait();
  await model.refresh();
  assert.equal(model.current.status[0].value, "4");

  // Another build.
  await panels.builds.choose({ variant: "markscheme" });
  await wait();
  await model.refresh();
  assert.deepEqual(asked.at(-1), ["markscheme", "en"]);
  model.dispose();
});

test("a summary row leads to where its instance is written", async () => {
  const { model, events } = await setup();
  const rows = model.current.panels[0].rows;
  assert.deepEqual(rows.map((r) => [r.element, r.depth]), [["exam.question", 0], ["exam.part", 1]]);
  assert.ok(await model.reveal(rows[1]));
  assert.deepEqual(events.at(-1), { kind: "reveal", path: "main.fol", range: rows[1].location.bytes });
  assert.equal(await model.reveal({ ...rows[1], location: null }), false);
  model.dispose();
});

test("a row read before an edit leads to where its instance stands after it", async () => {
  const { session, model, events } = await setup();
  const before = model.current.panels[0].rows[1];
  // Text typed before the part, with the reading not yet made again.
  await session.edit("main.fol", "Typing", [{ op: "editSource", range: { start: 0, end: 0 }, text: "Read the question.\n\n" }]);
  const now = await model.locate(before);
  assert.notEqual(now, before);
  assert.equal(now.location.bytes.start, before.location.bytes.start + 20);
  assert.ok(await model.reveal(before));
  assert.deepEqual(events.at(-1).range, now.location.bytes);
  // Read again: the row itself, and the row of the reading before still
  // moved; a row of an older reading, or none read, leads nowhere.
  await model.refresh();
  const fresh = model.current.panels[0].rows[1];
  assert.equal(await model.locate(fresh), fresh);
  assert.deepEqual(fresh.location.bytes, now.location.bytes);
  assert.deepEqual((await model.locate(before)).location.bytes, now.location.bytes);
  assert.equal(await model.locate(now), null);
  await session.edit("main.fol", "Typing", [{ op: "editSource", range: { start: 0, end: 0 }, text: "x" }]);
  await model.refresh();
  assert.equal(await model.locate(before), null);
  // A replacement from the instance's start keeps the start.
  {
    const row = model.current.panels[0].rows[1];
    const { start, end } = row.location.bytes;
    const text = session.text("main.fol");
    await session.edit("main.fol", "Paste", [{ op: "editSource", range: { start, end: start + 2 }, text: text.slice(start, start + 2) + "x" }]);
    assert.deepEqual((await model.locate(row)).location.bytes, { start, end: end + 1 });
    await session.edit("main.fol", "Cut", [{ op: "editSource", range: { start: start + 2, end: start + 3 }, text: "" }]);
    await model.refresh();
  }
  // Typing just before the instance moves its start past the new text.
  const row = model.current.panels[0].rows[1];
  const at = row.location.bytes.start;
  await session.edit("main.fol", "Typing", [{ op: "editSource", range: { start: at, end: at }, text: "ab" }]);
  assert.deepEqual((await model.locate(row)).location.bytes, { start: at + 2, end: row.location.bytes.end + 2 });
  model.dispose();
});

test("commands insert an entry and set a field of the element around the caret", async () => {
  const { session, model } = await setup();
  const [insert, set] = model.current.commands;

  // The caret in the part's text: its marks set.
  const at = new TextEncoder().encode(MAIN.slice(0, MAIN.indexOf("Find"))).length;
  await session.select("main.fol", at, at);
  assert.ok(await model.run(set));
  assert.match(session.text("main.fol"), /#part\(marks: 2\)/u);

  // Outside any part: nothing to set.
  await session.select("main.fol", 0, 0);
  assert.equal(await model.run(set), false);

  // An entry inserted after the caret's block, as the insert menu does.
  await session.select("main.fol", at, at);
  assert.ok(await model.run(insert));
  assert.match(session.text("main.fol"), /#question\(marks: 1\)\[\s*Question text\.\s*\]/u);
  model.dispose();
});
