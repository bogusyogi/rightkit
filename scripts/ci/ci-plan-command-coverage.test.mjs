// The plan freezes the commands a shard must prove; the shard runs them through gate.mjs run(), which rewrites every cargo compile with
// oneOutput (release profile, the host's own target). evidenceVerdict compares the two lists exactly, so the plan must freeze the rewritten
// argv for each runner's own platform. Before this, every CI run with a Rust unit on a host failed summary: "command coverage differs from plan".
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { evidenceVerdict, requiredShardCommands } from "./shards.mjs";
import { TEST_COMMAND } from "./test-results.mjs";
import { hostTarget, oneOutput } from "../../packages/release/cross-targets.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const SHA = "a".repeat(40);
const NATIVE = { windows: { platform: "win32", arch: "x64" }, macos: { platform: "darwin", arch: "arm64" } };
// rightkit-mesh-ffi owns its workspace, so its shard runs a cargo test that oneOutput rewrites; the other two are gate workspaces.
const TOKENS = "rust:rightkit-chat-bridge rust-check:rightkit-hooks rust:rightkit-mesh-ffi";

/** What gate.mjs run() executes and reports for a planned (bare) cargo command on this host: the label is `cargo <oneOutput args>`. */
const asRun = (host, { unit, command }) => {
  const [executable, ...args] = command.split(" ");
  const ran = executable === "cargo" ? oneOutput(args, NATIVE[host]) : args;
  return { unit, command: `${executable} ${ran.join(" ")}` };
};
const reportFor = (host, job, results) => ({
  sha: SHA, host, selection: job.tokens, steps: job.steps,
  results: results.map(({ unit, command }) => ({ unit, command, ok: true, code: 0, timedOut: false, seconds: 1, isTest: TEST_COMMAND.test(command), executed: 1, failed: 0, ignored: 0, skipped: 0, binaries: 1 })),
  rows: [...new Set(results.map((r) => r.unit))].map((id) => ({ id, ok: true, known: false, failed: [], seconds: results.filter((r) => r.unit === id).length, skipped: 0 })),
});

for (const host of Object.keys(NATIVE)) {
  test(`${host}: the planned commands are the ones the shard runs, so evidenceVerdict is ok`, () => {
    const bare = requiredShardCommands(TOKENS, {});
    const planned = requiredShardCommands(TOKENS, { nativePublication: NATIVE[host] });
    const target = hostTarget(NATIVE[host].platform, NATIVE[host].arch);
    assert.ok(planned.every(({ command }) => !command.startsWith("cargo ") || command.includes(`--profile release --target ${target}`)), "every planned cargo compile names the release profile and this host's target");
    const job = { artifact: `qa-evidence-${host}-x`, host, tokens: TOKENS, steps: "test", commands: planned };
    const report = reportFor(host, job, bare.map((row) => asRun(host, row)));
    assert.deepEqual(evidenceVerdict([job], { [job.artifact]: report }, SHA), { ok: true, failures: [] });
  });

  test(`${host}: a plan frozen without the runner's profile and target is still refused (the check is not loosened)`, () => {
    const bare = requiredShardCommands(TOKENS, {});
    const job = { artifact: `qa-evidence-${host}-x`, host, tokens: TOKENS, steps: "test", commands: bare };
    const report = reportFor(host, job, bare.map((row) => asRun(host, row)));
    const verdict = evidenceVerdict([job], { [job.artifact]: report }, SHA);
    assert.equal(verdict.ok, false);
    assert.match(verdict.failures.join("\n"), /command coverage differs from plan/);
  });
}

test("root-workspace crates are proven by the one gate build the shard records, naming each selected crate", () => {
  const planned = requiredShardCommands("rust:rightkit-web-session rust:rightkit-remote-gateway", { nativePublication: NATIVE.macos });
  assert.deepEqual(planned, [{ unit: "gate:root", command: "gate build . --workspace rightkit-remote-gateway --workspace rightkit-web-session" }]);
  const job = { artifact: "qa-evidence-xcode-27-test-1", host: "macos", tokens: "rust:rightkit-web-session rust:rightkit-remote-gateway", steps: "test", commands: planned };
  assert.deepEqual(evidenceVerdict([job], { [job.artifact]: reportFor("macos", job, planned) }, SHA), { ok: true, failures: [] });
  // A gate build that left a selected crate out does not prove it.
  const partial = [{ unit: "gate:root", command: "gate build . --workspace rightkit-web-session" }];
  assert.match(evidenceVerdict([job], { [job.artifact]: reportFor("macos", job, partial) }, SHA).failures.join("\n"), /command coverage differs from plan/);
  // gate.mjs records the gate build under exactly this form (its real path and commit stay in the log).
  const runner = fs.readFileSync(path.join(ROOT, "scripts/ci/gate.mjs"), "utf8");
  assert.match(runner, /recordAs: gateBuildCommand\(workspaces\)/);
});

// Every closure job of #2637 ended at its 20-minute limit: a dependent, which only has to keep compiling, got a full release build, lint and tests.
test("a dependent is compiled with its default features and each set its config names, one crate to a command, and is not built or tested", () => {
  const config = { rust: { "rightkit-web-session": { checkFeatureSets: [["--features", "a"], ["--features", "b"]] } } };
  const planned = requiredShardCommands("rust-check:rightkit-web-session rust-check:rightkit-mesh-ffi", { config, nativePublication: NATIVE.macos });
  assert.deepEqual(planned.map(({ unit }) => unit), ["rust:rightkit-web-session", "rust:rightkit-web-session", "rust:rightkit-web-session", "rust:rightkit-mesh-ffi", "rust:rightkit-mesh-ffi"]);
  for (const { command, unit } of planned) assert.match(command, new RegExp(`^cargo check .*-p ${unit.slice(5)} --all-targets .*--locked`));
  assert.deepEqual(planned.map(({ command }) => /--all-features|--features \w/.exec(command)?.[0]), [undefined, "--features a", "--features b", undefined, "--all-features"]);
  const job = { artifact: "qa-evidence-xcode-27-closure-1", host: "macos", tokens: "rust-check:rightkit-web-session rust-check:rightkit-mesh-ffi", steps: "closure", commands: planned };
  assert.deepEqual(evidenceVerdict([job], { [job.artifact]: reportFor("macos", job, planned) }, SHA), { ok: true, failures: [] });
  assert.match(evidenceVerdict([job], { [job.artifact]: reportFor("macos", job, planned.slice(1)) }, SHA).failures.join("\n"), /command coverage differs from plan/);
  // The runner runs the same list the plan freezes.
  assert.equal(fs.readFileSync(path.join(ROOT, "scripts/ci/gate.mjs"), "utf8").split("of dependentChecks(name, ").length, 3);
});

test("ci-plan freezes each runner's commands for that runner's own platform; so does the dependent-closure check", () => {
  const plan = fs.readFileSync(path.join(ROOT, "scripts/ci/ci-plan.mjs"), "utf8");
  assert.match(plan, /\{ key: "windows", host: "windows", label: "windows-2025", native: \{ platform: "win32", arch: "x64" \} \}/);
  assert.match(plan, /\{ key: "macos", host: "macos", label: "xcode-27", native: \{ platform: "darwin", arch: "arm64" \} \}/);
  assert.match(plan, /requiredShardCommands\(job\.tokens, \{ config, packages, swiftTests, nativePublication: runner\.native \}\)/);
  assert.match(fs.readFileSync(path.join(ROOT, "scripts/ci/gate-evidence.mjs"), "utf8"), /nativePublication: \{ platform: process\.platform, arch: process\.arch \}/);
});

test("the Windows jobs that build rightkit-tts install the Vulkan SDK, for a tested crate and for a dependent (rk#2371)", () => {
  const workflow = ["ci.yml", "ci-closure.yml"].map((name) => fs.readFileSync(path.join(ROOT, ".github/workflows", name), "utf8")).join("\n");
  const conditions = [...workflow.matchAll(/- name: Provision the pinned Vulkan SDK.*\r?\n\s+if: \$\{\{ contains\(matrix\.tokens, '([^']+)'\) \}\}/g)].map((step) => step[1]);
  // shards-windows runs rust:<crate> tokens and closure-windows rust-check:<crate>; neither token contains the other.
  assert.deepEqual(conditions, ["rust:rightkit-tts", "rust-check:rightkit-tts"]);
});
