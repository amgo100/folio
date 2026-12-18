// Span maps and hit-testing in @folio/viewer, on lists written here as
// `folio_render::wire` writes them. `npm run check` runs it after `tsc`;
// `the_viewer_hit_tests_as_the_core_does` in folio-preview's tests checks
// the same functions against the core on the corpus's pages.
import { test } from "node:test";
import assert from "node:assert/strict";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const dist = process.env.FOLIO_VIEWER_DIST ?? join(import.meta.dirname, "../dist");
const load = (name) => import(pathToFileURL(join(dist, `${name}.js`)).href);
const { decode, spanMap, withSpans, DecodeError } = await load("wire");
const { hitTest, sourceAt, areasOf } = await load("hit");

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
  int(v) { const n = BigInt(v); this.uint(n >= 0n ? n * 2n : -n * 2n - 1n); }
  f32(v) {
    const b = new Uint8Array(4);
    new DataView(b.buffer).setFloat32(0, v, true);
    this.bytes.push(...b);
  }
  span([source, instance]) { this.uint(source); this.uint(instance); }
  rect(x, y, w, h) { this.f32(x); this.f32(y); this.f32(w); this.f32(h); }
  paint() { this.u8(0); this.u8(0); this.u8(0); this.u8(0); this.u8(255); }
  item(tag, body) { this.uint(tag); this.uint(body.bytes.length); this.bytes.push(...body.bytes); }
  // A glyph source as a difference from the previous glyph's.
  glyphSource([source, start, end], prev) {
    if (BigInt(source) !== prev.source) prev.end = 0;
    this.int(BigInt.asIntN(64, BigInt(source) - prev.source));
    this.int(start - prev.end);
    this.int(end - start);
    prev.source = BigInt(source);
    prev.end = end;
  }
  done() { return Uint8Array.from(this.bytes); }
}

const header = (w, kind) => { w.u8(0x46); w.u8(0x44); w.u8(0x4c); w.u8(3); w.u8(kind); };
const BIG = (1n << 60n) + 12345n;

// A page with a box, a run of three glyphs ("ffi" a ligature, then "x"),
// a stroked path and an image over it.
function page() {
  const w = new Writer();
  header(w, 0);
  w.f32(200); w.f32(100);
  w.span([1, 0]);
  w.uint(4);
  const box = new Writer();
  box.span([7, 3]); box.rect(0, 0, 200, 100);
  w.item(3, box);
  const run = new Writer();
  run.span([BIG, 9]);
  run.f32(10); run.f32(50); // origin
  run.uint(2); run.f32(10); run.paint();
  const text = new TextEncoder().encode("ffix");
  run.uint(text.length); run.bytes.push(...text);
  run.uint(3);
  const prev = { source: BIG, end: 0 };
  let textEnd = 0;
  for (const [id, advance, dx, t, src] of [
    [5, 8, 0, [0, 3], [BIG, 4, 7]],
    [6, 5, 1.5, [3, 4], [BIG, 7, 8]],
    [7, 5, 0, [4, 4], [BIG + 1n, 0, 1]],
  ]) {
    run.uint(id); run.f32(advance);
    run.u8(dx ? 1 : 0);
    if (dx) run.f32(dx);
    run.int(t[0] - textEnd); run.int(t[1] - t[0]); textEnd = t[1];
    run.glyphSource(src, prev);
  }
  w.item(0, run);
  const path = new Writer();
  path.span([0, 0]); // Detached: a rule drawn by a template.
  path.uint(2); path.u8(0); path.f32(100); path.f32(20); path.u8(1); path.f32(150); path.f32(20);
  path.u8(0); path.u8(0); path.u8(1); path.paint(); path.f32(2); path.u8(0); path.u8(0); path.f32(4); path.u8(0);
  w.item(1, path);
  const image = new Writer();
  image.span([11, 0]); image.rect(160, 60, 30, 30); image.u8(1); image.uint(0);
  w.item(4, image);
  return w.done();
}

test("a list's span map is read from its bytes", () => {
  const { list } = decode(page());
  assert.equal(list.items[0].kind, "box");
  assert.deepEqual(list.items[0].rect, { x: 0, y: 0, width: 200, height: 100 });
  const spans = spanMap(list);
  assert.deepEqual(spans.span, { source: 1n, instance: 0n });
  assert.equal(spans.items.length, 4);
  assert.deepEqual(spans.items[1].span, { source: BIG, instance: 9n });
  assert.equal(spans.items[1].text, "ffix");
  assert.deepEqual(spans.items[1].glyphs, [
    { source: BIG, bytes: [4, 7], text: [0, 3] },
    { source: BIG, bytes: [7, 8], text: [3, 4] },
    { source: BIG + 1n, bytes: [0, 1], text: [4, 4] },
  ]);
  assert.equal(spanMap(list), spans, "read once");
});

test("hits are topmost first, with the core's glyph boxes", () => {
  const { list } = decode(page());
  // The second glyph: pen 18, 5 wide, 10 above the baseline to 2.5 below.
  assert.deepEqual(hitTest(list, 20, 45), [{ item: 1, glyph: 1 }, { item: 0, glyph: null }]);
  assert.deepEqual(hitTest(list, 20, 52.5), [{ item: 1, glyph: 1 }, { item: 0, glyph: null }]);
  assert.deepEqual(hitTest(list, 20, 52.6), [{ item: 0, glyph: null }]);
  // The stroke reaches half its width, times the miter limit, past the path.
  assert.deepEqual(hitTest(list, 98, 16), [{ item: 2, glyph: null }, { item: 0, glyph: null }]);
  assert.deepEqual(hitTest(list, 95, 20), [{ item: 0, glyph: null }]);
  assert.deepEqual(hitTest(list, 170, 70), [{ item: 3, glyph: null }, { item: 0, glyph: null }]);
  assert.deepEqual(hitTest(list, 201, 50), []);
  assert.deepEqual(hitTest(list, NaN, 50), []);
});

test("the source at a point skips items of no node", () => {
  const { list } = decode(page());
  const hit = sourceAt(list, 12, 50);
  assert.equal(hit.source, BIG);
  assert.deepEqual(hit.glyphSpan, { source: BIG, bytes: [4, 7], text: [0, 3] });
  assert.equal(sourceAt(list, 25, 50).source, BIG + 1n);
  // The rule is detached: the box under it answers.
  const under = sourceAt(list, 120, 20);
  assert.deepEqual([under.item, under.source, under.span.instance], [0, 7n, 3n]);
  assert.equal(sourceAt(list, 300, 300), null);
});

test("the areas that show a node", () => {
  const { list } = decode(page());
  assert.deepEqual(areasOf(list, BIG).map((r) => r.x), [10, 18]);
  assert.deepEqual(areasOf(list, BIG, [7, 8]).map((r) => r.x), [18]);
  assert.deepEqual(areasOf(list, 11n), [{ x: 160, y: 60, width: 30, height: 30 }]);
});

test("a span map sent alone replaces the list's", () => {
  const { list } = decode(page());
  const w = new Writer();
  header(w, 1);
  w.span([2, 0]);
  w.uint(4);
  w.span([8, 3]); w.uint(0);
  w.span([BIG + 5n, 9]); w.uint(3);
  const prev = { source: BIG + 5n, end: 0 };
  for (const g of [[BIG + 5n, 0, 3], [BIG + 5n, 3, 4], [3n, 2, 3]]) w.glyphSource(g, prev);
  w.span([0, 0]); w.uint(0);
  w.span([12, 0]); w.uint(0);
  const message = decode(w.done());
  assert.equal(message.kind, "spans");
  withSpans(list, message.spans);
  const spans = spanMap(list);
  assert.equal(spans.items[0].span.source, 8n);
  assert.equal(spans.items[1].text, "ffix", "the run's text is kept");
  assert.deepEqual(spans.items[1].glyphs[2], { source: 3n, bytes: [2, 3], text: [4, 4] });
  assert.equal(sourceAt(list, 12, 50).source, BIG + 5n);
  // A map of another shape is refused.
  const short = { span: message.spans.span, items: message.spans.items.slice(1) };
  assert.throws(() => withSpans(list, short), DecodeError);
});
