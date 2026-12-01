import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { classAConcurrency, journeyBinariesProblem, journeyReceiptEntries } from "./step1c.mjs";
import { testWidth } from "./gate/tests.mjs";

test("GC-I10: journeyBinariesProblem rejects an empty or missing list", () => {
  assert.match(journeyBinariesProblem([]), /GC-I10: journeyBinaries is empty/);
  assert.match(journeyBinariesProblem(undefined), /GC-I10/);
  assert.match(journeyBinariesProblem(null), /GC-I10/);
});

test("GC-I10: journeyBinariesProblem rejects null, malformed or pathless entries", () => {
  const good = { path: "a.exe", sha256: "a".repeat(64), ran: false };
  assert.equal(journeyBinariesProblem([good]), null);
  assert.match(journeyBinariesProblem([good, { path: "b.exe", sha256: null, ran: false }]), /b\.exe \(sha256 is null/);
  assert.match(journeyBinariesProblem([{ path: "c.exe", sha256: "XYZ" }]), /c\.exe \(sha256 is not a lowercase hex/);
  assert.match(journeyBinariesProblem([{ sha256: "a".repeat(64) }]), /entry #0 \(no path\)/);
  assert.match(journeyBinariesProblem(["a.exe"]), /entry #0 \(no path\)/);
});

test("GC-I10: journeyReceiptEntries output validates for real binaries and fails for a missing one", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "step1c-"));
  try {
    const bin = path.join(dir, "journey.bin");
    fs.writeFileSync(bin, "binary");
    const present = journeyReceiptEntries([bin]);
    assert.equal(present[0].sha256.length, 64);
    assert.equal(journeyBinariesProblem(present), null);
    const missing = journeyReceiptEntries([bin, path.join(dir, "absent.bin")]);
    assert.equal(missing[1].sha256, null);
    assert.match(journeyBinariesProblem(missing), /absent\.bin \(sha256 is null/);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test("NN-10: classAConcurrency and testWidth cap concurrency by both CPU and RAM when totalMemBytes is given", () => {
  const gib = 1024 ** 3;
  assert.equal(classAConcurrency({ cpus: 64, totalMemBytes: 4 * gib }), 2);
  assert.equal(classAConcurrency({ cpus: 64, totalMemBytes: 64 * gib }), 17);
  assert.deepEqual(testWidth({ cpus: 64, totalMemBytes: 4 * gib, programs: 10 }), { budget: 2, atOnce: 2, threads: 1 });
});
