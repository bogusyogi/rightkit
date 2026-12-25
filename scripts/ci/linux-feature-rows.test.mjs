import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import test from "node:test";
import { fileURLToPath } from "node:url";

const script = fileURLToPath(new URL("./linux-feature-rows.mjs", import.meta.url));
const rows = (...args) => execFileSync(process.execPath, [script, ...args], { encoding: "utf8" }).trim().split("\n");

test("with no system the rows are the Linux rows, as before", () => {
  assert.deepEqual(rows("rightkit-logs"), ["test", "test --features tracing", "test --features log-bridge", "check --all-features"]);
  assert.deepEqual(rows("rightkit-logs", "linux"), rows("rightkit-logs"));
});

test("macos and windows read the same featureSets, with the sets scoped to their host", () => {
  assert.deepEqual(rows("rightkit-tts-qwen-sys", "macos"), ["test", "test --features native", "test --features metal,blas", "check"]);
  assert.deepEqual(rows("rightkit-tts-qwen-sys", "windows"), ["test", "test --features native", "test --features vulkan", "check"]);
});

test("a crate with no row on Linux says so, and names the system", () => {
  const run = spawnSync(process.execPath, [script, "rightkit-tts-qwen-sys", "linux"], { encoding: "utf8" });
  assert.notEqual(run.status, 0);
  assert.match(run.stderr, /has no feature row for Linux/);
});

test("an unknown system is refused by name", () => {
  const run = spawnSync(process.execPath, [script, "rightkit-logs", "freebsd"], { encoding: "utf8" });
  assert.notEqual(run.status, 0);
  assert.match(run.stderr, /unknown system "freebsd"/);
});

test("with no crate it refuses with the usage and exit code 1, printing no rows", () => {
  const run = spawnSync(process.execPath, [script], { encoding: "utf8" });
  assert.equal(run.status, 1);
  assert.equal(run.stdout, "");
  assert.match(run.stderr, /usage: linux-feature-rows\.mjs <crate> \[linux\|macos\|windows\]/);
});

test("a crate with no feature rows of its own gets one test row and the default check row", () => {
  assert.deepEqual(rows("rightkit-contracts"), ["test", "check --all-features"]);
});

test("a test row that already has every feature needs no check row", () => {
  assert.deepEqual(rows("rightkit-agents"), ["test --all-features", "test"]);
});
