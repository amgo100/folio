// The compare and view modes' reading of variants and decks (#1570): what
// the views compute without a window.

import assert from "node:assert/strict";
import { test } from "node:test";

import {
  VARIANT_COLOURS, shownPages, thumbnailPages, variantColour, variantLabel,
} from "../dist/renderer/views.js";

// Two slides: the first of two steps, the second of one, with a sample page.
const manifest = {
  pages: [
    { index: 0, label: "1a", slide: 0, step: 1, kind: "step" },
    { index: 1, label: "1b", slide: 0, step: 2, kind: "step" },
    { index: 2, label: "2", slide: 1, step: 1, kind: "step" },
    { index: 3, label: "2-s1", slide: 1, step: 1, kind: "sample" },
  ],
  slides: [
    { index: 0, label: null, steps: 2, title: "One", first_page: 0 },
    { index: 1, label: null, steps: 1, title: "Two", first_page: 2 },
  ],
};

test("a variant's colour follows its place among the project's variants", () => {
  const variants = ["exam", "markscheme"];
  assert.equal(variantColour("exam", variants), VARIANT_COLOURS[0]);
  assert.equal(variantColour("markscheme", variants), VARIANT_COLOURS[1]);
  assert.equal(variantColour("notes", variants), "#5B6470");
  const many = Array.from({ length: VARIANT_COLOURS.length + 1 }, (_, i) => `v${i}`);
  assert.equal(variantColour(many.at(-1), many), VARIANT_COLOURS[0]);
  assert.equal(variantLabel("markscheme"), "Markscheme");
  assert.equal(variantLabel(null), "Document");
});

test("the pages a layout shows are matched as the step strip matches them", () => {
  assert.equal(shownPages(null, 3), null);
  assert.deepEqual(shownPages(manifest, 4), manifest.pages);
  assert.deepEqual(shownPages(manifest, 3).map((p) => p.label), ["1a", "1b", "2"]);
  assert.deepEqual(shownPages(manifest, 2).map((p) => p.label), ["1b", "2"]);
  assert.equal(shownPages(manifest, 5), null);
});

test("each slide's thumbnail is the page of its last step", () => {
  assert.deepEqual([...thumbnailPages(manifest, 3)], [[0, 1], [1, 2]]);
  assert.deepEqual([...thumbnailPages(manifest, 2)], [[0, 0], [1, 1]]);
  assert.deepEqual([...thumbnailPages(manifest, 7)], []);
});
