// The controller on the real addon (#1381's exit check): the acceptance
// lesson opened from memory, an audience and a presenter window on
// MessagePorts, and a slider dragged in either, driven by host-reported
// events alone; both windows stay in step.
//
//     node test/addon.mjs <path to folio.node> <lesson directory>
//
// `cargo test -p folio-node --test it present::` runs it where `node` is on
// the path.

import { MessageChannel, settle } from "./channel.mjs";
import { openSession } from "./lesson.mjs";
import assert from "node:assert/strict";

import { PresentWindow, SessionController } from "../src/index.ts";

const { core, project, text } = openSession(...process.argv.slice(2));
assert.equal(core.checkLeaks().hasErrors, false);
const controller = new SessionController(core);
const a = new MessageChannel();
const p = new MessageChannel();
controller.attachAudience(a.port1);
controller.attachPresenter(p.port1);
const audience = new PresentWindow(a.port2);
const presenter = new PresentWindow(p.port2);
const audienceText = [];
a.port2.on("message", (m) => audienceText.push(JSON.stringify(m, (k, v) => (v instanceof Uint8Array ? undefined : v))));
await settle();

// Find a slide with a slider from the presenter's state.
const outline = core.outline();
let slider = null;
for (let slide = 0; slide < core.slideCount && !slider; slide++) {
  presenter.send({ type: "goTo", slide, step: outline.slides[slide].steps });
  await settle();
  // A slider: it publishes a value and is wider than it is tall.
  slider = presenter.state.state.elements.find((e) => "value" in e.values && e.rect[2] > e.rect[3]);
}
assert.ok(slider, "a slide with a slider");
const { width, height } = presenter.step;
const before = slider.values.value;

// The audience screen draws the slide 3× its points; the presenter's
// thumbnail at half size, offset in its window.
const big = { x: 0, y: 0, width: width * 3, height: height * 3 };
const small = { x: 40, y: 20, width: width / 2, height: height / 2 };
const at = (vp, fx, fy) => [vp.x + fx * vp.width, vp.y + fy * vp.height];
const [sx, sy, sw, sh] = slider.rect;
const mid = (sy + sh / 2) / height;

function value(w) {
  return w.state.state.elements.find((e) => e.id === slider.id).values.value;
}

// Drag on the audience screen to the slider's left end.
audience.pointer("down", ...at(big, (sx + sw / 2) / width, mid), big);
audience.pointer("move", ...at(big, sx / width, mid), big);
audience.pointer("up", ...at(big, sx / width, mid), big);
await settle();
const left = value(presenter);
assert.notEqual(left, before, "the audience drag moved the slider");
assert.equal(value(audience), left);
assert.equal(audience.state.seq, presenter.state.seq);

// Drag in the presenter's thumbnail to the right end.
presenter.pointer("down", ...at(small, (sx + 1) / width, mid), small);
presenter.pointer("move", ...at(small, (sx + sw) / width, mid), small);
presenter.pointer("up", ...at(small, (sx + sw) / width, mid), small);
await settle();
const right = value(audience);
assert.ok(right > left, `the presenter drag moved it on: ${left} -> ${right}`);
assert.equal(value(presenter), right);
assert.equal(audience.state.seq, presenter.state.seq);

// Let go past the slider's end, where a browser sends the click of a
// captured drag: the slider keeps the focus and takes the arrow keys (#2120).
const focused = (w) => w.state.state.elements.find((e) => e.id === slider.id).focused;
audience.send({ type: "blur" });
await settle();
assert.equal(focused(audience), false);
const past = at(big, (sx + sw + 5) / width, mid);
audience.pointer("down", ...at(big, (sx + sw / 2) / width, mid), big);
audience.pointer("move", ...past, big);
audience.pointer("up", ...past, big);
audience.pointer("click", ...past, big);
await settle();
assert.equal(focused(audience), true, "the slider dragged has the focus");
assert.equal(value(audience), right);
audience.send({ type: "key", key: "ArrowLeft" });
await settle();
assert.ok(value(audience) < right, "the arrow key moves the slider");
// A click beside every element takes the focus away.
const beside = at(big, 1 / width, 1 / height);
for (const kind of ["down", "up", "click"]) audience.pointer(kind, ...beside, big);
await settle();
assert.equal(focused(audience), false);

// The audience heard nothing only the presenter sees: no speaker notes.
const notes = outline.slides.flatMap((s) => s.notes).filter((n) => n.length > 12);
assert.ok(notes.length > 0);
for (const note of notes) {
  assert.ok(!audienceText.some((m) => m.includes(note)), `the audience got a speaker note: ${note}`);
}

// Paint times reach the budget.
audience.painted(50_000);
await settle();
controller.command({ type: "next" });
await settle();
assert.ok(presenter.state.state.missed_count >= 1);

// A label moves every window to its slide (#1383).
presenter.send({ type: "goToLabel", label: "fig:forces" });
await settle();
const labelled = audience.state.state.place;
assert.equal(outline.slides[labelled.slide].title, "The forces on the ball");
assert.deepEqual(presenter.state.state.place, labelled);

// The host edits the lesson while it presents and opens the deck again:
// the session stays on its slide, now one place on.
const main = text("main.fol").replace("// The title slide.", "#slide[\n  == Before we start\n]\n\n// The title slide.");
project.setSource("main.fol", main);
assert.equal(core.isStale, true);
core.reopen(project);
controller.reopened();
await settle();
assert.equal(core.isStale, false);
assert.equal(audience.state.state.place.slide, labelled.slide + 1);
assert.equal(presenter.state.state.place.slide, labelled.slide + 1);
controller.close();
console.log(`ok: slider ${before} -> ${left} -> ${right}`);
