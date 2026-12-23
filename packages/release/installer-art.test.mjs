import assert from "node:assert/strict";
import { test } from "node:test";
import { rgbaToBmp24 } from "./installer-art.mjs";

test("writes a bottom-up BGR bitmap padded to four bytes, blended over the background", () => {
  const pixels = Uint8Array.from([255, 0, 0, 255, 0, 0, 0, 0]);
  const bmp = rgbaToBmp24({ pixels, width: 1, height: 2, background: [10, 20, 30] });
  assert.equal(bmp.toString("latin1", 0, 2), "BM");
  assert.equal(bmp.readUInt32LE(2), bmp.length);
  assert.equal(bmp.length, 54 + 8);
  assert.equal(bmp.readInt32LE(22), 2);
  assert.deepEqual([...bmp.subarray(54, 57)], [30, 20, 10]);
  assert.deepEqual([...bmp.subarray(58, 61)], [0, 0, 255]);
});

test("refuses a wrong pixel length or a missing background", () => {
  assert.throws(() => rgbaToBmp24({ pixels: new Uint8Array(3), width: 1, height: 1, background: [0, 0, 0] }), /RGBA/);
  assert.throws(() => rgbaToBmp24({ pixels: new Uint8Array(4), width: 1, height: 1 }), /background/);
});
