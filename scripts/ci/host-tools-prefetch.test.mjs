import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import { test } from "node:test";
import { parseYaml } from "./workflow-yaml.mjs";

const load = (name) => parseYaml(fs.readFileSync(new URL(`../../.github/workflows/${name}.yml`, import.meta.url), "utf8"));
const gateSetup = (job) => job.steps.find((step) => step.name === "Build the pinned RustRight gate and name its home");
const token = "npm:packages/build-control-policy";
const tree = "aaa1a4aba7e87a96eedcf7a6c8b321d77ad48c6b";
const nativeFetch = 'GATE_HOME="$RUNNER_TEMP/gate-home" GATE_CACHE_DIR="$RUNNER_TEMP/gate-cache" "$RUNNER_TEMP/gate-bin/gate$exe" fetch . --workspace host-tools';

test("only the reviewed singleton can omit host-tools despite installed Cargo", () => {
  const ci = load("ci");
  const closure = load("ci-closure");
  for (const os of ["windows", "macos"]) {
    const step = gateSetup(ci.jobs[`shards-${os}`]);
    assert.equal(step.env?.RK_PREFETCH_TOKENS, "${{ matrix.tokens }}");
    assert.equal(step.env?.RK_PREFETCH_RUST, "${{ matrix.rust }}");
    const rule = step.run.match(/^if ! \[\[[\s\S]*?^fi$/m)?.[0];
    assert.ok(rule, "the workflow must contain the exact-input policy");
    assert.ok(rule.includes(nativeFetch));
    const check = rule.replace(nativeFetch, "printf fetch-ran");
    for (const [label, rust, tokens, packageTree, cargo, expected] of [
      ["known singleton with stock Cargo", "false", token, tree, "0", ""],
      ["changed package snapshot", "false", token, "other", "0", "fetch-ran"],
      ["missing package snapshot", "false", token, "", "0", "fetch-ran"],
      ["bundled npm job", "false", `${token} npm:packages/ci`, tree, "0", "fetch-ran"],
      ["native obligation", "true", token, tree, "0", "fetch-ran"],
      ["unknown planner field", "", token, tree, "0", "fetch-ran"],
      ["no toolchain", "true", "rust:fixture", tree, "1", ""],
    ]) {
      const result = spawnSync("bash", ["-c", [
        "git() { test -n \"$FIXTURE_TREE\" && printf '%s\\n' \"$FIXTURE_TREE\"; }",
        "rustup() { return \"$FIXTURE_CARGO\"; }",
        "set -euo pipefail",
        check,
      ].join("\n")], { encoding: "utf8", env: {
        ...process.env, RK_PREFETCH_RUST: rust, RK_PREFETCH_TOKENS: tokens,
        FIXTURE_TREE: packageTree, FIXTURE_CARGO: cargo,
      } });
      assert.ifError(result.error);
      assert.equal(result.status, 0, `${os}: ${label}: ${result.stderr}`);
      assert.equal(result.stdout, expected, `${os}: ${label}`);
    }
    assert.ok(gateSetup(closure.jobs[`closure-${os}`]).run.includes(`if rustup which cargo >/dev/null 2>&1; then ${nativeFetch}; fi`), "closure keeps its single fetch");
  }
});
