// The compare and view modes' reading of variants and decks (#1570): what
// the views compute without a window.

import assert from "node:assert/strict";
import { test } from "node:test";

import {
  VARIANT_COLOURS, roleColour, shownPages, thumbnailPages, variantColour, variantLabel,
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

test("a variant with a role takes its colour, and one without takes a colour no role takes", () => {
  const roles = { exam: "#2f5bd3", markscheme: "#b4540a" };
  const role = (v) => (roles[v] ? { colour: roles[v] } : null);
  const variants = ["exam", "solutions", "markscheme", "notes"];
  assert.equal(roleColour("exam", variants, role), "#2f5bd3");
  assert.equal(roleColour("markscheme", variants, role), "#b4540a");
  assert.equal(roleColour("solutions", variants, role), VARIANT_COLOURS[2]);
  assert.equal(roleColour("notes", variants, role), VARIANT_COLOURS[3]);
  assert.equal(roleColour("other", variants, role), "#5B6470");
  assert.equal(roleColour("exam", ["exam", "markscheme"], () => null), VARIANT_COLOURS[0]);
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
