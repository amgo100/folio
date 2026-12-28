// The marks over a drawing being edited, and the status line of a part.

import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

import { describePart, graphicOverlay } from "../src/index.ts";

const graphic = JSON.parse(readFileSync(new URL("./fixture.json", import.meta.url), "utf8"));

test("the frame, the selected part and its points", () => {
  assert.equal(graphicOverlay({ graphic: null, selected: null, drag: null }), null);
  const none = graphicOverlay({ graphic, selected: null, drag: null });
  assert.equal(none.page, graphic.page);
  assert.deepEqual(none.overlay.marks.map((m) => m.handle), ["breadcrumb"]);
  assert.deepEqual(none.overlay.marks[0].rect, graphic.frame);
  const reaction = graphic.parts[1];
  const one = graphicOverlay({ graphic, selected: 1, drag: null }, { handle: 4 });
  const snaps = one.overlay.marks.filter((m) => m.handle === "snap");
  assert.equal(snaps.length, reaction.points.filter((p) => p.draggable).length);
  assert.deepEqual(snaps[1].rect, { x: reaction.points[1].page.x - 2, y: reaction.points[1].page.y - 2, width: 4, height: 4 });
  const dragging = graphicOverlay({ graphic, selected: 2, drag: { kind: "label", part: 2, from: { x: 0, y: 0 }, to: { x: 10, y: 20 } } });
  assert.deepEqual(dragging.overlay.marks.at(-1).rect, { x: 7.5, y: 17.5, width: 5, height: 5 });
});

test("the own centre is a cross and the baseline a line with a grip", () => {
  const { frame } = graphic;
  const own = (x, y, draggable) => ({ at: [0, 0], page: { x, y }, written: true, draggable });
  const g = { ...graphic, center: own(100, 90, true), baseline: own(frame.x, 120, true) };
  const rects = (g) => graphicOverlay({ graphic: g, selected: null, drag: null }).overlay.marks.slice(1).map((m) => m.rect);
  assert.deepEqual(rects(g), [
    { x: 96, y: 90, width: 8, height: 0 },
    { x: 100, y: 86, width: 0, height: 8 },
    { x: frame.x - 5, y: 120, width: frame.width + 10, height: 0 },
    { x: frame.x - 7.5, y: 117.5, width: 5, height: 5 },
  ]);
  // No grip on one the source computes.
  assert.equal(rects({ ...g, baseline: own(frame.x, 120, false) }).length, 3);
});

test("a part's status line names the rule that styles it", () => {
  assert.equal(describePart({ graphic, selected: null, drag: null }), null);
  const text = describePart({ graphic, selected: 2, drag: null });
  assert.equal(text, "arrow.force.weight: arrow.force (main.fsty) sets stroke, label-side");
});
