// Display lists of the tests' slides, in the wire format.

// A display list of a 100 × 50 point slide with a red rectangle over its
// left half, or its right half, or of another colour, as `folio_render::wire`
// writes it; over it, with `picture`, a PNG over the whole slide, named by
// its content hash (16 hexadecimal digits) without its file.
export function slideList(x0 = 0, [red, green, blue] = [255, 0, 0], picture = null) {
  const b = [];
  const u8 = (v) => b.push(v);
  const f32 = (v) => {
    const x = new Uint8Array(4);
    new DataView(x.buffer).setFloat32(0, v, true);
    b.push(...x);
  };
  const body = [];
  const bu8 = (v) => body.push(v);
  const bf32 = (v) => {
    const x = new Uint8Array(4);
    new DataView(x.buffer).setFloat32(0, v, true);
    body.push(...x);
  };
  bu8(0); bu8(0); // Its span.
  bu8(5); // Five segments: a closed rectangle.
  for (const [seg, x, y] of [[0, x0, 0], [1, x0 + 50, 0], [1, x0 + 50, 50], [1, x0, 50]]) { bu8(seg); bf32(x); bf32(y); }
  bu8(3);
  bu8(1); bu8(0); bu8(red); bu8(green); bu8(blue); bu8(255); // Its fill.
  bu8(0); bu8(0); // Non-zero; no stroke.
  for (const v of [0x46, 0x44, 0x4c, 3, 0]) u8(v);
  f32(100); f32(50);
  u8(0); u8(0); // The list's span.
  u8(picture ? 2 : 1); // Its items: a path, and the picture.
  u8(1); u8(body.length);
  b.push(...body);
  if (picture) {
    u8(4); u8(2 + 16 + 1 + 1 + 8 + 1 + 1); // An image and its body's length.
    u8(0); u8(0); // Its span.
    for (const v of [0, 0, 100, 50]) f32(v);
    u8(1); u8(0); // A PNG of no bytes.
    for (let i = 14; i >= 0; i -= 2) u8(parseInt(picture.slice(i, i + 2), 16));
    u8(1); u8(1); // Left out; turned as stored.
  }
  return b;
}
