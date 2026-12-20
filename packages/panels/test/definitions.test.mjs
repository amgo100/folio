// The Definitions panel (SPEC §12.4, #160) on a stand-in core over the toy
// editing core: a lesson's `#let` constants and functions set, added and
// removed through the session's edits, each an undo step, and read again
// when the source changes.

import { test } from "node:test";
import assert from "node:assert/strict";

import { EditorSession } from "@folio/editor";
import { DefinitionsPanel, definitionText, showsValue } from "../src/index.ts";
import { toyCore } from "../../editor/test/toy.mjs";

const encoder = new TextEncoder();
const bytes = (s) => encoder.encode(s).length;

/** A definitions core over the toy core's text: one `#let` per line, values evaluated as numbers where they are. */
function toyDefinitions(editing) {
  const parse = (path) => {
    const all = editing.files.get(path);
    const out = [];
    const re = /^#(let ([\w-]+)(?:\(([^)]*)\))? = (.*))$/gmu;
    for (let m; (m = re.exec(all)); ) {
      const start = bytes(all.slice(0, m.index + 1));
      const end = start + bytes(m[1]);
      const expr = m[4];
      const exprStart = end - bytes(expr);
      out.push({
        path, name: m[2], params: m[3] ?? null, expr, start, end, exprStart, exprEnd: end,
        value: m[3] === undefined && /^[\d.]+$/u.test(expr) ? String(Number(expr)) : null, uses: 0,
        nameEnd: start + bytes(`let ${m[2]}`),
      });
    }
    return out;
  };
  const tail = (c) => (c.params == null ? ` = ${c.expr}` : `(${c.params}) = ${c.expr}`);
  return {
    calls: 0,
    definitions() {
      this.calls += 1;
      return [...editing.files.keys()].flatMap((path) => parse(path).map(({ nameEnd, ...d }) => d));
    },
    edit(change) {
      const found = parse(change.path);
      const at = (start) => {
        const d = found.find((f) => f.start === start);
        if (!d) throw new Error(`no definition starts at byte ${start}`);
        return d;
      };
      const one = (start, end, text) => ({ files: [{ path: change.path, range: { start, end }, text }], label: null });
      switch (change.kind) {
        case "set": {
          if (change.expr.includes("(") && !change.expr.includes(")")) {
            throw new Error(`\`${change.expr}\` does not read as one expression here`);
          }
          const d = at(change.start);
          return one(d.nameEnd, d.end, tail(change));
        }
        case "add": {
          if (found.some((f) => f.name === change.name)) throw new Error(`\`${change.name}\` is defined in this file already`);
          const last = found.at(-1);
          return last
            ? one(last.end, last.end, `\n#let ${change.name}${tail(change)}`)
            : one(0, 0, `#let ${change.name}${tail(change)}\n`);
        }
        case "remove": {
          const d = at(change.start);
          return one(d.start - 1, d.end + 1, "");
        }
      }
    },
  };
}

const MAIN = "#let g = 9.81\n#let height(x, u: 1) = x - g * x * x / (2 * u * u)\n\nA ball falls.\n";

async function setup(files = { "main.fol": MAIN }) {
  const editing = toyCore(files);
  const session = new EditorSession(editing);
  for (const path of Object.keys(files)) await session.open(path);
  const core = toyDefinitions(editing);
  const panel = new DefinitionsPanel(session, core, { delay: 0 });
  const errors = [];
  panel.onError = (e) => errors.push(e);
  await panel.refresh();
  return { session, panel, core, editing, errors };
}

test("definitions are listed and set in place", async () => {
  const { panel, editing, session, errors } = await setup();
  assert.deepEqual(panel.definitions.map((d) => d.name), ["g", "height"]);
  assert.equal(definitionText(panel.definitions[1]), "height(x, u: 1) = x - g * x * x / (2 * u * u)");
  assert.equal(showsValue(panel.definitions[0]), false);
  panel.startEdit(panel.definitions[0]);
  panel.editing.draft.expr = "9.8";
  assert.equal(await panel.commitEdit(), true);
  assert.equal(panel.editing, null);
  assert.match(editing.files.get("main.fol"), /^#let g = 9\.8\n/u);
  // A value made a function, a function of none, and a value again.
  assert.equal(await panel.set(panel.keyOf(panel.definitions[0]), { params: "k", expr: "9.8 * k" }), true);
  assert.match(editing.files.get("main.fol"), /^#let g\(k\) = 9\.8 \* k\n/u);
  assert.equal(await panel.set(panel.keyOf(panel.definitions[0]), { params: " ", expr: "9.8" }), true);
  assert.match(editing.files.get("main.fol"), /^#let g\(\) = 9\.8\n/u);
  assert.equal(await panel.set(panel.keyOf(panel.definitions[0]), { params: null, expr: "9.8" }), true);
  assert.match(editing.files.get("main.fol"), /^#let g = 9\.8\n/u);
  await session.undo();
  await session.undo();
  // Each change is an undo step.
  await session.undo();
  await panel.refresh();
  assert.equal(panel.definitions[0].expr, "9.8");
  assert.deepEqual(errors, []);
  panel.dispose();
});

test("definitions are added and removed", async () => {
  const { panel, editing, errors } = await setup();
  panel.startAdd("main.fol", true);
  panel.adding.name = "range-of";
  panel.adding.draft = { params: "u", expr: "u * u / g" };
  assert.equal(await panel.commitAdd(), true);
  assert.equal(panel.adding, null);
  assert.match(editing.files.get("main.fol"), /\n#let range-of\(u\) = u \* u \/ g\n\nA ball/u);
  assert.equal(await panel.add("main.fol", "speed", { params: null, expr: "12" }), true);
  const speed = panel.definitions.find((d) => d.name === "speed");
  assert.equal(await panel.remove(panel.keyOf(speed)), true);
  assert.doesNotMatch(editing.files.get("main.fol"), /speed/u);
  assert.deepEqual(errors, []);
  panel.dispose();
});

test("a refused change keeps the draft and says why", async () => {
  const { panel, editing, errors } = await setup();
  panel.startEdit(panel.definitions[0]);
  panel.editing.draft.expr = "(1, 2";
  assert.equal(await panel.commitEdit(), false);
  assert.notEqual(panel.editing, null);
  assert.match(panel.error, /does not read as one expression/u);
  assert.equal(editing.files.get("main.fol"), MAIN);
  assert.equal(await panel.add("main.fol", "g", { params: null, expr: "1" }), false);
  assert.match(panel.error, /defined in this file already/u);
  panel.editing.draft.expr = "10";
  assert.equal(await panel.commitEdit(), true);
  assert.equal(panel.error, null);
  assert.deepEqual(errors, []);
  panel.dispose();
});

test("a change acts on the definition it was asked for after an edit moves it", async () => {
  const { session, panel, editing, errors } = await setup();
  const key = panel.keyOf(panel.definitions[1]);
  const edited = session.edit("main.fol", "Edit source", [{ op: "editSource", range: { start: 0, end: 0 }, text: "#let k = 2\n" }]);
  const set = panel.set(key, { params: "x", expr: "x / 2" });
  await Promise.all([edited, set]);
  assert.equal(editing.files.get("main.fol"),
    "#let k = 2\n#let g = 9.81\n#let height(x) = x / 2\n\nA ball falls.\n");
  assert.deepEqual(panel.definitions.map((d) => d.name), ["k", "g", "height"]);
  assert.deepEqual(errors, []);
  panel.dispose();
});

test("edits of the sources are read once they come together", async () => {
  const { session, panel, core, errors } = await setup({ "main.fol": MAIN, "lib.fol": "#let c = 3\n" });
  assert.deepEqual(panel.files.map((f) => [f.path, f.definitions.length]), [["main.fol", 2], ["lib.fol", 1]]);
  const before = core.calls;
  await Promise.all([
    session.edit("lib.fol", "Edit source", [{ op: "editSource", range: { start: 0, end: 0 }, text: "#let a = 1\n" }]),
    session.edit("lib.fol", "Edit source", [{ op: "editSource", range: { start: 0, end: 0 }, text: "#let b = 2\n" }]),
  ]);
  await new Promise((resolve) => setTimeout(resolve, 5));
  await panel.refresh();
  assert.deepEqual(panel.files[1].definitions.map((d) => d.name), ["b", "a", "c"]);
  assert.ok(core.calls - before <= 3, `${core.calls - before} readings`);
  assert.deepEqual(errors, []);
  panel.dispose();
});

test("a reading that failed is cleared by the next that succeeds", async () => {
  const { panel, core, errors } = await setup();
  const read = core.definitions;
  core.definitions = () => { throw new Error("cancelled"); };
  await panel.refresh();
  assert.equal(panel.error, "cancelled");
  core.definitions = read;
  await panel.refresh();
  assert.equal(panel.error, null);
  assert.equal(panel.definitions.length, 2);
  assert.deepEqual(errors, []);
  panel.dispose();
});

test("a key finds its definition among twins after a reading it has not had", async () => {
  const { panel } = await setup({ "main.fol": "#let g = 1\n#let g = 2\nText.\n" });
  const key = panel.keyOf(panel.definitions[1]);
  const row = (start, expr) => ({ path: "main.fol", name: "g", params: null, expr, start, end: start + 9, value: null, uses: 0 });
  // The first `g` was taken out above it: the second is now the only one.
  assert.equal(panel.find(key, [row(0, "2")]).expr, "2");
  // A twin written as it is was typed above it: the one nearest stays.
  assert.equal(panel.find(key, [row(0, "2"), row(11, "1"), row(22, "2")]).start, 22);
  // Another `g` was typed above it: the one still written as `2`.
  assert.equal(panel.find(key, [row(0, "5"), row(11, "1"), row(22, "2")]).start, 22);
});
