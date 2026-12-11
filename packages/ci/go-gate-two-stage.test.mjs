// Two-stage Go-gate CI redesign (G17, G2, G13, S1, W1):
//  - Stage 1 `check` runs committed gate.json Class A via the pinned RustRight Go gate on ubuntu-24.04
//    with ZERO Rust toolchain install, ZERO pnpm install, and ZERO legacy JS scan tool bloat, BEFORE any
//    Windows/macOS compile runner boots, and hands its Class A cache artifact to Stage 2.
//  - Stage 2 `ci` downloads Stage 1's Class A cache (0.01s hit, G2), restores GATE_HOME cache/builds,
//    and runs `rightkit-gate --to compile` with ZERO broken `rust-changes` glob skip and ZERO `sccache`.
import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { validateManifest } from "./manifest.mjs";
import { renderLanes } from "./sync.mjs";

const HYBRID = {
  schemaVersion: 1,
  compile: "github-actions-only",
  profile: "rust-hybrid",
  lanes: ["ci"],
  matrix: { os: ["macos-15", "windows-2025"], node: ["26.15.0"] },
  packageManager: "pnpm@12.29.0",
  templateVersion: "1.0.0",
  gate: { path: "tools/gate" },
  rustCache: { workspaces: ["engine", "."] },
};

function renderHybrid(overrides = {}) {
  const manifest = { ...HYBRID, ...overrides };
  assert.deepEqual(validateManifest(manifest).errors, []);
  const dir = mkdtempSync(path.join(os.tmpdir(), "rk-ci-2stage-"));
  try {
    writeFileSync(path.join(dir, "package.json"), JSON.stringify({ name: "legion-fixture", devDependencies: { "@rightkit/release": "0.6.99" } }));
    return renderLanes(manifest, dir).find((f) => f.lane === "ci").content;
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

function jobSection(content, name) {
  const start = content.indexOf(`\n  ${name}:\n`);
  assert.ok(start >= 0, `job ${name} exists`);
  const rest = content.slice(start + 1);
  const next = rest.slice(1).search(/\n {2}[A-Za-z][A-Za-z0-9-]*:\n/);
  return next < 0 ? rest : rest.slice(0, next + 1);
}

test("Stage 1 check runs Go-gate Class A with zero Rust/pnpm/legacy-tool installs and uploads cache for Stage 2", () => {
  const content = renderHybrid({ ciIncremental: true });
  const check = jobSection(content, "check");
  assert.ok(check.includes("runs-on: ubuntu-24.04"), "Stage 1 runs on cheap Linux before compile runners boot");
  assert.ok(check.includes("timeout-minutes: 10"), "Stage 1 has a tight timeout");
  assert.ok(check.includes("Provision the pinned RustRight Go gate"), "Stage 1 provisions the pinned Go gate");
  assert.ok(check.includes('"$RK_GATE" ci . --to check --commit "$RIGHT_GIT_EXPECTED_SHA" --json'), "Stage 1 runs committed gate.json Class A");
  assert.ok(check.includes("Upload Class A cache for Stage 2 compile jobs"), "Stage 1 hands Class A cache to Stage 2");
  assert.ok(!check.includes("dtolnay/rust-toolchain"), "Stage 1 installs zero Rust toolchain");
  assert.ok(!check.includes("pnpm/action-setup") && !check.includes("run: pnpm install"), "Stage 1 runs zero pnpm setup or install");
  assert.ok(!check.includes("taiki-e/install-action"), "Stage 1 installs zero legacy scan tool bloat");
  assert.ok(!check.includes("scan-tool-enrolment.mjs"), "Stage 1 does zero legacy tool enrolment");
});

test("Stage 2 ci reuses Stage 1 Class A cache, eliminates broken rust-changes glob skip, and drops sccache (W1)", () => {
  for (const overrides of [{}, { ciIncremental: true }]) {
    const content = renderHybrid(overrides);
    const ci = jobSection(content, "ci");
    assert.ok(ci.includes("needs: [private-repo-guard, check]"), "Stage 2 cannot start until Stage 1 Class A passes");
    assert.ok(ci.includes("Provision the pinned RustRight Go gate"), "Stage 2 provisions RK_GATE and GATE_HOME");
    assert.ok(ci.includes("Download Stage 1 Class A gate cache"), "Stage 2 downloads Stage 1 Class A cache (G2: never repeat Class A)");
    assert.ok(ci.indexOf("Download Stage 1 Class A gate cache") < ci.indexOf("--to compile"), "Class A cache is restored before --to compile");
    assert.ok(ci.includes('pnpm exec rightkit-gate --to compile --commit "$RIGHT_GIT_EXPECTED_SHA"'), "Stage 2 calls the one door on expected_sha");
    assert.ok(!ci.includes("Detect Rust-affecting changes"), "broken rust-changes glob skip is removed");
    assert.ok(!ci.includes("RIGHT_GIT_RUST_REQUIRED"), "unused RIGHT_GIT_RUST_REQUIRED env hack is removed");
    assert.ok(!ci.includes("taiki-e/install-action"), "duplicate Class A tool installs in Stage 2 are removed");
    assert.ok(!/sccache|RUSTC_WRAPPER/.test(content), "W1: no sccache or RUSTC_WRAPPER anywhere");
  }
});
