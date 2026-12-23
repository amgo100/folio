// The floating toolbar's placement (#1569): above the caret's line where
// there is room, below it otherwise, at an edge of the pages' area where
// neither side has its gap, never over the line, and hidden where nothing
// fits or the line is out of view.
import assert from "node:assert/strict";
import { test } from "node:test";

import { FloatingToolbar, GAP, MARGIN, place } from "../dist/renderer/float-toolbar.js";

const area = { left: 0, top: 0, right: 800, bottom: 600 };
const box = (left, top, right, bottom) => ({ left, top, right, bottom });
const overlaps = (at, w, h, avoid) =>
  at.left < avoid.right && at.left + w > avoid.left && at.top < avoid.bottom && at.top + h > avoid.top;

test("the toolbar goes above the line, centred on it", () => {
  const line = box(300, 200, 500, 220);
  const at = place(200, 40, line, area);
  assert.deepEqual(at, { left: 300, top: 200 - GAP - 40 });
});

test("the toolbar goes below a line at the top of the view", () => {
  const line = box(300, 10, 500, 30);
  const at = place(200, 40, line, area);
  assert.deepEqual(at, { left: 300, top: 30 + GAP });
});

test("the toolbar is kept inside the area's sides", () => {
  assert.equal(place(200, 40, box(0, 200, 20, 220), area).left, MARGIN);
  assert.equal(place(200, 40, box(780, 200, 800, 220), area).left, 800 - MARGIN - 200);
});

test("the toolbar never covers the line or the selection, and hides where it cannot fit", () => {
  // A selection filling the view but for a strip too small for the gap.
  const tall = box(100, 46, 700, 590);
  const at = place(200, 40, tall, area);
  assert.ok(at);
  assert.equal(at.top, MARGIN);
  assert.ok(!overlaps(at, 200, 40, tall));
  // A selection filling it all.
  assert.equal(place(200, 40, box(100, 20, 700, 580), area), null);
  // A line out of view, or none.
  assert.equal(place(200, 40, box(100, 700, 300, 720), area), null);
  assert.equal(place(200, 40, null, area), null);
  // Or scrolled out of view sideways.
  assert.equal(place(200, 40, box(-300, 200, -100, 220), area), null);
  assert.equal(place(200, 40, box(900, 200, 1000, 220), area), null);
});

test("a toolbar shown again is placed from its offset parent", () => {
  // Just enough of the DOM: a hidden box has no offset parent, as in a
  // browser, and the area's parent is another element than the box's.
  const rect = (left, top, right, bottom) => ({ left, top, right, bottom, width: right - left, height: bottom - top });
  globalThis.DOMRect ??= class { constructor() { Object.assign(this, rect(0, 0, 0, 0)); } };
  globalThis.window ??= { addEventListener() {}, removeEventListener() {} };
  globalThis.ResizeObserver ??= class { observe() {} disconnect() {} };
  globalThis.MutationObserver ??= class { observe() {} disconnect() {} };
  globalThis.document ??= { activeElement: null };
  const parent = { getBoundingClientRect: () => rect(100, 50, 900, 650) };
  const elsewhere = { getBoundingClientRect: () => rect(0, 0, 1000, 700) };
  const box = {
    hidden: true,
    style: {},
    offsetWidth: 200,
    offsetHeight: 40,
    get offsetParent() { return this.hidden ? null : parent; },
    addEventListener() {},
    querySelector: () => null,
    contains: () => false,
  };
  const area = {
    parentElement: elsewhere,
    children: [],
    addEventListener() {},
    removeEventListener() {},
    getBoundingClientRect: () => rect(100, 50, 900, 650),
  };
  const line = rect(400, 250, 600, 270);
  const toolbar = new FloatingToolbar(box, { selectionRect: () => line }, area);
  toolbar.update();
  assert.equal(box.hidden, false);
  // Above the line, centred on it, in its offset parent's coordinates.
  assert.equal(box.style.left, `${400 - 100}px`);
  assert.equal(box.style.top, `${250 - GAP - 40 - 50}px`);
  toolbar.dispose();
});
