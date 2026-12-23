import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import type { Plugin } from "vite";

export interface PdfjsWasmAssetsOptions {
  /**
   * Directory holding pdf.js's wasm decoders. Default: the `wasm` folder of the pdfjs-dist this package resolves,
   * which is the copy pdf.js loads when the app imports `@rightkit/pdf-ui`.
   */
  wasmDir?: string;
}

// pdf.js loads its image decoders (JBIG2 for B&W scans, OpenJPEG for JPEG2000, QCMS for color
// management) by fetching EXACT filenames from a `wasmUrl` directory. Vite content-hashes any asset
// it bundles (`jbig2-CNFLgX9F.wasm`), so pdf.js's request for `/assets/jbig2.wasm` 404s and scanned
// pages paint blank. Serve them verbatim at a stable `/pdfjs/` path in both dev and build instead.
const PDFJS_WASM_FILES = [
  "jbig2.wasm",
  "openjpeg.wasm",
  "qcms_bg.wasm",
  "jbig2_nowasm_fallback.js",
  "openjpeg_nowasm_fallback.js",
];

function defaultWasmDir(): string {
  const require = createRequire(import.meta.url);
  return join(dirname(require.resolve("pdfjs-dist/package.json")), "wasm");
}

/** Serves pdf.js's wasm decoders at `/pdfjs/<file>` in the dev server and emits them as `pdfjs/<file>` in the bundle. */
export function pdfjsWasmAssets(options: PdfjsWasmAssetsOptions = {}): Plugin {
  const wasmDir = options.wasmDir ?? defaultWasmDir();
  return {
    name: "pdfjs-wasm-assets",
    configureServer(server) {
      server.middlewares.use((req, res, next) => {
        const match = req.url?.match(/^\/pdfjs\/([\w.]+)$/);
        if (!match || !PDFJS_WASM_FILES.includes(match[1])) return next();
        res.setHeader(
          "Content-Type",
          match[1].endsWith(".wasm") ? "application/wasm" : "text/javascript",
        );
        res.end(readFileSync(join(wasmDir, match[1])));
      });
    },
    generateBundle() {
      for (const file of PDFJS_WASM_FILES) {
        this.emitFile({
          type: "asset",
          fileName: `pdfjs/${file}`,
          source: readFileSync(join(wasmDir, file)),
        });
      }
    },
  };
}
