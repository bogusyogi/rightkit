// Writes dist/pdf.worker.min.mjs: pdf.js's worker with one fix this package ships to every host. On macOS, image
// masks drawn through OffscreenCanvas cost far more memory, so the mask path does not use it there.
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";

const source = readFileSync(createRequire(import.meta.url).resolve("pdfjs-dist/build/pdf.worker.min.mjs"), "utf8");
const from = "isOffscreenCanvasSupported:f&&!this.parsingType3Font});";
const to = "isOffscreenCanvasSupported:f&&!this.parsingType3Font&&!FeatureTest.platform.isMac});";
// One match or nothing is written: another pdf.js build needs the fix checked again.
if (source.split(from).length !== 2) {
  throw new Error("pdf.js worker no longer matches the image-mask fix; review it for this pdfjs-dist version");
}
mkdirSync(new URL("../dist/", import.meta.url), { recursive: true });
writeFileSync(new URL("../dist/pdf.worker.min.mjs", import.meta.url), source.replace(from, () => to));
