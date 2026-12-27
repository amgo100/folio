// Pictures a list names without their files (#2121): their ids, and the
// files a decoded list gets from those a window was sent.
import { test } from "node:test";
import assert from "node:assert/strict";

import { decode, DecodeError, picturesNamed } from "../dist/wire.js";
import { slideList } from "../../present/test/lists.mjs";

const key = "0123456789abcdef";
const named = Uint8Array.from(slideList(0, undefined, key));

test("a list tells the pictures it names", () => {
  assert.deepEqual(picturesNamed(named), [`${key}/1`]);
  assert.deepEqual(picturesNamed(Uint8Array.from(slideList())), []);
  assert.deepEqual(picturesNamed(new Uint8Array([1, 2])), [], "bytes that are no list name none");
  assert.throws(() => picturesNamed(named.subarray(0, named.length - 1)), DecodeError);
});

test("a decoded list has the files it is given", () => {
  const file = new Uint8Array([1, 2, 3]);
  const picture = (pictures) => decode(named, pictures).list.items[1];
  const { bytes, known } = picture(new Map([[`${key}/1`, file]]));
  assert.equal(bytes, file);
  assert.equal(known, false);
  // Without the file it stays to be found by its key.
  assert.deepEqual([picture(new Map()).known, picture().key], [true, key]);
});
