// The graphic editor's model on a scripted core: the free-body diagram of
// SPEC §9.1 as `Project.graphic` reads it (fixture.json, from folio-node),
// parts hit by the pointer, drags made into operations snapped to the
// grid, one undo group per drag, and a label drag made as the change the
// core answers.

import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

import { fromPage, GraphicEditor, partAt, pointAt, snap, toPage } from "../src/index.ts";

const graphic = JSON.parse(readFileSync(new URL("fixture.json", import.meta.url), "utf8"));
const [block, reaction, weight] = graphic.parts;

test("coordinates, snapping and hits", () => {
  const p = toPage(graphic, [1.5, 3]);
  assert.ok(Math.abs(p.x - reaction.points[1].page.x) < 1e-6 && Math.abs(p.y - reaction.points[1].page.y) < 1e-6);
  const [x, y] = fromPage(graphic, p);
  assert.ok(Math.abs(x - 1.5) < 1e-9 && Math.abs(y - 3) < 1e-9);
  assert.deepEqual(snap(graphic, [1.234, -0.06]), [1.2, -0.1]);
  assert.equal(partAt(graphic, toPage(graphic, [1, 0.5])), 0, "inside the block");
  assert.equal(partAt(graphic, toPage(graphic, [1.5, -1])), 2, "on the weight's line");
  assert.equal(partAt(graphic, toPage(graphic, [6, 6])), null);
  assert.equal(pointAt(reaction, reaction.points[1].page), 1);
  assert.equal(pointAt(block, toPage(graphic, [2, 2])), null);
  assert.equal(weight.rules[0].selector, "arrow.force");
});

/** A core that answers with the fixture and records what it was asked. */
function scripted() {
  const calls = [];
  return {
    calls,
    graphic: () => graphic,
    edit: (path, label, op, group) => {
      calls.push({ label, op, group });
      return { path, changes: [[]], state: {} };
    },
    label: (path, at, part, x, y) => {
      calls.push({ label: "label", at, part, x, y });
      return { files: [{ path: "styles/overrides.fsty", range: { start: 0, end: 0 }, text: "#{a} { label-position: middle; }\n" }], label: "arrow:1" };
    },
    editSource: (path, label, range, text, group) => {
      calls.push({ label, path, range, text, group });
      return { path, changes: [[{ ...range, text }]], state: {} };
    },
  };
}

test("dragging an arrow's end writes snapped points in one group", async () => {
  const core = scripted();
  const editor = new GraphicEditor(core, "main.fol");
  assert.ok(await editor.open(3));
  const drag = editor.pointerDown(0, reaction.points[1].page);
  assert.equal(drag.kind, "point");
  assert.equal(editor.state.selected, 1);
  const head = reaction.points[1].page;
  await editor.pointerMove({ x: head.x + 1, y: head.y });
  assert.equal(core.calls.length, 0, "a move inside the grid's step writes nothing");
  await editor.pointerMove({ x: head.x + 14.2, y: head.y - 14.2 });
  await editor.pointerMove({ x: head.x + 28.4, y: head.y - 14.2 });
  await editor.pointerUp();
  assert.deepEqual(core.calls.map((c) => c.op), [
    { op: "setPoint", point: reaction.points[1].range, x: 2, y: 3.5 },
    { op: "setPoint", point: reaction.points[1].range, x: 2.5, y: 3.5 },
  ]);
  assert.equal(core.calls[0].group, core.calls[1].group, "one drag, one undo step");
  assert.equal(editor.state.drag, null);
});

test("moves that overlap are written in turn, the release after them", async () => {
  const core = scripted();
  const editor = new GraphicEditor(core, "main.fol");
  await editor.open(3);
  const head = reaction.points[1].page;
  editor.pointerDown(0, head);
  const first = editor.pointerMove({ x: head.x + 14.2, y: head.y - 14.2 });
  const second = editor.pointerMove({ x: head.x + 28.4, y: head.y - 14.2 });
  const third = editor.pointerMove({ x: head.x + 28.4, y: head.y - 28.4 });
  const up = editor.pointerUp();
  await Promise.all([first, second, third, up]);
  assert.deepEqual(
    core.calls.map((c) => [c.op.x, c.op.y]),
    [[2.5, 4]],
    "moves overtaken before their turn are left out: the last is written",
  );
  assert.equal(editor.state.drag, null, "the release ends the drag");
});

test("dragging the block moves it whole; arrow keys nudge it", async () => {
  const core = scripted();
  const editor = new GraphicEditor(core, "main.fol");
  await editor.open(3);
  const inside = toPage(graphic, [1, 0.5]);
  const drag = editor.pointerDown(0, inside);
  assert.equal(drag.kind, "move");
  await editor.pointerMove(toPage(graphic, [1.5, 0.5]));
  await editor.pointerMove(toPage(graphic, [1.5, 0.7]));
  await editor.pointerUp();
  assert.deepEqual(core.calls.map((c) => [c.op.dx, c.op.dy]), [[0.5, 0], [0, 0.2]]);
  assert.ok(await editor.nudge(-1, 0));
  assert.deepEqual(core.calls.at(-1).op, { op: "move", call: block.call, dx: -0.1, dy: 0 });
  assert.notEqual(core.calls.at(-1).group, core.calls[0].group);
  // A click away clears the selection.
  assert.equal(editor.pointerDown(0, toPage(graphic, [8, 8])), null);
  assert.equal(editor.state.selected, null);
  assert.equal(await editor.nudge(1, 0), false);
});

test("dragging a label writes its position on release", async () => {
  const core = scripted();
  const editor = new GraphicEditor(core, "main.fol");
  await editor.open(3);
  const box = weight.labelBox;
  const drag = editor.pointerDown(0, { x: box.x + 2, y: box.y + 2 });
  assert.equal(drag.kind, "label");
  const middle = toPage(graphic, [1.5, -0.75]);
  await editor.pointerMove(middle);
  assert.equal(core.calls.length, 0);
  await editor.pointerUp(middle);
  assert.deepEqual(core.calls[0], { label: "label", at: graphic.call.start + 1, part: 2, x: middle.x, y: middle.y });
  assert.equal(core.calls[1].path, "styles/overrides.fsty");
  assert.equal(editor.events.length, 1);
});

test("a strict label drag of two files is one change where the host links them", async () => {
  const core = scripted();
  core.label = (path, at, part, x, y) => {
    core.calls.push({ label: "label", at, part, x, y });
    return {
      files: [
        { path: "main.fol", range: { start: 4, end: 4 }, text: "<a> " },
        { path: "styles/overrides.fsty", range: { start: 0, end: 0 }, text: "#a { label-position: middle; }\n" },
      ],
      label: "a",
    };
  };
  core.change = (label, change) => {
    core.calls.push({ label, change: change.files.map((f) => f.path) });
    return change.files.map((f) => ({ path: f.path, changes: [[{ ...f.range, text: f.text }]], state: {} }));
  };
  const editor = new GraphicEditor(core, "main.fol");
  await editor.open(3);
  const box = weight.labelBox;
  editor.pointerDown(0, { x: box.x + 2, y: box.y + 2 });
  const middle = toPage(graphic, [1.5, -0.75]);
  await editor.pointerUp(middle);
  // The sheet first, then the drawing's file, in one call.
  assert.deepEqual(core.calls[1], { label: "Move label", change: ["styles/overrides.fsty", "main.fol"] });
  assert.equal(core.calls.length, 2);
  assert.equal(editor.events.length, 2);
});

test("a click on a label selects its part and writes nothing", async () => {
  const core = scripted();
  const editor = new GraphicEditor(core, "main.fol");
  await editor.open(3);
  const box = weight.labelBox;
  editor.pointerDown(0, { x: box.x + 2, y: box.y + 2 });
  await editor.pointerUp({ x: box.x + 3, y: box.y + 2 });
  assert.equal(core.calls.length, 0);
  assert.equal(editor.state.selected, 2);
});

test("the drawing's place follows edits made elsewhere", async () => {
  const asked = [];
  const core = { ...scripted(), graphic: (path, at) => (asked.push(at), graphic) };
  const editor = new GraphicEditor(core, "main.fol");
  await editor.open(graphic.call.start + 1);
  const event = { path: "main.fol", changes: [[{ start: 0, end: 0, text: "Zażółć\n" }]], state: {} };
  editor.sourceChanged(event);
  editor.sourceChanged({ ...event, path: "other.fol" });
  await editor.refresh();
  assert.equal(asked.at(-1), graphic.call.start + 1 + 11, "eleven bytes inserted before it");
  await editor.open(graphic.call.start + 1);
  editor.sourceChanged({ path: "main.fol", changes: [[{ start: graphic.call.start, end: graphic.call.end, text: "#draw[]" }]], state: {} });
  await editor.refresh();
  assert.equal(asked.at(-1), graphic.call.start, "inside a replaced range: its start");
});

test("tools draw new primitives, snapped, and Delete takes one away", async () => {
  const core = scripted();
  const editor = new GraphicEditor(core, "main.fol");
  await editor.open(3);
  const at = (x, y) => toPage(graphic, [x, y]);
  const adds = () => core.calls.filter((c) => c.op.op === "add").map((c) => c.op.primitive);

  // A rectangle dragged from corner to corner, its draft shown meanwhile.
  editor.setTool("rect");
  assert.equal(editor.pointerDown(0, at(0.04, 0.02)).kind, "create");
  await editor.pointerMove(at(2.96, 1.48));
  assert.deepEqual(editor.state.draft, { kind: "rect", points: [[0, 0], [3, 1.5]] });
  await editor.pointerUp();
  assert.deepEqual(adds().at(-1), { kind: "rect", from: [0, 0], to: [3, 1.5] });
  const { draw } = core.calls.at(-1).op;
  assert.ok(draw.start === draw.end && draw.start >= graphic.call.start - 1 && draw.start < graphic.call.end, "the drawing's place, as edits move it");
  assert.equal(editor.state.tool, "select", "back to selecting");
  assert.equal(editor.state.draft, null);

  // A click makes one of a set size.
  for (const [tool, made] of [
    ["circle", { kind: "circle", centre: [1, 1], radius: 1 }],
    ["arrow", { kind: "arrow", from: [1, 1], to: [3, 1] }],
    ["label", { kind: "label", at: [1, 1], text: "Label" }],
  ]) {
    editor.setTool(tool);
    editor.pointerDown(0, at(1, 1));
    await editor.pointerUp();
    assert.deepEqual(adds().at(-1), made, tool);
  }

  // A path clicked point by point, a repeated click left out, then finished.
  editor.setTool("path");
  for (const [x, y] of [[0, 0], [1, 1], [1, 1], [2, 0]]) {
    editor.pointerDown(0, at(x, y));
    await editor.pointerUp();
  }
  editor.hover(at(3, 3));
  assert.deepEqual(editor.state.draft.points, [[0, 0], [1, 1], [2, 0], [3, 3]]);
  assert.equal(adds().length, 4, "nothing added before it is finished");
  assert.ok(await editor.finish());
  assert.deepEqual(adds().at(-1), { kind: "path", points: [[0, 0], [1, 1], [2, 0]] });

  // Escape drops a draft; a path of one point is not added.
  editor.setTool("path");
  editor.pointerDown(0, at(0, 0));
  await editor.pointerUp();
  assert.ok(editor.cancel());
  assert.equal(editor.state.draft, null);
  editor.setTool("path");
  editor.pointerDown(0, at(0, 0));
  await editor.pointerUp();
  assert.equal(await editor.finish(), false);
  assert.equal(adds().length, 5);

  // Delete takes the selected part away, in a group of its own.
  editor.setTool("select");
  editor.select(2);
  assert.ok(await editor.remove());
  assert.deepEqual(core.calls.at(-1).op, { op: "delete", call: weight.call });
  assert.equal(editor.state.selected, null);
});

test("a double click draws once; parts and drawings code makes are left alone", async () => {
  const core = scripted();
  // The core answers slowly, as a real one does.
  let release;
  const slow = { ...core, edit: async (...args) => { await new Promise((r) => (release = r)); return core.edit(...args); } };
  const editor = new GraphicEditor(slow, "main.fol");
  await editor.open(3);
  const at = (x, y) => toPage(graphic, [x, y]);
  const adds = () => core.calls.filter((c) => c.op.op === "add");
  editor.setTool("rect");
  editor.pointerDown(0, at(1, 1));
  const first = editor.pointerUp();
  assert.equal(editor.state.tool, "select", "the tool goes back at once");
  // The second click of a double click, before the core has answered.
  assert.equal(editor.pointerDown(0, at(1, 1)), null);
  const second = editor.pointerUp();
  while (!release) await new Promise((r) => setTimeout(r, 0));
  release();
  await first;
  await second;
  assert.equal(adds().length, 1, "one rectangle");

  // A part a function makes is not deleted; a drawing one makes takes none.
  const made = { ...graphic, extendable: false, parts: graphic.parts.map((p) => ({ ...p, deletable: false })) };
  const fixed = new GraphicEditor({ ...core, graphic: () => made }, "main.fol");
  await fixed.open(3);
  fixed.select(2);
  assert.equal(await fixed.remove(), false);
  fixed.setTool("arrow");
  assert.equal(fixed.state.tool, "select", "no tool draws on it");

  // A shape ends where the button is released; Delete does nothing while a
  // part is being drawn, and drawing leaves no part selected.
  const plain = new GraphicEditor(core, "main.fol");
  await plain.open(3);
  plain.select(2);
  plain.setTool("rect");
  assert.equal(plain.state.selected, null);
  plain.pointerDown(0, at(0, 0));
  await plain.pointerUp(at(2, 1));
  assert.deepEqual(adds().at(-1).op.primitive, { kind: "rect", from: [0, 0], to: [2, 1] });
  plain.select(2);
  plain.setTool("path");
  plain.select(2);
  plain.pointerDown(0, at(0, 0));
  await plain.pointerUp();
  assert.equal(await plain.remove(), false);
  assert.equal(core.calls.filter((c) => c.op.op === "delete").length, 0);
});

test("the own centre and baseline are dragged, or placed by their tools", async () => {
  // As `Project.graphic` gives them from API 0.2.54, unwritten: the middle and the foot of the box.
  const { frame } = graphic;
  const own = (at, page, more = {}) => ({ at, page, written: false, draggable: true, ...more });
  const foot = frame.y + frame.height;
  const unset = {
    ...graphic,
    center: own(fromPage(graphic, { x: frame.x + frame.width / 2, y: frame.y + frame.height / 2 }), { x: frame.x + frame.width / 2, y: frame.y + frame.height / 2 }),
    baseline: own(fromPage(graphic, { x: frame.x, y: foot }), { x: frame.x, y: foot }),
  };
  const make = async (g) => {
    const core = { ...scripted() };
    core.graphic = () => g;
    const editor = new GraphicEditor(core, "main.fol");
    await editor.open(3);
    return { core, editor };
  };
  const draw = { start: graphic.call.start + 1, end: graphic.call.start + 1 };
  // The grip at the left end of the baseline; a press alone writes nothing.
  let { core, editor } = await make(unset);
  const grip = { x: frame.x - 5, y: foot };
  assert.equal(editor.pointerDown(0, grip).own, "baseline");
  await editor.pointerMove({ x: grip.x + 40, y: grip.y });
  await editor.pointerUp(grip);
  assert.equal(core.calls.length, 0, "along the line writes nothing");
  editor.pointerDown(0, grip);
  await editor.pointerMove(toPage(graphic, [-1, 0]));
  await editor.pointerUp();
  assert.deepEqual(core.calls.map((c) => c.op), [{ op: "setBaseline", draw, y: 0 }]);
  // Over the block, a press takes the block, not the centre nobody has
  // written; the tool places it there, and a written one is dragged.
  const inBlock = toPage(graphic, [1, 0.5]);
  ({ core, editor } = await make({ ...unset, center: own([1, 0.5], inBlock) }));
  assert.equal(editor.pointerDown(0, inBlock).kind, "move");
  await editor.pointerUp();
  editor.setTool("center");
  assert.equal(editor.pointerDown(0, inBlock).own, "center");
  assert.equal(editor.state.tool, "select");
  await editor.pointerUp(inBlock);
  assert.deepEqual(core.calls.map((c) => c.op), [{ op: "setCenter", draw, x: 1, y: 0.5 }]);
  ({ core, editor } = await make({ ...unset, center: own([1, 0.5], inBlock, { written: true }) }));
  assert.equal(editor.pointerDown(0, inBlock).own, "center");
  await editor.pointerUp(inBlock);
  assert.equal(core.calls.length, 0);
  // With a part selected too, and over a part's own point, where the cross shows.
  const tail = reaction.points[0].page;
  ({ core, editor } = await make({ ...unset, center: own([1.5, 1.5], tail, { written: true }) }));
  editor.select(0);
  assert.equal(editor.pointerDown(0, tail).own, "center");
  await editor.pointerUp();
  editor.select(1);
  assert.equal(editor.pointerDown(0, tail).kind, "point", "the selected part's point shows over it");
  await editor.pointerUp();
  // One off the grid goes to the grid value beside it.
  const off = { x: frame.x, y: toPage(graphic, [0, 0.25]).y };
  ({ core, editor } = await make({ ...unset, baseline: own([0, 0.25], off, { written: true }) }));
  editor.pointerDown(0, { x: frame.x - 5, y: off.y });
  await editor.pointerMove({ x: frame.x - 5, y: off.y + 1 });
  assert.equal(core.calls.length, 0, "a press that hardly moves writes nothing");
  // Nor where the drawing was read again during the press.
  core.graphic = () => ({ ...unset, baseline: own([0, 0.25], off, { written: true }) });
  await editor.refresh();
  await editor.pointerMove({ x: frame.x - 5, y: off.y + 2 });
  assert.equal(core.calls.length, 0, "read again, still nothing");
  await editor.pointerMove(toPage(graphic, [-0.2, 0.4]));
  await editor.pointerUp();
  assert.deepEqual(core.calls.map((c) => c.op.y), [0.4]);
  // One placed and refused leaves nothing held, and a press before the
  // core answers does nothing.
  ({ core, editor } = await make(unset));
  core.edit = async () => { throw new Error("refused"); };
  editor.setTool("center");
  editor.pointerDown(0, inBlock);
  const placed = editor.pointerUp(inBlock);
  assert.equal(editor.pointerDown(0, tail), null);
  await assert.rejects(placed, /refused/);
  assert.equal(editor.state.drag, null);
  assert.equal(editor.state.adding, false);
  // One the source computes is neither dragged nor placed.
  ({ core, editor } = await make({ ...unset, center: own([1, 0.5], inBlock, { written: true, draggable: false }) }));
  assert.equal(editor.pointerDown(0, inBlock).kind, "move");
  await editor.pointerUp();
  editor.setTool("center");
  assert.equal(editor.state.tool, "select");
});
