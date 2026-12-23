import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, writeFileSync, mkdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pdfjsWasmAssets } from "../dist/vite.js";

const FILES = [
  "jbig2.wasm",
  "openjpeg.wasm",
  "qcms_bg.wasm",
  "jbig2_nowasm_fallback.js",
  "openjpeg_nowasm_fallback.js",
];

function wasmDirWith(files) {
  const dir = mkdtempSync(join(tmpdir(), "pdfjs-wasm-"));
  mkdirSync(dir, { recursive: true });
  for (const file of files) writeFileSync(join(dir, file), `bytes:${file}`);
  return dir;
}

test("the build emits every decoder under pdfjs/ with its exact file name", () => {
  const dir = wasmDirWith(FILES);
  const emitted = [];
  const plugin = pdfjsWasmAssets({ wasmDir: dir });
  plugin.generateBundle.call({ emitFile: (file) => emitted.push(file) });
  assert.deepEqual(emitted.map((file) => file.fileName), FILES.map((file) => `pdfjs/${file}`));
  assert.equal(emitted[0].type, "asset");
  assert.equal(String(emitted[0].source), "bytes:jbig2.wasm");
});

test("a missing decoder fails the build rather than emitting a partial set", () => {
  const dir = wasmDirWith(FILES.slice(1));
  const plugin = pdfjsWasmAssets({ wasmDir: dir });
  assert.throws(() => plugin.generateBundle.call({ emitFile: () => {} }), /ENOENT/);
});

test("the dev server serves only the listed decoders, with their content types", () => {
  const dir = wasmDirWith(FILES);
  const plugin = pdfjsWasmAssets({ wasmDir: dir });
  let handler;
  plugin.configureServer({ middlewares: { use: (fn) => { handler = fn; } } });

  const served = (url) => {
    const response = { headers: {}, body: undefined, setHeader(k, v) { this.headers[k] = v; }, end(b) { this.body = b; } };
    let passed = false;
    handler({ url }, response, () => { passed = true; });
    return { response, passed };
  };

  const wasm = served("/pdfjs/jbig2.wasm");
  assert.equal(wasm.passed, false);
  assert.equal(wasm.response.headers["Content-Type"], "application/wasm");
  assert.equal(String(wasm.response.body), "bytes:jbig2.wasm");

  const js = served("/pdfjs/jbig2_nowasm_fallback.js");
  assert.equal(js.response.headers["Content-Type"], "text/javascript");

  const other = served("/pdfjs/secret.txt");
  assert.equal(other.passed, true);
  const traversal = served("/pdfjs/../jbig2.wasm");
  assert.equal(traversal.passed, true);
});
