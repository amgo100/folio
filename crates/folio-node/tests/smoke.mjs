// The Node smoke test of folio-node (#1378): loads the addon, opens a
// project from memory, compiles every build and steps through its deck.
//
//     node tests/smoke.mjs <path to folio.node> <project directory>
//
// `cargo test -p folio-node` runs it where `node` is on the path.

import { createRequire } from "node:module";
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative, sep } from "node:path";
import assert from "node:assert/strict";

const [addonPath, root] = process.argv.slice(2);
const require = createRequire(import.meta.url);
const { Project } = require(addonPath);

function files(dir) {
  return readdirSync(dir)
    .sort()
    .flatMap((name) => {
      const path = join(dir, name);
      return statSync(path).isDirectory() ? files(path) : [path];
    });
}

const all = files(root).map((path) => [relative(root, path).split(sep).join("/"), path]);
const text = (name) => {
  const found = all.find(([p]) => p === name);
  return found ? readFileSync(found[1], "utf8") : null;
};

const project = new Project(text("folio.toml"), text("folio.lock"));
assert.equal(typeof project.compilerVersion, "string");
for (const [path, disk] of all) {
  if (path === "folio.toml" || path === "folio.lock") continue;
  if (path.endsWith(".fol") || path.endsWith(".fsty")) {
    project.setSource(path, readFileSync(disk, "utf8"));
  } else {
    project.setFile(path, readFileSync(disk));
  }
}

const builds = project.builds();
assert.ok(builds.length > 0);
const built = project.compileAll();
assert.equal(built.length, builds.length);
for (const b of built) {
  assert.equal(b.hasErrors, false, `${b.variant} ${b.target}: ${b.diagnostics}`);
  assert.ok(Buffer.isBuffer(b.output), `${b.variant} ${b.target} has output`);
  assert.ok(Array.isArray(JSON.parse(b.diagnostics)));
}
assert.throws(() => project.compile("epub", "slides"));

const deck = project.deck("slides");
assert.ok(deck);
const outline = deck.outline();
assert.equal(outline.slides.length, deck.slideCount);
let steps = 0;
outline.slides.forEach((slide, i) => {
  for (let step = 1; step <= slide.steps; step++) {
    const { width, height, lists } = deck.step(i, step);
    assert.ok(width > 0 && height > 0 && lists.length > 0);
    assert.ok(lists.every((l) => Buffer.isBuffer(l) && l.length > 0));
    steps++;
  }
});
let walked = 1;
while (deck.forward()) walked++;
assert.equal(walked, steps);

const png = deck.thumbnail(0, 1, 240);
assert.deepEqual([...png.subarray(0, 4)], [0x89, 0x50, 0x4e, 0x47]);
assert.ok(deck.font(0).data.length > 0);

deck.goTo(0, 1);
deck.advanceTo(2_000_000);
const views = deck.views();
assert.equal(views.slide, 0);
assert.equal(views.now, 2_000_000);
deck.pointer("click", 10, 10);
deck.key("Enter");
deck.tab();
deck.blur();

// An edit while the deck is open: the deck goes stale and lets go of the
// project, and a new deck opens.
project.setSource("main.fol", text("main.fol") + "\n// An edit.\n");
assert.equal(deck.isStale, true);
assert.throws(() => deck.outline());
assert.equal(project.deck("slides").isStale, false);

console.log(`ok: ${built.length} builds, ${deck.slideCount} slides, ${steps} steps`);
