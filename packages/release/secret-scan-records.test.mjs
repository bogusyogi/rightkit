// A reviewed finding is admitted by path and content digest, and by nothing else (rk#1699).
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { unrecordedViolations } from "../../scripts/ci/secret-scan.mjs";
import { matchesFixtureRecord, parseSecretScanRecords } from "./secret-scan.mjs";

const file = "crates/demo/src/lib.rs";
const sha256 = createHash("sha256").update("one\ntwo\n").digest("hex");
const { records, problems } = parseSecretScanRecords(JSON.stringify({ schema: 1, records: [{ path: file, sha256, kind: "fixture", note: "a test vector" }] }));

test("a fixture record admits its file, with either line ending", () => {
  assert.deepEqual(problems, []);
  assert.equal(matchesFixtureRecord(records, file, Buffer.from("one\ntwo\n")), true);
  assert.equal(matchesFixtureRecord(records, file, Buffer.from("one\r\ntwo\r\n")), true);
});
test("a changed file or another path is not admitted", () => {
  assert.equal(matchesFixtureRecord(records, file, Buffer.from("one\ntwo\nthree\n")), false);
  assert.equal(matchesFixtureRecord(records, "crates/demo/src/other.rs", Buffer.from("one\ntwo\n")), false);
});
test("the hygiene and preflight scans drop a recorded finding and never one refused by name", async (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-scan-records-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  fs.mkdirSync(path.join(root, "crates/demo/src"), { recursive: true });
  for (const name of ["src/lib.rs", ".env"]) fs.writeFileSync(path.join(root, "crates/demo", name), "one\ntwo\n");
  const all = new Map([...records, ["crates/demo/.env", records.get(file)]]);
  assert.deepEqual(await unrecordedViolations(root, "crates/demo", [".env", "src/lib.rs"], all), [".env"]);
});
