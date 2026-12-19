// The page view's accessible mirror (#164): what the caret's node is,
// what a screen reader hears of it, and the addon core's mirror read from
// `folio-node`'s `Pages.mirror`. The DOM it makes is checked in Chromium
// by `element.test.mjs` and Studio's end-to-end tests.

import { test } from "node:test";
import assert from "node:assert/strict";

import { addonCore, announcement, nodeAt } from "../src/index.ts";
import { blankList, caretData } from "./toy.mjs";

const at = (start, end, path = "main.fol") => ({ path, start, end });

test("the caret's node is the tightest that holds it, on its own page first", () => {
  const pages = [
    [
      { role: "heading", level: 1, text: "Forces", place: at(0, 8) },
      { role: "listitem", level: 1, text: "Weight", place: at(10, 40) },
      { role: "formula", level: null, text: "W = m g", place: at(20, 27) },
    ],
    null,
    [{ role: "paragraph", level: null, text: "carried on", place: at(10, 40) }],
  ];
  assert.equal(nodeAt(pages, 0, "main.fol", 3).node.text, "Forces");
  assert.equal(nodeAt(pages, 0, "main.fol", 22).node.role, "formula");
  assert.equal(nodeAt(pages, 0, "main.fol", 30).node.role, "listitem");
  // A block broken across pages: the caret's page wins.
  assert.deepEqual({ ...nodeAt(pages, 2, "main.fol", 30), node: undefined }, { page: 2, index: 0, node: undefined });
  assert.equal(nodeAt(pages, 0, "other.fol", 3), null);
  assert.equal(nodeAt(pages, 0, "main.fol", 9), null);
});

test("a node is announced by its role, level and text", () => {
  assert.equal(announcement({ role: "heading", level: 2, text: "Momentum", place: null }), "Heading level 2: Momentum");
  assert.equal(announcement({ role: "listitem", level: 1, text: "Use black ink", place: null }), "List item: Use black ink");
  assert.equal(announcement({ role: "paragraph", level: null, text: "The weight", place: null }), "The weight");
  assert.equal(announcement({ role: "figure", level: null, text: "A sledge", place: null }), "Figure: A sledge");
});

test("the addon's core reads each page's mirror, as JSON or as its object", () => {
  const nodes = [{ role: "title", level: null, text: "Paper 1", place: null }];
  const project = {
    pages: () => ({
      lists: [blankList(), blankList()],
      caret: caretData(new Map()),
      glyphs: () => null,
      mirror: (page) => page === 0 ? JSON.stringify(nodes) : null,
    }),
  };
  const layout = addonCore(project, {}, {}).layout();
  assert.deepEqual(layout.mirror, [nodes, null]);
  // An addon before API 0.2.19 has none.
  const older = { pages: () => ({ lists: [blankList()], caret: caretData(new Map()), glyphs: () => null }) };
  assert.equal(addonCore(older, {}, {}).layout().mirror, undefined);
});
