import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { mismatchedFiles, missingFiles } from "./required-files.mjs";

test("missing files and directories are reported; pins are checked", (t) => {
  const root = mkdtempSync(path.join(os.tmpdir(), "rk-required-test-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  writeFileSync(path.join(root, "a.bin"), "abc");
  mkdirSync(path.join(root, "folder"));
  assert.deepEqual(missingFiles(root, ["a.bin", "folder", "b.bin"]), ["folder", "b.bin"]);
  const sha256 = createHash("sha256").update("abc").digest("hex");
  assert.deepEqual(mismatchedFiles(root, [{ file: "a.bin", sha256: sha256.toUpperCase() }]), []);
  assert.deepEqual(mismatchedFiles(root, [{ file: "a.bin" }]), [{ file: "a.bin", expected: null, actual: sha256 }]);
  assert.equal(mismatchedFiles(root, [{ file: "a.bin", sha256: "0".repeat(64) }])[0].actual, sha256);
});
