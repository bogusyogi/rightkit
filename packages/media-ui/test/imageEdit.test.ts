import { describe, expect, it } from "vitest";
import { applyAdjustmentsToImageData, DEFAULT_ADJUSTMENTS } from "../src/image/imageEdit.js";

describe("applyAdjustmentsToImageData", () => {
  it("leaves pixels unchanged under default adjustments", () => {
    const data = new Uint8ClampedArray([32, 64, 160, 255, 128, 96, 40, 200]);
    const copy = new Uint8ClampedArray(data);
    applyAdjustmentsToImageData(data, 2, 1, DEFAULT_ADJUSTMENTS);
    expect(Array.from(data)).toEqual(Array.from(copy));
  });

  it("brightens RGB channels while preserving alpha and gradient order", () => {
    const data = new Uint8ClampedArray([16, 32, 160, 255, 64, 32, 160, 255]);
    applyAdjustmentsToImageData(data, 2, 1, { ...DEFAULT_ADJUSTMENTS, brightness: 180 });
    expect(data[0]).toBe(29);
    expect(data[1]).toBe(58);
    expect(data[2]).toBe(255);
    expect(data[3]).toBe(255);
    expect(data[4]).toBe(115);
    expect(data[4]!).toBeGreaterThan(data[0]!);
  });

  it("desaturates to luminance when grayscale is 100", () => {
    const data = new Uint8ClampedArray([200, 50, 50, 255]);
    applyAdjustmentsToImageData(data, 1, 1, { ...DEFAULT_ADJUSTMENTS, grayscale: 100 });
    expect(data[0]).toBe(data[1]);
    expect(data[1]).toBe(data[2]);
    expect(data[3]).toBe(255);
  });

  it("softens sharp edges when blur is positive", () => {
    const data = new Uint8ClampedArray([
      0, 0, 0, 255, 255, 255, 255, 255,
      0, 0, 0, 255, 255, 255, 255, 255,
    ]);
    applyAdjustmentsToImageData(data, 2, 2, { ...DEFAULT_ADJUSTMENTS, blur: 1 });
    expect(data[0]!).toBeGreaterThan(0);
    expect(data[4]!).toBeLessThan(255);
  });
});
