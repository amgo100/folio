// Editors' overlays in @folio/viewer (#144): decoded as
// `folio_render::wire::encode_overlay` writes them, and drawn. `npm run
// check` runs it after `tsc`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const dist = process.env.FOLIO_VIEWER_DIST ?? join(import.meta.dirname, "../dist");
const load = (name) => import(pathToFileURL(join(dist, `${name}.js`)).href);
const { decode, DecodeError } = await load("wire");
const { drawOverlay, ACCENT, COMMENT, COMMENT_CHOSEN } = await load("overlay");

// A writer of the wire format, as `folio_render::wire::Writer`.
class Writer {
  bytes = [];
  u8(v) { this.bytes.push(v); }
  uint(v) {
    let n = BigInt(v);
    do {
      let byte = Number(n & 0x7fn);
      n >>= 7n;
      if (n) byte |= 0x80;
      this.u8(byte);
    } while (n);
  }
  f32(v) {
    const b = new Uint8Array(4);
    new DataView(b.buffer).setFloat32(0, v, true);
    this.bytes.push(...b);
  }
  span([source, instance]) { this.uint(source); this.uint(instance); }
  rect(x, y, w, h) { this.f32(x); this.f32(y); this.f32(w); this.f32(h); }
  text(s) { const b = new TextEncoder().encode(s); this.uint(b.length); this.bytes.push(...b); }
  mark(tag, body) { this.uint(tag); this.uint(body.bytes.length); this.bytes.push(...body.bytes); }
  done() { return Uint8Array.from(this.bytes); }
}

const BIG = (1n << 60n) + 7n;

function overlay(version = 3, extra = null) {
  const w = new Writer();
  w.u8(0x46); w.u8(0x44); w.u8(0x4c); w.u8(version); w.u8(2);
  const marks = [];
  const caret = new Writer(); caret.f32(10); caret.f32(20); caret.f32(12); marks.push([0, caret]);
  const sel = new Writer(); sel.rect(5, 20, 30, 12); marks.push([1, sel]);
  const handle = new Writer();
  handle.u8(0); handle.rect(4, 18, 100, 40); handle.span([BIG, 3]); handle.text("exam.question");
  marks.push([2, handle]);
  const snap = new Writer();
  snap.u8(3); snap.rect(4, 60, 100, 0); snap.span([9, 0]); snap.text("paragraph");
  marks.push([2, snap]);
  const over = new Writer(); over.rect(4, 18, 100, 40); over.span([BIG, 3]); marks.push([3, over]);
  const diag = new Writer(); diag.rect(5, 20, 30, 12); diag.u8(1);
  // Bytes a later version appends are skipped.
  diag.u8(99);
  marks.push([4, diag]);
  if (extra) marks.push(extra);
  w.uint(marks.length);
  for (const [tag, body] of marks) w.mark(tag, body);
  return w.done();
}

test("an overlay decodes as the core writes it", () => {
  const later = new Writer(); later.f32(1);
  const message = decode(overlay(3, [17, later]));
  assert.equal(message.kind, "overlay");
  const [caret, sel, handle, snap, over, diag, unknown] = message.overlay.marks;
  assert.deepEqual(caret, { kind: "caret", x: 10, y: 20, height: 12 });
  assert.deepEqual(sel, { kind: "selection", rect: { x: 5, y: 20, width: 30, height: 12 } });
  assert.deepEqual(handle, {
    kind: "handle", handle: "block", rect: { x: 4, y: 18, width: 100, height: 40 },
    span: { source: BIG, instance: 3n }, element: "exam.question",
  });
  assert.equal(snap.handle, "snap");
  assert.equal(snap.element, "paragraph");
  assert.deepEqual(over.span, { source: BIG, instance: 3n });
  assert.deepEqual(diag, { kind: "diagnostic", rect: { x: 5, y: 20, width: 30, height: 12 }, severity: "warning" });
  assert.deepEqual(unknown, { kind: "unknown" });
});

test("a misspelled word's squiggle decodes and draws in its colour", () => {
  const body = new Writer(); body.rect(5, 20, 30, 12);
  const message = decode(overlay(3, [5, body]));
  const mark = message.overlay.marks.at(-1);
  assert.deepEqual(mark, { kind: "misspelling", rect: { x: 5, y: 20, width: 30, height: 12 } });
  const calls = [];
  const ctx = new Proxy({}, {
    get(target, name) {
      if (name in target) return target[name];
      return (...args) => calls.push([name, ...args]);
    },
    set(target, name, value) { target[name] = value; calls.push([`=${String(name)}`, value]); return true; },
  });
  drawOverlay(ctx, { marks: [mark] }, 1);
  assert.ok(calls.some(([name, value]) => name === "=strokeStyle" && /224,\s*48,\s*96|e03060/i.test(String(value))), JSON.stringify(calls));
  assert.ok(calls.some(([name]) => name === "stroke"));
});

test("an overlay claiming version 2 and damaged overlays are refused", () => {
  assert.throws(() => decode(overlay(2)), DecodeError);
  const bytes = overlay();
  for (let cut = 6; cut < bytes.length; cut += 3) {
    assert.throws(() => decode(bytes.subarray(0, cut)), DecodeError);
  }
});

test("an overlay draws its marks and labels on a context", () => {
  const calls = [];
  const ctx = new Proxy({}, {
    get(target, name) {
      if (name in target) return target[name];
      if (name === "measureText") return (s) => ({ width: s.length * 5 });
      return (...args) => calls.push([name, ...args]);
    },
    set(target, name, value) { target[name] = value; calls.push([`=${String(name)}`, value]); return true; },
  });
  drawOverlay(ctx, decode(overlay()).overlay, 2);
  const names = calls.map((c) => c[0]);
  // The caret, the selection, the block's grip and the snap line are
  // filled; the block is outlined; the diagnostic is a stroked line.
  assert.ok(names.filter((n) => n === "fillRect").length >= 5, names.join());
  assert.ok(names.includes("strokeRect"));
  assert.ok(names.includes("stroke"));
  // The block handle's name, in a tab of the accent colour.
  assert.ok(calls.some((c) => c[0] === "fillText" && c[1] === "exam.question"));
  assert.ok(calls.some((c) => c[0] === "=fillStyle" && c[1] === `rgba(${ACCENT.r},${ACCENT.g},${ACCENT.b},1)`));
  assert.ok(!calls.some((c) => c[0] === "fillText" && c[1] === "paragraph"));
});

test("a comment's highlight fills its text, or a bar beside an element's box", () => {
  const calls = [];
  const ctx = new Proxy({}, {
    get(target, name) {
      if (name in target) return target[name];
      return (...args) => calls.push([name, ...args]);
    },
    set(target, name, value) { target[name] = value; calls.push([`=${String(name)}`, value]); return true; },
  });
  const rgba = (p) => `rgba(${p.r},${p.g},${p.b},${p.a / 255})`;
  drawOverlay(ctx, { marks: [
    { kind: "comment", rect: { x: 10, y: 20, width: 30, height: 12 }, chosen: false, glyphs: true },
    { kind: "comment", rect: { x: 10, y: 40, width: 200, height: 50 }, chosen: true, glyphs: false },
  ] }, 1);
  const fills = calls.filter((c) => c[0] === "fillRect");
  assert.deepEqual(fills[0], ["fillRect", 10, 20, 30, 12]);
  // The box's bar stands left of it, as tall as it.
  assert.equal(fills[1][3], 3);
  assert.equal(fills[1][4], 50);
  assert.ok(fills[1][1] < 10);
  const styles = calls.filter((c) => c[0] === "=fillStyle").map((c) => c[1]);
  assert.notEqual(rgba(COMMENT), rgba(COMMENT_CHOSEN));
  assert.equal(styles.length, 2);
  assert.notEqual(styles[0], styles[1]);
});
