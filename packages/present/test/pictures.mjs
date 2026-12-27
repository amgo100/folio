// A large picture beside a slider on the real addon (#2121): each window is
// sent the picture's file once, whatever is painted over it, a tick that
// changes nothing sends no state, and a window that joins later gets the
// pictures it needs.
//
//     node test/pictures.mjs <path to folio.node>
//
// `cargo test -p folio-node --test it present::` runs it where `node` is on
// the path. It prints the bytes sent.

import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { createRequire } from "node:module";
import { crc32, deflateSync } from "node:zlib";

import { decode } from "@folio/viewer";

import { PresentWindow, SessionController } from "../src/index.ts";

/** A PNG of noise, which does not compress, `size` pixels square: the same each time. */
function noise(size, seed) {
  const rows = [];
  for (let y = 0; y < size; y++) {
    const row = [Buffer.from([0])];
    for (let i = 0; i < size * 3; i += 64) row.push(createHash("sha512").update(`${seed} ${y} ${i}`).digest());
    rows.push(Buffer.concat(row).subarray(0, 1 + size * 3));
  }
  const chunk = (type, data) => {
    const body = Buffer.concat([Buffer.from(type, "latin1"), data]);
    const [length, crc] = [Buffer.alloc(4), Buffer.alloc(4)];
    length.writeUInt32BE(data.length);
    crc.writeUInt32BE(crc32(body));
    return Buffer.concat([length, body, crc]);
  };
  const header = Buffer.alloc(13);
  header.writeUInt32BE(size, 0);
  header.writeUInt32BE(size, 4);
  header.set([8, 2, 0, 0, 0], 8);
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", header), chunk("IDAT", deflateSync(Buffer.concat(rows), { level: 1 })), chunk("IEND", Buffer.alloc(0)),
  ]);
}

const { Project, PresentSession, version } = createRequire(import.meta.url)(process.argv[2]);
const project = new Project(`[project]
entry = "main.fol"
edition = "2027"
compiler = "${version().compiler}"
lang = "en-GB"

[components]
inputs = {}

[variants.slides]
targets = ["live"]
`, null);
project.setSource("main.fol", `#slide[
  == A slider
  #image("a.png", width: 4cm, alt: "Noise")
  #slider("m", label: [Mass], min: 0, max: 1, step: 0.05, value: 0.5)
  #live(reserve: (100%, 2cm), samples: ((m: 0.2), (m: 0.8)), m => [Mass #m])
  #pause
  More
]

#slide[
  == Another
  #image("b.png", width: 4cm, alt: "More noise")
]
`);
const a = noise(840, "a");
const b = noise(60, "b");
assert.ok(a.length > 2_000_000);
project.setFile("a.png", a);
project.setFile("b.png", b);
const core = new PresentSession(project, "slides");
const controller = new SessionController(core);

/** A window on a port that delivers at once and keeps what it was sent. */
function open(attach) {
  const ends = [[], []];
  const sent = [];
  const end = (mine, other) => ({
    postMessage: (message) => {
      if (mine === 0) sent.push(message);
      for (const listener of ends[other]) listener({ data: message });
    },
    addEventListener: (_type, listener) => ends[mine].push(listener),
  });
  const window = new PresentWindow(end(1, 0));
  attach.call(controller, end(0, 1));
  return { window, sent };
}

/** The bytes of a message: its lists and files. */
function bytes(value) {
  if (value instanceof Uint8Array) return value.length;
  if (value === null || typeof value !== "object") return 0;
  return Object.values(value).reduce((sum, v) => sum + bytes(v), 0);
}
const take = (w) => w.sent.splice(0).reduce((sum, message) => sum + bytes(message), 0);

/** The pictures of a list as a window decodes it. */
function pictures(w, list) {
  const { items } = decode(list, w.window.pictures).list;
  return items.filter((item) => item.kind === "image");
}

const audience = open(controller.attachAudience);
const presenter = open(controller.attachPresenter);
for (const w of [audience, presenter]) {
  const first = take(w);
  assert.ok(first > a.length && first < a.length + 60_000, `the first state has the picture once: ${first} bytes`);
  const [picture] = pictures(w, w.window.step.lists[0]);
  assert.ok(!picture.known && Buffer.compare(picture.bytes, a) === 0);
}

// The slider is dragged: the slide is painted again, its picture named.
const [x, y, width, height] = audience.window.state.state.elements[0].rect;
const slide = { x: 0, y: 0, width: audience.window.step.width, height: audience.window.step.height };
const point = (kind, at) => audience.window.pointer(kind, x + width * at, y + height / 2, slide);
const before = audience.window.state.state.elements[0].values.value;
point("down", 0.5);
let dragged = 0;
let states = 0;
for (let i = 1; i <= 20; i++) {
  point("move", 0.5 + i / 50);
  controller.tick(i * 16_667);
  states += audience.sent.length;
  dragged += take(audience) + take(presenter);
}
point("up", 0.9);
assert.notEqual(audience.window.state.state.elements[0].values.value, before);
const painted = audience.window.paintedList;
assert.ok(painted && painted.length < 60_000, "the painted slide names its picture");
assert.equal(Buffer.compare(pictures(audience, painted)[0].bytes, a), 0);
assert.ok(dragged < a.length / 2, `a drag sends no picture: ${dragged} bytes`);

// Ticks that change nothing.
controller.tick(1_000_000);
take(audience);
take(presenter);
for (let i = 1; i <= 60; i++) controller.tick(1_000_000 + i * 16_667);
assert.equal(audience.sent.length + presenter.sent.length, 0, "ticks that change nothing send nothing");

// The next step has the same picture, the slide after it another, which a
// presenter is sent with the step before.
controller.command({ type: "next" });
assert.ok(take(audience) < 60_000);
assert.ok(presenter.window.pictures.size === 2 && audience.window.pictures.size === 1);
controller.command({ type: "next" });
assert.ok(audience.window.pictures.size === 2);
assert.equal(Buffer.compare(pictures(audience, audience.window.step.lists[0])[0].bytes, b), 0);

// Back on the first slide, one that joins gets its picture.
controller.command({ type: "goTo", slide: 0, step: 1 });
const late = open(controller.attachAudience);
assert.ok(take(late) > a.length);
for (const list of [late.window.step.lists[0], late.window.paintedList]) {
  assert.equal(Buffer.compare(pictures(late, list)[0].bytes, a), 0);
}

// Without `named`, lists are whole, as before.
assert.ok(core.painted().length > a.length && core.step(0, 1).lists[0].length > a.length);
assert.equal(core.picture("0000000000000000/1"), null);
console.log(`picture ${a.length} bytes; ${states} states of a drag sent two windows ${dragged} bytes, 60 idle ticks none`);
