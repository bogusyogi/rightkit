import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { gateFeatures } from "./gate-tables.mjs";
import { rowsFor } from "./linux-feature-rows.mjs";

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

const plan = (...args) => JSON.parse(execFileSync(process.execPath, [script, ...args, "--json"], { encoding: "utf8" }));

test("--json prints the clippy, doc and test rows with the cargo and asset environment, and no serial or consumer row", () => {
  const { rows: planned } = plan("rightkit-logs", "linux");
  const kinds = planned.map((row) => row.kind);
  assert.ok(kinds.includes("clippy") && kinds.includes("doc") && kinds.includes("test"));
  assert.ok(!kinds.includes("serial") && !kinds.includes("consumer"), "logs has neither");
  const clippy = planned.find((row) => row.kind === "clippy");
  assert.deepEqual(clippy.args.slice(-2), ["-D", "warnings"]);
  assert.ok(clippy.args.includes("--no-deps"), "clippy is --no-deps, as gate.mjs's clippyArgs");
  const unitRow = planned.find((row) => row.kind === "test");
  assert.deepEqual(unitRow.args.slice(-2), ["--", "--show-output"]);
  assert.equal(unitRow.env.CARGO_INCREMENTAL, "1");
  assert.equal(unitRow.env.CARGO_PROFILE_TEST_DEBUG, "0");
  assert.equal(unitRow.env.RIGHTKIT_REQUIRE_ASSETS, "1");
  assert.equal(unitRow.env.RIGHTKIT_REQUIRE_DESKTOP, "1");
  assert.equal(unitRow.limitMinutes, 25, "a row's limit is gate.mjs's default");
  const doc = planned.find((row) => row.kind === "doc");
  assert.ok(doc.args.includes("--no-deps"));
  assert.equal(doc.env.RUSTDOCFLAGS, "-D warnings");
});

test("a crate with alsoSerial gets a serial row with one test thread, after its test row", () => {
  const { rows: planned } = plan("rightkit-fs", "linux");
  const at = planned.findIndex((row) => row.kind === "serial");
  assert.ok(at > 0 && planned[at - 1].kind === "test", "the serial row follows the test row it repeats");
  assert.deepEqual(planned[at].args.slice(-3), ["--", "--test-threads=1", "--show-output"]);
});

test("a crate's consumer rows come from gate's consumerRowInvocations, as a cargo check of the consumer manifest", () => {
  const { rows: planned } = plan("rightkit-qa", "linux");
  const consumer = planned.filter((row) => row.kind === "consumer");
  assert.equal(consumer.length, 1);
  assert.equal(consumer[0].command, "cargo");
  assert.equal(consumer[0].args[0], "check");
  assert.ok(consumer[0].args.includes("ci/consumers/wv2-0_39/Cargo.toml") && consumer[0].args.includes("--locked"));
  assert.ok(consumer[0].args.includes("qa"), "the row's own arguments follow");
});

test("a crate that owns its workspace is tested with --release, as gate.mjs's own-workspace branch does", () => {
  const { rows: planned } = plan("rightkit-mesh-ffi", "macos");
  const unitRow = planned.find((row) => row.kind === "test");
  assert.ok(unitRow.args.includes("--release"));
});

test("an asset-gated crate runs with 0 unless this job provides the thing, and says why", () => {
  const onnxLinux = plan("rightkit-onnx", "linux");
  assert.equal(onnxLinux.assets.requireAssets, "0");
  assert.ok(typeof onnxLinux.assets.reason === "string" && onnxLinux.assets.reason.length > 0, "the reason is the file's own");
  assert.ok(onnxLinux.rows.every((row) => row.env.RIGHTKIT_REQUIRE_ASSETS === "0"));
  assert.equal(plan("rightkit-onnx", "windows").assets.requireAssets, "1", "the pinned ONNX Runtime is provided on Windows");
  assert.equal(plan("rightkit-browser", "linux").assets.requireAssets, "1", "Chrome for Testing is provided by the job");
  assert.equal(plan("rightkit-logs", "linux").assets.requireAssets, "1", "an unlisted crate runs strict");
});

test("the window tests of rightkit-tauri-shell run under a virtual display on Linux only", () => {
  const { rows: planned } = plan("rightkit-tauri-shell", "linux");
  const tests = planned.filter((row) => row.kind === "test" || row.kind === "serial");
  assert.ok(tests.length > 0 && tests.every((row) => row.command === "xvfb-run" && row.args[0] === "-a" && row.args[1] === "cargo"));
  assert.ok(!plan("rightkit-logs", "linux").rows.some((row) => row.command === "xvfb-run"));
});

test("the consumer row of rightkit-qa is a cargo check with the crate's environment and gate's thirty-minute limit", () => {
  const consumer = plan("rightkit-qa", "linux").rows.filter((row) => row.kind === "consumer");
  assert.equal(consumer.length, 1);
  assert.deepEqual(consumer, [{
    kind: "consumer", command: "cargo", args: consumer[0].args,
    env: { CARGO_INCREMENTAL: "1", CARGO_PROFILE_DEV_DEBUG: "0", CARGO_PROFILE_TEST_DEBUG: "0", RIGHTKIT_REQUIRE_ASSETS: "1", RIGHTKIT_REQUIRE_DESKTOP: "1" },
    limitMinutes: 30,
  }]);
});

test("ortProvided: the ONNX Runtime is provided on Windows, and only for rightkit-onnx", () => {
  assert.equal(plan("rightkit-onnx", "windows").ortProvided, true);
  assert.equal(plan("rightkit-onnx", "linux").ortProvided, false);
  assert.equal(plan("rightkit-fs", "windows").ortProvided, false);
});

test("importing the module runs nothing: its command runs only when the module is the script", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-linux-feature-rows-"));
  try {
    const probe = path.join(dir, "probe.mjs");
    fs.writeFileSync(probe, `import ${JSON.stringify(pathToFileURL(script).href)};\nconsole.log("imported");\n`);
    const run = spawnSync(process.execPath, [probe], { encoding: "utf8" });
    assert.equal(run.status, 0);
    assert.equal(run.stdout.trim(), "imported");
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test("the features .gate.toml names for a crate are tested too, unless a row already has them all", () => {
  const featured = (crate) => rowsFor(crate, "linux").rows.filter((row) => row.kind === "test").map((row) => row.args.join(" ")).filter((args) => args.includes("--features"));
  assert.equal(featured("rightkit-agent-server").length, 1);
  assert.match(featured("rightkit-agent-server")[0], /^test .* --features benchmarks --no-fail-fast /);
  assert.deepEqual(featured("rightkit-agents"), []);
  assert.deepEqual(featured("rightkit-contracts"), []);
  // Its engine set is kept to macOS and Windows.
  assert.equal(featured("rightkit-tts").some((args) => args.includes("engine")), false);
});

test("gateFeatures reads one crate's table only, and refuses a form it cannot read", () => {
  const text = '[workspace.a]\nextra_reads = []\n\n[workspace.ab]\nfeatures = "x, y/z" # why\n[workspace.c]\nfeatures = [\n  "x",\n]\n';
  assert.deepEqual(gateFeatures(text, "a"), []);
  assert.deepEqual(gateFeatures(text, "ab"), ["x", "y/z"]);
  assert.deepEqual(gateFeatures(text, "missing"), []);
  assert.throws(() => gateFeatures(text, "c"), /comma-separated/);
});
