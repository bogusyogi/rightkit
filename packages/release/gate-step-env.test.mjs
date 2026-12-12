// orthic#36 item 140: under a step the RustRight gate runs, `right-release build`, `package` and `release` and the cargo
// guard leave RUSTC_WRAPPER, CARGO_TARGET_DIR and CARGO_HOME exactly as the gate gave them and set no SCCACHE_* name, in
// every cache mode and for the Swift and iOS plans. Outside a gate step the old rule is unchanged.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { cargoCacheEnvironment } from "./cargo-guard.mjs";
import { GATE_STEP_NAMES, gateStepEnvironment, settleBuildEnvironment, underGateStep } from "./gate-step-env.mjs";
import { planIosNativeBuild } from "./ios-build-context.mjs";
import { releaseEnvironment } from "./release-state.mjs";
import { planSwiftBuild } from "./swift-build-context.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const tmp = path.join(os.tmpdir(), "rk-gate-step-env");
const GATE_HOME = path.join(tmp, "gate-home");
// What the gate gives a workspace step (rustright broker.go: CARGO_TARGET_DIR, GATE_COMMIT, GATE_WORKSPACE, the stand-in
// as RUSTC_WRAPPER; run.go machineEnv: PATH, HOME and the machine's CARGO_HOME when it has one).
const gateGiven = (extra = {}) => ({
  PATH: "/usr/bin",
  HOME: "/home/runner",
  GATE_COMMIT: "a".repeat(40),
  GATE_WORKSPACE: "engine",
  GATE_HOME,
  CARGO_TARGET_DIR: path.join(GATE_HOME, "builds", "0123456789abcdef", "target", "engine"),
  RUSTC_WRAPPER: path.join(GATE_HOME, "bin", "gate-rustc"),
  ...extra,
});
const outside = () => ({ PATH: "/usr/bin", HOME: "/home/dev" });
const modeEnvironment = (mode, env) => releaseEnvironment({
  root: path.join(tmp, "vault"), cacheRoot: path.join(tmp, "shared"), platform: "mac", architecture: "arm64", app: "legion",
  cacheKey: "0123456789abcdef", kind: "release", appRoot: path.join(tmp, "app"), mode, env,
});
/** The environment build-release composes and settles, as build-release.mjs does it. */
const childEnvironment = (mode, host, { sccacheInstalled = () => { throw new Error("sccache was asked for"); }, splitSource = false, plan = null } = {}) => {
  const base = { ...host, ...modeEnvironment(mode, host) };
  return settleBuildEnvironment(plan ? plan.sanitizeEnv(base) : base, { hostEnv: host, brokerTarget: mode === "broker", splitSource, cacheMode: mode, sccacheInstalled, isAbsolute: path.isAbsolute });
};
const sccacheNames = (env) => Object.keys(env).filter((name) => /^SCCACHE_/i.test(name));

test("a gate step is one that carries both GATE_COMMIT and GATE_WORKSPACE", () => {
  assert.equal(underGateStep(gateGiven()), true);
  assert.equal(underGateStep({ GATE_COMMIT: "a".repeat(40) }), false);
  assert.equal(underGateStep({ GATE_WORKSPACE: "engine" }), false);
  assert.equal(underGateStep({ GATE_COMMIT: "", GATE_WORKSPACE: "engine" }), false);
  assert.equal(underGateStep({}), false);
  assert.deepEqual([...GATE_STEP_NAMES], ["RUSTC_WRAPPER", "CARGO_TARGET_DIR", "CARGO_HOME"]);
});

for (const mode of ["shared", "legacy", "broker"]) {
  test(`${mode} mode under a gate step: the child's three names are the gate's, and no SCCACHE_* name is set`, () => {
    const host = gateGiven({ CARGO_HOME: "/home/runner/.cargo" });
    const env = childEnvironment(mode, host);
    for (const name of GATE_STEP_NAMES) assert.equal(env[name], host[name], name);
    assert.deepEqual(sccacheNames(env), []);
    assert.equal(env.GATE_COMMIT, host.GATE_COMMIT);
  });

  test(`${mode} mode under a gate step: CARGO_HOME stays unset when the machine has none`, () => {
    const host = gateGiven();
    const env = childEnvironment(mode, host);
    assert.ok(!("CARGO_HOME" in env), "the gate passes only the machine's CARGO_HOME through");
    assert.equal(env.CARGO_TARGET_DIR, host.CARGO_TARGET_DIR);
    assert.equal(env.RUSTC_WRAPPER, host.RUSTC_WRAPPER);
    assert.deepEqual(sccacheNames(env), []);
  });

  test(`${mode} mode under a gate step: a snapshot build keeps the gate's three names too`, () => {
    const host = gateGiven({ CARGO_HOME: "/home/runner/.cargo", SCCACHE_DIR: "/stale/sccache" });
    const env = childEnvironment(mode, host, { splitSource: true });
    for (const name of GATE_STEP_NAMES) assert.equal(env[name], host[name], name);
    assert.deepEqual(sccacheNames(env), [], "an SCCACHE_* name the caller carried is not handed on");
  });
}

test("under a gate step sccache is never asked for, and a gate that gave no wrapper gets none", () => {
  const host = gateGiven();
  delete host.RUSTC_WRAPPER;
  for (const mode of ["shared", "legacy", "broker"]) {
    const env = childEnvironment(mode, host);
    assert.ok(!("RUSTC_WRAPPER" in env), `${mode}: no wrapper of this package's own`);
  }
  const source = readFileSync(path.join(here, "build-release.mjs"), "utf8");
  assert.match(source, /if \(cacheMode === "shared" && !underGateStep\(process\.env\)\) assertSccacheVersion\(toolVersions\.sccache\);/, "shared mode requires no sccache version under a gate step");
  assert.equal(source.split("assertSccacheVersion(").length - 1, 2, "one call and the definition");
  assert.match(source, /const env = settleBuildEnvironment\(swiftPlan \? swiftPlan\.sanitizeEnv\(baseEnv\) : baseEnv, \{ hostEnv: process\.env, brokerTarget, splitSource, cacheMode,/, "the build's environment is settled once, after the Swift or iOS strip");
  assert.ok(!/delete env\.RUSTC_WRAPPER|env\.RUSTC_WRAPPER\s*=|env\.CARGO_TARGET_DIR\s*=|env\.CARGO_HOME\s*=/.test(source), "nothing in build-release sets or removes the three names after that");
});

test("the Swift and iOS plans are covered: after their strip, a gate step's three names stand", () => {
  const host = gateGiven({ CARGO_HOME: "/home/runner/.cargo" });
  const swift = planSwiftBuild({ appRoot: path.join(tmp, "no-such-app"), vaultRoot: path.join(tmp, "vault"), platform: "mac", target: {}, toolVersions: { swift: "Swift 6.2" }, hostArch: "arm64" });
  const ios = planIosNativeBuild({ vaultRoot: path.join(tmp, "vault"), appRoot: path.join(tmp, "app"), toolVersions: { xcodebuild: "Xcode 26.1" }, hostArch: "arm64", hostEnv: host });
  for (const [label, plan] of [["swift", swift], ["ios", ios]]) {
    assert.equal(plan.cacheMode, "legacy");
    const stripped = plan.sanitizeEnv({ ...host, ...modeEnvironment("legacy", host) });
    assert.ok(!("CARGO_TARGET_DIR" in stripped) && !("RUSTC_WRAPPER" in stripped), `${label}: the plan strips them`);
    const env = childEnvironment("legacy", host, { plan });
    for (const name of GATE_STEP_NAMES) assert.equal(env[name], host[name], `${label} ${name}`);
    assert.deepEqual(sccacheNames(env), [], label);
  }
  // Outside a gate step both plans strip as before.
  const dev = outside();
  for (const [label, plan] of [["swift", swift], ["ios", planIosNativeBuild({ vaultRoot: path.join(tmp, "vault"), appRoot: path.join(tmp, "app"), toolVersions: { xcodebuild: "Xcode 26.1" }, hostArch: "arm64", hostEnv: dev })]]) {
    const env = childEnvironment("legacy", dev, { plan, sccacheInstalled: () => true });
    assert.ok(!("CARGO_TARGET_DIR" in env) && !("RUSTC_WRAPPER" in env) && !("SCCACHE_DIR" in env), `${label}: unchanged outside the gate`);
  }
});

test("outside a gate step nothing changes: each mode's environment is the one it always was", () => {
  const dev = outside();
  const shared = childEnvironment("shared", dev);
  assert.equal(shared.RUSTC_WRAPPER, "sccache");
  assert.equal(shared.RIGHT_RELEASE_CACHE_OWNER, "rightkit-v2");
  assert.ok(shared.CARGO_TARGET_DIR.startsWith(path.join(tmp, "shared")) && shared.CARGO_HOME.startsWith(path.join(tmp, "shared")) && shared.SCCACHE_DIR.startsWith(path.join(tmp, "shared")));
  assert.equal(shared.SCCACHE_IGNORE_SERVER_IO_ERROR, "1");

  const legacy = childEnvironment("legacy", dev, { sccacheInstalled: () => true });
  assert.equal(legacy.RUSTC_WRAPPER, "sccache");
  assert.equal(legacy.CARGO_TARGET_DIR, path.resolve(tmp, "vault", "cache", "cargo-target", "mac", "0123456789abcdef"));
  assert.equal(legacy.CARGO_HOME, path.resolve(tmp, "vault", "cache", "cargo-home"));
  assert.equal(legacy.SCCACHE_DIR, path.resolve(tmp, "vault", "cache", "sccache"));
  assert.ok(!("RIGHT_RELEASE_CACHE_OWNER" in legacy));
  const noSccache = childEnvironment("legacy", dev, { sccacheInstalled: () => false });
  assert.ok(!("RUSTC_WRAPPER" in noSccache), "no sccache on the host: no wrapper");
  assert.equal(noSccache.CARGO_TARGET_DIR, legacy.CARGO_TARGET_DIR);

  const broker = childEnvironment("broker", { ...dev, RUSTFLAGS: "-Dwarnings" }, { sccacheInstalled: () => true });
  for (const name of ["CARGO_HOME", "CARGO_TARGET_DIR", "RUSTC_WRAPPER", "SCCACHE_DIR", "SCCACHE_BASEDIRS", "SCCACHE_CACHE_SIZE", "RUSTFLAGS", "RIGHT_RELEASE_CACHE_OWNER"]) assert.ok(!(name in broker), `the broker owns ${name}`);

  // A snapshot build off a broker host takes the caller's names; an empty one is removed.
  const caller = { ...dev, CARGO_HOME: "/caller/cargo", RUSTC_WRAPPER: "", CARGO_TARGET_DIR: path.join(tmp, "caller-target") };
  const snapshot = childEnvironment("legacy", caller, { splitSource: true, sccacheInstalled: () => true });
  assert.equal(snapshot.CARGO_HOME, "/caller/cargo");
  assert.ok(!("RUSTC_WRAPPER" in snapshot) && !("SCCACHE_DIR" in snapshot));
  assert.equal(snapshot.CARGO_TARGET_DIR, caller.CARGO_TARGET_DIR);
  // One name of the signal alone is not a gate step.
  const half = childEnvironment("shared", { ...dev, GATE_COMMIT: "a".repeat(40) });
  assert.equal(half.RUSTC_WRAPPER, "sccache");
});

test("gateStepEnvironment matches names as Windows does and drops what the gate did not give", () => {
  const env = gateStepEnvironment({ Path: "C:\\bin", Rustc_Wrapper: "sccache", cargo_home: "C:\\shared\\cargo", SCCACHE_DIR: "C:\\s", Sccache_Cache_Size: "32G", KEEP: "1" }, { CARGO_TARGET_DIR: "C:\\gate\\target", RUSTC_WRAPPER: "C:\\gate\\gate-rustc.exe" });
  assert.deepEqual(env, { Path: "C:\\bin", KEEP: "1", CARGO_TARGET_DIR: "C:\\gate\\target", RUSTC_WRAPPER: "C:\\gate\\gate-rustc.exe" });
});

test("cargo-guard under a gate step accepts the gate's stand-in and its target folder, and sets no sccache name", () => {
  const host = gateGiven({ CARGO_HOME: "/home/runner/.cargo" });
  for (const isBrokerHost of [() => false, () => true]) {
    const env = cargoCacheEnvironment(["build", "--release"], { env: host, cwd: tmp, platform: "linux", exists: () => false, isBrokerHost });
    for (const name of GATE_STEP_NAMES) assert.equal(env[name], host[name], name);
    assert.deepEqual(sccacheNames(env), []);
    assert.equal(env.RIGHTSUITE_CARGO_CACHE_GUARD, "1");
  }
  // Outside a gate step the guard's rule stands: a wrapper that is not sccache is refused, a target outside the cache too.
  const dev = { ...outside(), RIGHTKIT_SHARED_CACHE_ROOT: path.join(tmp, "shared") };
  assert.throws(() => cargoCacheEnvironment(["build"], { env: { ...dev, RUSTC_WRAPPER: host.RUSTC_WRAPPER }, cwd: tmp, platform: "linux", exists: () => false, isBrokerHost: () => false }), /RUSTC_WRAPPER must be sccache/);
  assert.throws(() => cargoCacheEnvironment(["build"], { env: { ...dev, CARGO_TARGET_DIR: host.CARGO_TARGET_DIR }, cwd: tmp, platform: "linux", exists: () => false, isBrokerHost: () => false }), /must stay inside shared cache root/);
  const plain = cargoCacheEnvironment(["build"], { env: dev, cwd: tmp, platform: "linux", exists: () => false, isBrokerHost: () => false });
  assert.equal(plain.RUSTC_WRAPPER, "sccache");
  assert.ok(plain.SCCACHE_DIR && plain.SCCACHE_CACHE_SIZE === "32G");
});
