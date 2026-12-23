// GB-60 (GATE output pinning; E16/E19): a receipt-managed dev build's configured output paths resolve to the receipt's output directory. A
// source-relative bundleDirectory or stage source never resolves in the snapshot (a stale same-name file there cannot win); a target-relative one is
// migrated explicitly; an incompatible one is refused with a typed error; a direct host keeps its source-relative resolution.
import "./test-support/broker-guard.mjs";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { resolveStageSource, stageDevelopmentBinaries } from "./stage-binary.mjs";
const TRIPLE = "aarch64-apple-darwin";
test("data: [GB-60] a stage entry's source under a target directory resolves to the receipt's output directory; several output directories are ambiguous and refused; outside a target directory it is used as written; direct hosts are unchanged", () => {
  const root = path.resolve("/app");
  const out = path.resolve("/managed/ws/abc/g/001/target");
  const entry = { source: `src-tauri/target/${TRIPLE}/debug/rightapp` };
  assert.equal(resolveStageSource(entry, { root, managedOutputDirs: [out] }), path.join(out, TRIPLE, "debug", "rightapp"));
  assert.equal(resolveStageSource(entry, { root, managedOutputDirs: [out, out] }), path.join(out, TRIPLE, "debug", "rightapp"), "the same directory twice is one directory");
  assert.throws(() => resolveStageSource(entry, { root, managedOutputDirs: [out, path.resolve("/managed/ws/def/g/001/target")] }), (e) => e.code === "DEV_OUTPUT_AMBIGUOUS");
  assert.equal(resolveStageSource({ source: "scripts/helper.sh" }, { root, managedOutputDirs: [out] }), path.join(root, "scripts", "helper.sh"), "a source-tree file is not an output");
  assert.equal(resolveStageSource(entry, { root }), path.join(root, "src-tauri", "target", TRIPLE, "debug", "rightapp"), "a direct host resolves where it always did");
  assert.equal(resolveStageSource({ manifestPath: "src-tauri/Cargo.toml", bin: "rightapp", targetTriple: TRIPLE }, { root, platform: "darwin", resolveTarget: () => out }), path.join(out, TRIPLE, "debug", "rightapp"), "the manifest form resolves through the receipt-aware target");
});
test("data: [GB-60] staging copies the receipt's bytes, never a stale snapshot file of the same name", () => {
  const root = fs.mkdtempSync(path.join(fs.realpathSync(process.env.TMPDIR ?? "/tmp"), "rk-gb60-"));
  try {
    const out = path.join(root, "managed-out"); fs.mkdirSync(path.join(out, "debug"), { recursive: true });
    fs.writeFileSync(path.join(out, "debug", "rightapp"), "FRESH");
    const staleDir = path.join(root, "app", "target", "debug"); fs.mkdirSync(staleDir, { recursive: true });
    fs.writeFileSync(path.join(staleDir, "rightapp"), "STALE");
    const [staged] = stageDevelopmentBinaries([{ source: "target/debug/rightapp" }], { root: path.join(root, "app"), managedOutputDirs: [out] });
    assert.equal(fs.readFileSync(staged, "utf8"), "FRESH");
  } finally { fs.rmSync(root, { recursive: true, force: true }); }
});
