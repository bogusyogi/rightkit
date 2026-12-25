import { writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";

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

/**
 * Renders an app's installer art from its SVG: each `bmp` entry to a 24-bit BMP over `background`, each `png` entry to
 * a preview PNG. Entries are `{ file, svg, width }`. Only `fontFiles` are loaded, so the art does not depend on the
 * machine's fonts. Resvg is the app's own `@resvg/resvg-js`.
 */
export function renderInstallerArt({ appRoot, fontFiles, background, bmp = [], png = [] }) {
  const { Resvg } = createRequire(path.join(appRoot, "package.json"))("@resvg/resvg-js");
  const render = (svg, width) => new Resvg(svg, { fitTo: { mode: "width", value: width }, font: { fontFiles, loadSystemFonts: false } }).render();
  for (const { file, svg, width } of bmp) {
    const rendered = render(svg, width);
    const bytes = rgbaToBmp24({ pixels: rendered.pixels, width: rendered.width, height: rendered.height, background });
    writeFileSync(file, bytes);
    console.log(`${path.basename(file)}: ${rendered.width}x${rendered.height}, ${bytes.length} bytes`);
  }
  for (const { file, svg, width } of png) {
    writeFileSync(file, render(svg, width).asPng());
    console.log(`preview: ${path.relative(appRoot, file).split(path.sep).join("/")}`);
  }
}
