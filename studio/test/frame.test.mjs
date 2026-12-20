// The window frame's kept layout (#1567): what a project's layout reads
// back as, whatever the store holds.

import assert from "node:assert/strict";
import { test } from "node:test";

import { clampSize, DEFAULT_LAYOUT, readLayout } from "../dist/renderer/frame.js";

test("no kept layout is the default", () => {
  assert.deepEqual(readLayout(null), DEFAULT_LAYOUT);
  assert.deepEqual(readLayout("not json"), DEFAULT_LAYOUT);
  assert.deepEqual(readLayout("[1, 2]"), DEFAULT_LAYOUT);
  assert.deepEqual(readLayout("null"), DEFAULT_LAYOUT);
});

test("a kept layout is read back region by region, its sizes within limits", () => {
  const layout = readLayout(JSON.stringify({
    navigator: { size: 10, collapsed: true, tab: "definitions" },
    context: { size: 400, collapsed: "yes", tab: 3 },
    dock: { size: 99999, collapsed: false, tab: "problems" },
    other: { size: 1 },
  }));
  assert.deepEqual(layout.navigator, { size: 180, collapsed: true, tab: "definitions" });
  // A value of the wrong type is the default's.
  assert.deepEqual(layout.context, { size: 400, collapsed: false, tab: null });
  assert.deepEqual(layout.dock, { size: 720, collapsed: false, tab: "problems" });
  assert.equal("other" in layout, false);
});

test("a size is clamped and rounded", () => {
  assert.equal(clampSize("dock", 250.6), 251);
  assert.equal(clampSize("navigator", Number.NEGATIVE_INFINITY), 180);
  assert.equal(clampSize("context", 1e9), 640);
});

test("reading a layout never changes the default", () => {
  readLayout(JSON.stringify({ dock: { size: 300 } }));
  assert.equal(DEFAULT_LAYOUT.dock.size, 240);
});
