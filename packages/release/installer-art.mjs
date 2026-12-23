const HEADER_BYTES = 54;

export function rgbaToBmp24({ pixels, width, height, background }) {
  if (!Number.isInteger(width) || !Number.isInteger(height) || width < 1 || height < 1) throw new Error("installer art needs a positive integer width and height");
  if (!pixels || pixels.length !== width * height * 4) throw new Error(`installer art needs ${width}x${height} RGBA pixels`);
  if (!Array.isArray(background) || background.length !== 3 || !background.every((c) => Number.isInteger(c) && c >= 0 && c <= 255)) throw new Error("installer art needs a background of three 0-255 values [red, green, blue]");
  const stride = Math.ceil((width * 3) / 4) * 4;
  const dataSize = stride * height;
  const out = Buffer.alloc(HEADER_BYTES + dataSize);
  out.write("BM", 0);
  out.writeUInt32LE(out.length, 2);
  out.writeUInt32LE(HEADER_BYTES, 10);
  out.writeUInt32LE(40, 14);
  out.writeInt32LE(width, 18);
  out.writeInt32LE(height, 22);
  out.writeUInt16LE(1, 26);
  out.writeUInt16LE(24, 28);
  out.writeUInt32LE(dataSize, 34);
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      const source = (y * width + x) * 4;
      const target = HEADER_BYTES + (height - 1 - y) * stride + x * 3;
      const alpha = pixels[source + 3] / 255;
      for (let channel = 0; channel < 3; channel++) {
        out[target + channel] = Math.round(pixels[source + 2 - channel] * alpha + background[2 - channel] * (1 - alpha));
      }
    }
  }
  return out;
}
