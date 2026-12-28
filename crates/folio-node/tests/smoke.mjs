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
// Every page of every step: the lesson's slide 16 is longer than its page.
let places = 0;
outline.slides.forEach((slide, i) => {
  for (let step = 1; step <= slide.steps; step++) {
    const { width, height, lists } = deck.step(i, step);
    assert.ok(width > 0 && height > 0 && lists.length > 0);
    assert.ok(lists.every((l) => Buffer.isBuffer(l) && l.length > 0));
    places += lists.length;
  }
});
let walked = 1;
while (deck.forward()) walked++;
assert.equal(walked, places);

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

// Off the JavaScript thread: promises of the same answers, which an abort
// or an edit of the project rejects as cancelled.
const handout = await project.compileAsync("pdf", "handout");
assert.equal(handout.output.subarray(0, 4).toString(), "%PDF");
const offThread = await project.compileAllAsync();
assert.equal(offThread.length, builds.length);
for (const b of offThread) {
  assert.equal(b.hasErrors, false, `${b.variant} ${b.target}: ${b.diagnostics}`);
  if (b.target === "docx" || b.target === "pptx") {
    assert.ok(Array.isArray(JSON.parse(b.report).items), `${b.target} report`);
  } else {
    assert.ok(b.report == null, `${b.target} has no report`);
  }
}
const cancelled = (error) =>
  error.code === "Cancelled" && /cancelled/.test(error.message);
const early = new AbortController();
early.abort();
await assert.rejects(project.compileAsync("pdf", "slides", null, early.signal), cancelled);
project.setSource("main.fol", text("main.fol") + "\n// Another edit.\n");
const controller = new AbortController();
const aborted = project.compileAllAsync(controller.signal);
controller.abort();
await assert.rejects(aborted, cancelled);
const making = project.deckAsync("slides");
project.setSource("main.fol", text("main.fol") + "\n// A third edit.\n");
await assert.rejects(making, cancelled);

// A deck made off the thread lays its slides out on demand, and paints
// its animations and live regions.
const live = await project.deckAsync("slides");
assert.equal(live.isStale, false);
assert.equal(live.isLaidOut(0), true);
let animated = -1;
for (let i = 0; i < live.slideCount && animated < 0; i++) {
  live.goTo(i, 1);
  if (live.animations().length > 0) animated = i;
}
assert.ok(animated >= 0, "the lesson animates");
const [flight] = live.animations();
live.advanceTo(3_000_000);
assert.ok(Buffer.isBuffer(live.painted()));
const frames = live.animationFrames(flight.id, [flight.from, flight.to]);
assert.equal(frames.length, 2);
assert.ok(frames.every((f) => Buffer.isBuffer(f) && f.length > 0));
const glyphs = live.glyphs(0, 24, ["3.0", "4.1", "5"]);
assert.equal(glyphs.readUInt32LE(0), 3);
assert.equal(live.glyphs(9999, 24, ["3.0"]), null);
assert.throws(() => live.glyphs(0, 24, ["3.9"]));
const manifest = project.deckManifest("pdf", "slides");
assert.equal(manifest.slides.length, live.slideCount);

console.log(`ok: ${built.length} builds, ${deck.slideCount} slides, ${places} pages`);
