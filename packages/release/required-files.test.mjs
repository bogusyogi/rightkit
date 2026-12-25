import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { mismatchedFiles, missingFiles, requiredPinsProblem, requiredPinsProblems } from "./required-files.mjs";

test("requiredPins with nothing to check is refused, and one check of any kind is enough", () => {
  for (const spec of [{ manifest: "m.json" }, { manifest: "m.json", files: [] }, { manifest: "m.json", values: [] }, { manifest: "m.json", files: [], values: [] }]) {
    assert.deepEqual(requiredPinsProblems(spec), ["requiredPins has nothing to check: declare names, files or values"], JSON.stringify(spec));
  }
  assert.deepEqual(requiredPinsProblems({ manifest: "m.json", names: { at: "/files", files: ["a.bin"] } }), []);
  assert.deepEqual(requiredPinsProblems({ manifest: "m.json", files: [{ file: "a.bin", at: "/a" }] }), []);
  assert.deepEqual(requiredPinsProblems({ manifest: "m.json", values: [{ at: "/api", equals: 24 }] }), []);
  assert.match(requiredPinsProblems({ manifest: "../m.json", values: [{ at: "api", equals: 24 }] }).join(";"), /relative path inside the app.*values must list/);
});

test("requiredPins names the first missing file, wrong digest and wrong value", (t) => {
  const root = mkdtempSync(path.join(os.tmpdir(), "rk-required-pins-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  writeFileSync(path.join(root, "a.bin"), "abc");
  writeFileSync(path.join(root, "b.bin"), "def");
  const sha = (text) => createHash("sha256").update(text).digest("hex");
  const manifest = (over = {}) => writeFileSync(path.join(root, "m.json"), JSON.stringify({ files: { "a.bin": { sha256: sha("abc") } }, b: sha("def"), api: 24, ...over }));
  const spec = { manifest: "m.json", names: { at: "/files", files: ["a.bin"] }, files: [{ file: "b.bin", at: "/b" }], values: [{ at: "/api", equals: 24 }] };
  manifest();
  assert.equal(requiredPinsProblem(root, spec), null);
  assert.equal(requiredPinsProblem(root, { ...spec, files: [{ file: "c.bin", at: "/b" }] }), "missing required files: c.bin");
  manifest({ files: {} });
  assert.equal(requiredPinsProblem(root, spec), `a.bin hash mismatch (manifest=missing, actual=${sha("abc")})`);
  manifest({ b: sha("abc") });
  assert.equal(requiredPinsProblem(root, spec), `b.bin hash mismatch (manifest=${sha("abc")}, actual=${sha("def")})`);
  manifest({ api: 23 });
  assert.equal(requiredPinsProblem(root, spec), "m.json /api is 23, not 24");
});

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
