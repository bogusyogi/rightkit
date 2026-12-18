import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import { STAGED_FILE_KINDS, validateMacAssembly, validateWindowsAssembly } from "./assembled-app.mjs";

const win = (files) => ({ productName: "X", targetTriple: "x86_64-pc-windows-msvc", payload: { files } });

// Prana 0.6.108: stage-sidecar wrote the staged ffmpeg as kind "ffmpeg" and assembly refused that kind, so no payload row could reach it.
test("a payload row reaches a staged ffmpeg by kind ffmpeg, and every staged file kind is accepted", () => {
  assert.doesNotThrow(() => validateWindowsAssembly(win([{ stage: "ffmpeg", kind: "ffmpeg", to: "Helpers/ffmpeg.exe" }])));
  for (const kind of STAGED_FILE_KINDS) assert.doesNotThrow(() => validateWindowsAssembly(win([{ stage: "x", kind, to: "Helpers/x" }])), kind);
  assert.throws(() => validateWindowsAssembly(win([{ stage: "x", kind: "sccache", to: "Helpers/x" }])), /kind applies to a stage row: cargo-bin, ffmpeg/);
  assert.throws(() => validateWindowsAssembly(win([{ from: "a/b", kind: "ffmpeg", to: "Helpers/b" }])), /kind applies to a stage row/);
  assert.equal(typeof validateMacAssembly, "function");
});

test("every file row kind stage-sidecar writes into its receipt is one assembly accepts", () => {
  const source = fs.readFileSync(new URL("./stage-sidecar.mjs", import.meta.url), "utf8");
  const literal = [...source.matchAll(/\bkind: "([a-z-]+)", name: /g)].map((m) => m[1]);
  assert.ok(["ffmpeg", "cargo-bin", "cmake", "prebuilt"].every((k) => literal.includes(k)), JSON.stringify(literal));
  // native-library and onnxruntime rows are written with kind: entry.kind by the native-file path.
  for (const kind of new Set([...literal, "native-library", "onnxruntime"])) assert.ok(STAGED_FILE_KINDS.includes(kind), kind);
});
