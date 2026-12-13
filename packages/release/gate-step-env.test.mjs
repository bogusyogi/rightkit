// orthic#36 item 140: under a step the RustRight gate runs, `right-release build`, `package` and `release` and the cargo
// guard leave RUSTC_WRAPPER, CARGO_TARGET_DIR and CARGO_HOME exactly as the gate gave them and set no SCCACHE_* name, in
// every cache mode and for the Swift and iOS plans. Outside a gate step the old rule is unchanged.
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { HOST_ROWS } from "./admission-host.mjs";
import { ADMISSION_ROWS, runAdmission } from "./admission.mjs";
import { loadReleaseConfigSync } from "./release-config.mjs";
import { resolveReleaseBuildInputs } from "./release-invocation.mjs";
import { BUILD_LAUNCH_REFUSED, buildLaunch } from "./build-launch.mjs";
import { runCacheCommand } from "./cache-command.mjs";
import { brokerManagedHost } from "./cargo-contract.mjs";
import { cargoCacheEnvironment, runCargoGuard } from "./cargo-guard.mjs";
import { resolveCommand } from "./command-resolve.mjs";
import { GATE_STEP_KEPT_NAMES, GATE_STEP_NAMES, gateStepEnvironment, sccacheRequired, settleBuildEnvironment, underGateStep } from "./gate-step-env.mjs";
import { resolveSharedCacheRoot } from "./cache-policy.mjs";
import { GATE_STEP_SLOT_SKIP, acquireRunHeavySlot, heavyCommandEnvironment, heavySlotDecision, runHeavyCommand, withLocalHeavySlot } from "./heavy-command.mjs";
import { planIosNativeBuild, planNativeBuild } from "./ios-build-context.mjs";
import { directHost, gateNoBroker, runCargoSync } from "./managed-cargo.mjs";
import { ensureLegacyTargetLink, resolveReleaseCacheMode } from "./release-cache-mode.mjs";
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
  assert.match(source, /if \(sccacheRequired\(cacheMode, process\.env\)\) assertSccacheVersion\(toolVersions\.sccache\);/, "shared mode requires no sccache version under a gate step");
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

// orthic#36 item 140 follow-ups (a), (b), (c).

/** `runCargoGuard` itself, on a machine the old broker manages: every way out of it is recorded. */
const guardRun = async (args, env, { shim = "/Users/dev/.rustright/agent-bin/cargo", route = { client: "/opt/rustright/bin/rustright", env: { ...env, RUSTRIGHT_BUILD_BROKER_SOCKET: "/tmp/broker.sock" } }, isBrokerHost = () => true } = {}) => {
  const calls = [];
  const code = await runCargoGuard(args, {
    env,
    policyOptions: { exists: () => false },
    resolveCargo: () => "/toolchain/bin/cargo",
    resolveRustc: () => "/toolchain/bin/rustc",
    runHeavy: async (argv, options) => { calls.push({ via: "heavy", argv, env: options.env }); return 0; },
    runLight: async (command, argv, childEnv) => { calls.push({ via: "light", command, argv, env: childEnv }); return 0; },
    resolveShim: () => { calls.push({ via: "shim-lookup" }); return shim; },
    resolveClientRoute: () => { calls.push({ via: "client-lookup" }); return route; },
    isBrokerHost,
  });
  return { code, calls };
};

test("(a) runCargoGuard on a broker host: a gate step runs the real Cargo with the gate's environment, never the shim or the client", async () => {
  const host = gateGiven({ CARGO_HOME: "/Users/dev/.cargo", RUSTRIGHT_BUILD_BROKER_SOCKET: "/tmp/broker.sock" });
  // The three ways the broker branch ends outside a gate step: the shim, the client route, a refusal.
  for (const [label, options] of [["shim on PATH", {}], ["client route", { shim: null }], ["refused route", { shim: null, route: { refusal: "RightKit broker socket is unavailable" } }], ["nothing found", { shim: null, route: null }]]) {
    const { code, calls } = await guardRun(["build", "--release"], host, options);
    assert.equal(code, 0, label);
    assert.deepEqual(calls.map((call) => call.via), ["heavy"], label);
    assert.deepEqual(calls[0].argv, ["--", "/toolchain/bin/cargo", "build", "--release"], label);
    for (const name of GATE_STEP_NAMES) assert.equal(calls[0].env[name], host[name], label + " " + name);
    assert.deepEqual(sccacheNames(calls[0].env), [], label);
    assert.equal(calls[0].env.RUSTC, "/toolchain/bin/rustc", label);
    assert.equal(calls[0].env.GATE_WORKSPACE, host.GATE_WORKSPACE, label);
  }
  // A command that compiles nothing goes to the real Cargo too, not to the broker's shim.
  const light = await guardRun(["metadata", "--format-version", "1"], host);
  assert.deepEqual(light.calls, [{ via: "light", command: "/toolchain/bin/cargo", argv: ["metadata", "--format-version", "1"], env: host }]);
});

test("(a) with the machine's own answer: a Mac or Windows host with the broker's socket is broker-managed, a gate step on it is not, and the guard runs the real Cargo", async () => {
  for (const platform of ["darwin", "win32"]) {
    const isBrokerHost = (env) => brokerManagedHost(env, platform, () => false);
    const dev = { ...outside(), RUSTRIGHT_BUILD_BROKER_SOCKET: "/tmp/broker.sock" };
    assert.equal(isBrokerHost(dev), true, platform + ": the host is broker-managed");
    const viaShim = await guardRun(["test", "--workspace"], dev, { isBrokerHost });
    assert.deepEqual(viaShim.calls.map((call) => call.via), ["shim-lookup", "light"], platform);
    const host = gateGiven({ RUSTRIGHT_BUILD_BROKER_SOCKET: "/tmp/broker.sock" });
    const { calls } = await guardRun(["test", "--workspace"], host, { isBrokerHost });
    assert.deepEqual(calls.map((call) => call.via), ["heavy"], platform);
    assert.equal(calls[0].env.RUSTC_WRAPPER, host.RUSTC_WRAPPER, platform);
  }
});

test("(a) outside a gate step the broker host's rule is unchanged: shim, then client, else a refusal and no Cargo", async () => {
  const dev = { ...outside(), RUSTRIGHT_BUILD_BROKER_SOCKET: "/tmp/broker.sock" };
  // One of the two names is not a gate step.
  for (const env of [dev, { ...dev, GATE_COMMIT: "a".repeat(40) }, { ...dev, GATE_WORKSPACE: "engine" }]) {
    const viaShim = await guardRun(["build"], env);
    assert.deepEqual(viaShim.calls, [{ via: "shim-lookup" }, { via: "light", command: "/Users/dev/.rustright/agent-bin/cargo", argv: ["build"], env }]);
    const viaClient = await guardRun(["build"], env, { shim: null });
    assert.deepEqual(viaClient.calls.map((call) => call.via), ["shim-lookup", "client-lookup", "light"]);
    assert.equal(viaClient.calls[2].command, "/opt/rustright/bin/rustright");
    assert.deepEqual(viaClient.calls[2].argv, ["cargo", "build"]);
    assert.equal(viaClient.calls[2].env.RUSTRIGHT_BUILD_BROKER_SOCKET, "/tmp/broker.sock");
    const error = console.error;
    const said = [];
    console.error = (line) => said.push(String(line));
    try {
      for (const route of [{ refusal: "RightKit broker socket is unavailable" }, null]) {
        const refused = await guardRun(["build"], env, { shim: null, route });
        assert.equal(refused.code, 1);
        assert.deepEqual(refused.calls.map((call) => call.via), ["shim-lookup", "client-lookup"]);
      }
    } finally { console.error = error; }
    assert.equal(said.length, 2);
    assert.ok(said.every((line) => /refusing to run cargo outside the broker/.test(line)));
  }
});

test("(a) off a broker host nothing looks for the broker, in a gate step or out of one", async () => {
  const dev = { ...outside(), RIGHT_RELEASE_CACHE_ROOT: path.join(tmp, "shared") };
  const plain = await guardRun(["build"], dev, { isBrokerHost: () => false });
  assert.deepEqual(plain.calls.map((call) => call.via), ["heavy"]);
  assert.equal(plain.calls[0].env.RUSTC_WRAPPER, "sccache");
  const step = await guardRun(["build"], gateGiven(), { isBrokerHost: () => false });
  assert.deepEqual(step.calls.map((call) => call.via), ["heavy"]);
  assert.equal(step.calls[0].env.RUSTC_WRAPPER, gateGiven().RUSTC_WRAPPER);
});

const gateExtras = () => ({
  CARGO_MAKEFLAGS: "--jobserver-auth=fifo:" + path.join(GATE_HOME, "tokens"),
  RUSTDOC: path.join(GATE_HOME, "bin", "gate-rustc"),
  RUSTC_WORKSPACE_WRAPPER: "clippy-driver",
  CARGO_TERM_COLOR: "never",
});

test("(b) the iOS plan's strip no longer costs a gate step its job tokens, its rustdoc stand-in, its workspace wrapper or its log setting", () => {
  assert.deepEqual([...GATE_STEP_KEPT_NAMES], ["CARGO_MAKEFLAGS", "RUSTDOC", "RUSTC_WORKSPACE_WRAPPER", "CARGO_TERM_COLOR"]);
  const host = gateGiven({ CARGO_HOME: "/Users/dev/.cargo", ...gateExtras() });
  const ios = planIosNativeBuild({ vaultRoot: path.join(tmp, "vault"), appRoot: path.join(tmp, "app"), toolVersions: { xcodebuild: "Xcode 26.1" }, hostArch: "arm64", hostEnv: host });
  const stripped = ios.sanitizeEnv({ ...host, ...modeEnvironment("legacy", host) });
  for (const name of GATE_STEP_KEPT_NAMES) assert.ok(!(name in stripped), name + ": the plan's strip drops it");
  const env = childEnvironment("legacy", host, { plan: ios });
  for (const name of GATE_STEP_KEPT_NAMES) assert.equal(env[name], host[name], name);
  for (const name of GATE_STEP_NAMES) assert.equal(env[name], host[name], name);
  // What the strip is for still holds under a gate step: flags of the caller's own do not reach an iOS build.
  const flagged = childEnvironment("legacy", { ...host, RUSTFLAGS: "-C target-cpu=native", CARGO_ENCODED_RUSTFLAGS: "-Dwarnings" }, { plan: planIosNativeBuild({ vaultRoot: path.join(tmp, "vault"), appRoot: path.join(tmp, "app"), toolVersions: { xcodebuild: "Xcode 26.1" }, hostArch: "arm64", hostEnv: { ...host, RUSTFLAGS: "-C target-cpu=native", CARGO_ENCODED_RUSTFLAGS: "-Dwarnings" } }) });
  assert.ok(!("RUSTFLAGS" in flagged) && !("CARGO_ENCODED_RUSTFLAGS" in flagged));
  // Outside a gate step the strip is what it was: none of the four names reaches the build.
  const dev = { ...outside(), ...gateExtras() };
  const plain = childEnvironment("legacy", dev, { plan: planIosNativeBuild({ vaultRoot: path.join(tmp, "vault"), appRoot: path.join(tmp, "app"), toolVersions: { xcodebuild: "Xcode 26.1" }, hostArch: "arm64", hostEnv: dev }), sccacheInstalled: () => true });
  for (const name of GATE_STEP_KEPT_NAMES) assert.ok(!(name in plain), name + ": unchanged outside the gate");
});

test("(b) every other build keeps the four names as it always did, and a name the gate did not give is not made up", () => {
  const host = gateGiven(gateExtras());
  for (const mode of ["shared", "legacy", "broker"]) {
    const env = childEnvironment(mode, host);
    for (const name of GATE_STEP_KEPT_NAMES) assert.equal(env[name], host[name], mode + " " + name);
  }
  const bare = childEnvironment("legacy", gateGiven());
  for (const name of GATE_STEP_KEPT_NAMES) assert.ok(!(name in bare), name);
  // The gate does not own these names: with no value from the gate, the build's own stays; an empty value restores nothing.
  assert.deepEqual(gateStepEnvironment({ RUSTDOC: "/usr/bin/rustdoc", KEEP: "1" }, { RUSTC_WRAPPER: "/g/gate-rustc", CARGO_MAKEFLAGS: "" }), { RUSTDOC: "/usr/bin/rustdoc", KEEP: "1", RUSTC_WRAPPER: "/g/gate-rustc" });
  // Names are matched as Windows spells them.
  assert.deepEqual(gateStepEnvironment({ KEEP: "1" }, { Cargo_Makeflags: "--jobserver-auth=gate-tokens", Rustdoc: "C:\\gate\\gate-rustc.exe" }), { KEEP: "1", Cargo_Makeflags: "--jobserver-auth=gate-tokens", Rustdoc: "C:\\gate\\gate-rustc.exe" });
});

test("(c) by design the guard's shared-cache checks do not apply to a gate step: wrapper and target folder, named either way", () => {
  const host = gateGiven();
  const elsewhere = path.join(tmp, "not-the-shared-cache", "target");
  for (const args of [["build", "--target-dir", elsewhere], ["build", "--target-dir=" + elsewhere]]) {
    const env = cargoCacheEnvironment(args, { env: host, cwd: tmp, platform: "linux", exists: () => false, isBrokerHost: () => false });
    assert.equal(env.RUSTC_WRAPPER, host.RUSTC_WRAPPER);
    assert.equal(env.CARGO_TARGET_DIR, host.CARGO_TARGET_DIR);
    // Outside a gate step the same command is refused.
    assert.throws(() => cargoCacheEnvironment(args, { env: { ...outside(), RIGHTKIT_SHARED_CACHE_ROOT: path.join(tmp, "shared") }, cwd: tmp, platform: "linux", exists: () => false, isBrokerHost: () => false }), /--target-dir must stay inside shared cache root/);
  }
});

// Item 140 said "require no sccache, in every cache mode". Two places still asked for it under a gate step.
const cacheRow = HOST_ROWS.find((row) => row.id === "host-cache-mode");
test("Go-only release admission pins the module and checks the declared package hook's tools without Cargo", async (t) => {
  const root = mkdtempSync(path.join(os.tmpdir(), "rk-go-admission-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const configPath = path.join(root, "right-release.config.json");
  const target = { package: { cmd: "pnpm", args: ["run", "rightkit:package:win"] } };
  writeFileSync(configPath, JSON.stringify({ schema: 1, app: "app", version: "1.0.0", buildInputs: { include: ["assets/**"] }, targets: { win: target } }));
  writeFileSync(path.join(root, "package.json"), JSON.stringify({ scripts: { "rightkit:package:win": "right-release recipe-build --platform win" } }));
  writeFileSync(path.join(root, "pnpm-lock.yaml"), "");
  writeFileSync(path.join(root, "go.mod"), "module example.org/product\n");
  writeFileSync(path.join(root, "go.sum"), "");
  const { config } = loadReleaseConfigSync(configPath);
  const rows = ADMISSION_ROWS.filter(({ id }) => ["package-command", "build-inputs", "host-tools", "host-cache-mode"].includes(id));
  const result = await runAdmission({ configPath, root, config, platform: "win", rows, env: { PATH: "" } });
  assert.deepEqual(result.findings.map(({ detail }) => detail).sort(), ["required executable not found: go", "required executable not found: pnpm"]);
  const resolve = () => resolveReleaseBuildInputs({ appRoot: root, repoRoot: root, configPath, config, target });
  const { nativeLayout, buildInputs } = resolve();
  assert.equal(nativeLayout, null);
  assert.deepEqual(buildInputs.include, ["assets/**", "cmd/**", "internal/**"]);
  for (const file of ["package.json", "pnpm-lock.yaml", "go.mod", "go.sum"]) assert.ok(buildInputs.required.includes(file), file);
  const plan = planNativeBuild({ vaultRoot: root, appRoot: root, platform: "win", payload: { projectType: "go", architecture: "x64", go: "go1.27.5" } });
  assert.equal(plan.managedCargoTarget, null);
  assert.equal(plan.cacheMode, "legacy");
  assert.equal(plan.sanitizeEnv({ GOCACHE: root, CARGO_TARGET_DIR: root }).GOCACHE, root);
  rmSync(path.join(root, "go.sum"));
  assert.throws(resolve, /missing required release input: .*go\.sum/);
  config.nativeAssembly = { cargoManifest: "engine/Cargo.toml" };
  assert.throws(resolve, /native Cargo manifest missing/);
  target.projectType = "go";
  assert.throws(resolve, /Go-only release cannot declare a Cargo manifest/);
  delete config.nativeAssembly;
  config.workdir = "engine";
  mkdirSync(path.join(root, "engine", "src-tauri"), { recursive: true });
  for (const dir of ["engine", "engine/src-tauri"]) {
    const manifest = path.join(root, dir, "Cargo.toml");
    writeFileSync(manifest, "[workspace]");
    assert.throws(resolve, /Go-only release cannot declare a Cargo manifest/);
    rmSync(manifest);
  }
});
const rowContext = (env, { sccache = null, platform = "mac", hostPlatform = "darwin" } = {}) => ({
  env: { ...env, PATH: "/usr/local/bin" }, platform, hostPlatform, root: tmp,
  projectType: () => "tauri", nativeIos: () => false,
  exists: (file) => sccache !== null && /^[\\/]usr[\\/]local[\\/]bin[\\/]sccache$/.test(file),
  spawn: () => ({ status: 0, stdout: sccache, stderr: "" }),
});

test("sccache is required in shared mode only, and never under a gate step", () => {
  assert.equal(sccacheRequired("shared", outside()), true);
  assert.equal(sccacheRequired("shared", gateGiven()), false);
  assert.equal(sccacheRequired("shared", { GATE_COMMIT: "a".repeat(40) }), true, "one name is not a gate step");
  for (const mode of ["legacy", "broker", undefined]) for (const env of [outside(), gateGiven()]) assert.equal(sccacheRequired(mode, env), false, String(mode));
});

test("the admission row for the cache mode asks a gate step for no sccache, and everyone else as before", () => {
  assert.ok(cacheRow, "the row exists");
  // A Mac or Windows host defaults to shared mode. Outside a gate step it must have sccache 0.15 or newer.
  for (const [platform, hostPlatform] of [["mac", "darwin"], ["win", "win32"]]) {
    const where = { platform, hostPlatform };
    assert.match(cacheRow.run(rowContext(outside(), where))[0], /shared cache mode requires sccache >= 0\.15\.0/, platform);
    assert.match(cacheRow.run(rowContext(outside(), { ...where, sccache: "sccache 0.14.0" }))[0], /requires sccache >= 0\.15\.0 \(found 0\.14\.0\)/, platform);
    assert.equal(cacheRow.run(rowContext(outside(), { ...where, sccache: "sccache 0.15.1" })), undefined, platform);
    // Under a gate step the same host, with no sccache at all, is not refused: its cache mode is legacy.
    for (const env of [gateGiven(), gateGiven({ RIGHT_RELEASE_CACHE_MODE: "shared" })]) {
      const step = cacheRow.run(rowContext(env, where));
      assert.deepEqual(Object.keys(step), ["na"], platform);
      assert.match(step.na, /cache mode legacy needs no sccache/, platform);
    }
    assert.match(cacheRow.run(rowContext({ ...outside(), GATE_COMMIT: "a".repeat(40) }, where))[0], /requires sccache/, platform + ": one name is not a gate step");
  }
  // A mode that is not a mode is still refused under a gate step.
  assert.match(cacheRow.run(rowContext(gateGiven({ RIGHT_RELEASE_CACHE_MODE: "fast" })))[0], /RIGHT_RELEASE_CACHE_MODE must be legacy or shared/);
  assert.match(cacheRow.run(rowContext({ ...outside(), RIGHT_RELEASE_CACHE_MODE: "legacy" })).na, /cache mode legacy needs no sccache/);
});

test("every place that refuses a build for want of sccache asks the one question", () => {
  const sources = readdirSync(here).filter((name) => name.endsWith(".mjs") && !name.endsWith(".test.mjs")).map((name) => [name, readFileSync(path.join(here, name), "utf8")]);
  const callers = sources.filter(([, text]) => /sccacheRefusal\(/.test(text)).map(([name]) => name).sort();
  assert.deepEqual(callers, ["admission-host.mjs", "build-release.mjs", "release.mjs"], "a new caller must ask sccacheRequired too");
  const text = Object.fromEntries(sources);
  assert.match(text["release.mjs"], /function assertSharedSccachePrerequisite\(\) \{\n  if \(!sccacheRequired\(process\.env\.RIGHT_RELEASE_CACHE_MODE, process\.env\)\) return null;/);
  assert.match(text["build-release.mjs"], /if \(sccacheRequired\(cacheMode, process\.env\)\) assertSccacheVersion\(toolVersions\.sccache\);/);
  // The admission row reads its mode from resolveReleaseCacheMode with the row's own environment, and that is never
  // shared under a gate step.
  assert.match(text["admission-host.mjs"], /try \{ mode = resolveReleaseCacheMode\(\{ requested: ctx\.env\.RIGHT_RELEASE_CACHE_MODE, platform: ctx\.platform, env: ctx\.env \}\); \} catch \(error\) \{ return \[error\.message\]; \}\n[^\n]*\n      if \(mode !== "shared"\) return \{ na: /);
  for (const name of ["build-release.mjs", "release.mjs"]) assert.match(text[name], /import \{[^}]*\bsccacheRequired\b[^}]*\} from "\.\/gate-step-env\.mjs";/, name);
});

// A gate step takes no part in the machine's old broker, at every place that routes a command.
const brokerSocket = { RUSTRIGHT_BUILD_BROKER_SOCKET: "/tmp/broker.sock" };
const hostsWithOldBroker = [["darwin", "/Users/dev/.rustright/agent-bin", ":"], ["win32", "C:\\Users\\dev\\.rustright\\agent-bin", ";"]];

test("no broker for a gate step: the one answer every route reads", () => {
  assert.equal(gateNoBroker(gateGiven()), true);
  assert.equal(gateNoBroker({ GATE_COMMIT: "a".repeat(40) }), false);
  assert.equal(gateNoBroker({ GATE_WORKSPACE: "engine" }), false);
  assert.equal(gateNoBroker(outside()), false);
  // A RightKit gate run's recorded broker exception still says so, and still needs both of its names.
  assert.equal(gateNoBroker({ RIGHTKIT_GATE_NO_BROKER: "ex-1", RK_GATE_RUN: "run-1" }), true);
  assert.equal(gateNoBroker({ RIGHTKIT_GATE_NO_BROKER: "ex-1" }), false);
  assert.equal(gateNoBroker({ RK_GATE_RUN: "run-1" }), false);
  for (const [platform] of hostsWithOldBroker) {
    assert.equal(brokerManagedHost({ ...outside(), ...brokerSocket }, platform, () => false), true, platform + ": the host is broker-managed");
    assert.equal(brokerManagedHost(gateGiven(brokerSocket), platform, () => false), false, platform + ": not for a gate step");
    assert.equal(directHost(platform, gateGiven(brokerSocket)), true, platform);
    assert.equal(directHost(platform, { ...outside(), ...brokerSocket }), false, platform);
  }
});

test("the build door on a host with the old broker: a gate step's commands run as themselves, and the broker's cargo shim is taken off PATH", () => {
  for (const [platform, agentBin, delimiter] of hostsWithOldBroker) {
    const toolchain = platform === "win32" ? "C:\\Users\\dev\\.cargo\\bin" : "/Users/dev/.cargo/bin";
    const searchPath = [agentBin, toolchain].join(delimiter);
    const exists = (file) => String(file).startsWith(agentBin) || String(file).startsWith(toolchain);
    const host = (env) => ({ env: { ...env, PATH: searchPath }, platform, exists, readFile: () => "" });
    const step = host(gateGiven(brokerSocket));
    for (const [command, args, expected] of [
      ["cargo", ["build", "--release"], ["cargo", "build", "--release"]],
      ["pnpm", ["tauri", "build"], ["pnpm", "tauri", "build"]],
      ["swift", ["build", "-c", "release"], ["swift", "build", "-c", "release"]],
      ["rustright", ["cargo", "test"], ["cargo", "test"]],
    ]) {
      const launch = buildLaunch(command, args, step);
      assert.deepEqual([launch.command, ...launch.args], expected, platform + " " + command);
      assert.equal(launch.env.PATH, toolchain, platform + " " + command + ": the shim's folder is off PATH");
    }
    // `rustright` has no other direct form: a broker verb is refused, not sent to the client.
    assert.throws(() => buildLaunch("rustright", ["status"], step), (error) => error.code === BUILD_LAUNCH_REFUSED && /only rustright cargo\|rustc\|rustdoc map to the toolchain/.test(error.message), platform);
    // Outside a gate step the same host sends the same command to the broker's client, as before.
    const dev = host({ ...outside(), ...brokerSocket });
    const sent = buildLaunch("cargo", ["build", "--release"], { ...dev, exists: (file) => exists(file) || /rustright(\.exe)?$/i.test(String(file)) });
    assert.notDeepEqual([sent.command, ...sent.args], ["cargo", "build", "--release"], platform + ": not run directly outside a gate step");
    assert.match([sent.command, ...sent.args].join(" "), /rustright/, platform);
  }
});

test("runCargoSync and `rustright` as a command: direct under a gate step, the client outside one", () => {
  for (const [platform, agentBin, delimiter] of hostsWithOldBroker) {
    const toolchain = platform === "win32" ? "C:\\Users\\dev\\.cargo\\bin" : "/Users/dev/.cargo/bin";
    const exists = () => true; // the runtime client, the socket and the shim are all installed
    const run = (env) => {
      const spawned = [];
      runCargoSync(["build", "--release"], { env }, { platform, exists, spawn: (command, argv, options) => { spawned.push({ command, argv, env: options.env }); return { status: 0, stdout: "", stderr: "" }; } });
      return spawned;
    };
    const step = run(gateGiven({ ...brokerSocket, PATH: [agentBin, toolchain].join(delimiter) }));
    assert.equal(step.length, 1, platform);
    assert.equal(step[0].command, "cargo", platform);
    assert.deepEqual(step[0].argv, ["build", "--release"], platform);
    assert.equal(step[0].env.RUSTC_WRAPPER, gateGiven().RUSTC_WRAPPER, platform);
    const dev = run({ ...outside(), ...brokerSocket });
    assert.equal(dev.length, 1, platform);
    assert.match(dev[0].command, /rustright(\.exe)?$/, platform + ": the runtime client");
    assert.deepEqual(dev[0].argv, ["cargo", "build", "--release"], platform);
    const resolved = resolveCommand("rustright", ["cargo", "build"], { env: gateGiven(brokerSocket), platform });
    assert.deepEqual([resolved.command, ...resolved.args], ["cargo", "build"], platform);
    assert.throws(() => resolveCommand("rustright", ["status"], { env: gateGiven(brokerSocket), platform }), /has no direct form/, platform);
  }
});

// The reviewer's condition on the routes change (orthic#36, 7640979510): with a gate step no longer broker-managed, a Mac
// or Windows host would build in shared mode. What shared mode requires and does, item by item, under a gate step.
test("a gate step never builds in shared mode: the machine's default and the caller's request both give legacy", () => {
  for (const platform of ["mac", "win", "linux"]) {
    for (const requested of [undefined, "shared", "legacy"]) {
      assert.equal(resolveReleaseCacheMode({ requested, platform, env: gateGiven() }), "legacy", platform + " " + requested);
      assert.equal(resolveReleaseCacheMode({ requested, platform, env: gateGiven({ GITHUB_ACTIONS: "true" }) }), "legacy", platform + " " + requested + " on a runner");
    }
    // A mode that is not a mode is refused under a gate step as it is outside one.
    assert.throws(() => resolveReleaseCacheMode({ requested: "fast", platform, env: gateGiven() }), /RIGHT_RELEASE_CACHE_MODE must be legacy or shared/, platform);
  }
  // Outside a gate step every answer is the one it was. One of the two names is not a gate step.
  for (const env of [outside(), { ...outside(), GATE_COMMIT: "a".repeat(40) }, { ...outside(), GATE_WORKSPACE: "engine" }]) {
    assert.equal(resolveReleaseCacheMode({ platform: "mac", env }), "shared");
    assert.equal(resolveReleaseCacheMode({ platform: "win", env }), "shared");
    assert.equal(resolveReleaseCacheMode({ platform: "linux", env }), "legacy");
    assert.equal(resolveReleaseCacheMode({ platform: "mac", env: { ...env, GITHUB_ACTIONS: "true" } }), "legacy");
    assert.equal(resolveReleaseCacheMode({ requested: "shared", platform: "linux", env }), "shared");
    assert.equal(resolveReleaseCacheMode({ requested: "legacy", platform: "mac", env }), "legacy");
  }
});

test("why: the gate gives a step no shared-cache root on a Mac, and what a gate step builds never enters a shared-cache entry", () => {
  // Item 1 of the condition. The gate passes a step the machine's own names and those gate.json declares (run.go);
  // RIGHT_RELEASE_CACHE_ROOT is neither, so shared mode on a Mac would throw before the build starts.
  assert.throws(() => resolveSharedCacheRoot({ platform: "mac", env: gateGiven() }), /RIGHT_RELEASE_CACHE_ROOT is required on macOS/);
  // Item 2. Windows would find a root (LOCALAPPDATA is one of the machine's names), and then lease, prune and floor a
  // cache entry the build never writes: its target, wrapper and Cargo home are the gate's in every mode.
  assert.ok(resolveSharedCacheRoot({ platform: "win", env: gateGiven({ LOCALAPPDATA: "C:\\Users\\dev\\AppData\\Local" }), home: "C:\\Users\\dev" }).includes("RightSuite"));
  const host = gateGiven({ CARGO_HOME: "/Users/dev/.cargo" });
  for (const mode of ["shared", "legacy"]) {
    const env = childEnvironment(mode, host);
    assert.equal(env.CARGO_TARGET_DIR, host.CARGO_TARGET_DIR, mode);
    assert.ok(!env.CARGO_TARGET_DIR.startsWith(path.join(tmp, "shared")), mode + ": not inside the shared cache");
  }
});

test("switched off under a gate step: build-release reaches the shared cache only in shared mode (root, slot, lease, prune, volume floors, success mark)", () => {
  const source = readFileSync(path.join(here, "build-release.mjs"), "utf8");
  // The mode build-release acts on is the resolved one, and the resolver is given the build's own environment.
  assert.match(source, /const cacheModeRequested = swiftPlan \? swiftPlan\.cacheMode : resolveReleaseCacheMode\(\{ requested: process\.env\.RIGHT_RELEASE_CACHE_MODE, platform, env: process\.env \}\);\n  const cacheMode = brokerTarget \? "broker" : cacheModeRequested;/);
  const calls = (name) => source.split(name + "(").length - 1;
  // Every call of a shared-cache function, and the guard it stands behind. A new call must be added here with its guard.
  assert.deepEqual(
    Object.fromEntries(["resolveSharedCacheRoot", "resolveCacheLayout", "acquireSuiteBuildSlot", "acquireCacheLease", "planCachePrune", "applyCachePrune", "inspectWriteVolumes", "assertWriteVolumeFloors", "markCacheEntrySuccessful"].map((name) => [name, calls(name)])),
    { resolveSharedCacheRoot: 1, resolveCacheLayout: 1, acquireSuiteBuildSlot: 1, acquireCacheLease: 1, planCachePrune: 2, applyCachePrune: 2, inspectWriteVolumes: 1, assertWriteVolumeFloors: 1, markCacheEntrySuccessful: 1 },
  );
  assert.match(source, /const sharedCacheRoot = cacheMode === "shared" \? resolveSharedCacheRoot\(\{ platform, env: process\.env \}\) : undefined;/, "items 1 and 2: the root");
  assert.match(source, /const sharedLayout = cacheMode === "shared"\n    \? resolveCacheLayout\(/);
  assert.match(source, /if \(cacheMode === "shared"\) \{\n    suiteSlot = acquireSuiteBuildSlot\([^\n]*\n    cacheLease = acquireCacheLease\([^\n]*\n  \}/, "items 3 and 4: the suite build slot and the lease");
  assert.match(source, /if \(cacheMode === "shared"\) \{\n          const policy = readCachePolicy\(process\.env\);\n          const snapshot = inspectCache\([^\n]*\n          const plan = planCachePrune\([^\n]*\n          applyCachePrune\([^\n]*\n          const volumes = inspectWriteVolumes\([^\n]*\n          assertWriteVolumeFloors\([^\n]*\n        \} else assertDiskSpace\(repoRoot, target\.preflight\?\.minFreeGb \?\? 20\);/, "items 5 and 6: the prune and the 25 GiB floors; legacy keeps its own floor");
  assert.match(source, /if \(cacheMode === "shared"\) markCacheEntrySuccessful\(\{ layout: sharedLayout \}\);/);
  assert.match(source, /if \(cacheMode === "shared"\) \{\n    const snapshot = inspectCache\([^\n]*\n    const plan = planCachePrune\([^\n]*\n    applyCachePrune\(/, "item 5: the prune after the build");
});

test("kept under a gate step: the checkout's `target` is linked to the gate's target folder, and a real folder there is refused", () => {
  // The free-space floor that is kept is legacy mode's own, pinned in the test above: 20 GiB, or the target's
  // preflight.minFreeGb, on the checkout's volume. A build needs room wherever its target is.
  const host = gateGiven();
  const cacheTarget = childEnvironment(resolveReleaseCacheMode({ platform: "mac", env: host }), host).CARGO_TARGET_DIR;
  assert.equal(cacheTarget, host.CARGO_TARGET_DIR);
  const targetLink = path.join(tmp, "checkout", "src-tauri", "target");
  const made = [];
  const absent = { existsSync: () => false, symlinkSync: (to, from, type) => made.push({ to, from, type }) };
  assert.deepEqual(ensureLegacyTargetLink({ targetLink, cacheTarget, platform: "darwin", env: host, fs: absent }), { action: "linked" });
  assert.deepEqual(made, [{ to: host.CARGO_TARGET_DIR, from: targetLink, type: "dir" }]);
  // Packaging tools read `target/...` under the checkout, so the link is what lets them find what the gate's Cargo
  // built. A real `target` folder in the checkout is build output from outside the gate: refused, not moved.
  const real = { existsSync: () => true, realpathSync: (file) => file, renameSync: () => { throw new Error("moved"); }, symlinkSync: () => { throw new Error("linked"); } };
  const refused = ensureLegacyTargetLink({ targetLink, cacheTarget, platform: "darwin", env: host, fs: real });
  assert.equal(refused.action, "refused");
  assert.match(refused.reason, /primary checkout target exists and is not the release cache link/);
  // Already the link: nothing to do.
  assert.deepEqual(ensureLegacyTargetLink({ targetLink, cacheTarget, platform: "darwin", env: host, fs: { existsSync: () => true, realpathSync: () => host.CARGO_TARGET_DIR } }), { action: "current" });
});

test("release does not sweep the gate's target folder", () => {
  const source = readFileSync(path.join(here, "release.mjs"), "utf8");
  assert.match(source, /if \(underGateStep\(process\.env\)\) \{\n(?:  \/\/[^\n]*\n)+  console\.log\("right-release: no stale-artifact sweep under a gate step: the target folder is the gate's"\);\n\} else if \(process\.env\.RIGHT_RELEASE_CACHE_MODE === "shared" && process\.env\.RIGHT_RELEASE_CACHE_OWNER === "rightkit-v2"\) \{\n[^\n]*\n\} else \{\n  sweepStaleRustArtifacts\(\);\n\}/);
  assert.equal(source.split("sweepStaleRustArtifacts(").length - 1, 2, "one call and the definition");
});

// The heavy-work slot is the machine's own admission (one heavy command, then free memory and CPU under 90%). Under a
// gate step the gate has admitted the work, so no place takes the slot: not the build for its run, not for its local
// steps, not the cargo guard for one Cargo.
test("a gate step takes no heavy-work slot and waits for no memory or CPU, on a broker host or off one", () => {
  for (const brokerHost of [false, true]) {
    const decision = heavySlotDecision({ env: gateGiven(), brokerHost });
    assert.deepEqual(decision, { take: false, localSteps: false, inherited: false, skipReason: GATE_STEP_SLOT_SKIP });
    const run = acquireRunHeavySlot({ env: gateGiven(), brokerHost, acquire: () => { throw new Error("the slot was asked for"); } });
    assert.equal(run.slot, null);
    assert.deepEqual(run.decision, decision);
  }
  assert.match(GATE_STEP_SLOT_SKIP, /RustRight gate.*no second slot and no memory or CPU wait/);
  // A parent that owns the slot is still what a child reports, under a gate step too.
  assert.deepEqual(heavySlotDecision({ env: gateGiven({ RIGHTSUITE_HEAVY_WORK_OWNER: "1" }) }), { take: false, localSteps: false, inherited: true, skipReason: null });
  // Outside a gate step: a direct host takes the slot for the run; a broker host only around its local steps.
  for (const env of [outside(), { ...outside(), GATE_COMMIT: "a".repeat(40) }, { ...outside(), GATE_WORKSPACE: "engine" }]) {
    assert.deepEqual(heavySlotDecision({ env }), { take: true, localSteps: false, inherited: false, skipReason: null });
    const broker = heavySlotDecision({ env, brokerHost: true });
    assert.equal(broker.take, false);
    assert.equal(broker.localSteps, true);
    const taken = [];
    assert.equal(acquireRunHeavySlot({ env, acquire: () => { taken.push(1); return "slot"; } }).slot, "slot");
    assert.equal(taken.length, 1);
  }
});

test("the build's local steps take no slot under a gate step either", async () => {
  const ran = [];
  const result = await withLocalHeavySlot(heavySlotDecision({ env: gateGiven(), brokerHost: true }), (slot) => { ran.push(slot); return "done"; }, { acquire: () => { throw new Error("the slot was asked for"); } });
  assert.equal(result, "done");
  assert.deepEqual(ran, [null]);
  // The source: build-release decides once, from its own environment, and a skipped slot leaves no owner mark behind
  // for its children to inherit.
  const source = readFileSync(path.join(here, "build-release.mjs"), "utf8");
  assert.match(source, /const \{ decision: heavyDecision, slot: runSlot \} = acquireRunHeavySlot\(\{ env: process\.env, brokerHost: brokerManagedHost\(process\.env\) \}\);\n  heavyDecisionOfRun = heavyDecision;\n  if \(runSlot\) heavySlot = runSlot;\n  else if \(heavyDecision\.skipReason\) \{\n    delete env\.RIGHTSUITE_HEAVY_WORK_OWNER;/);
  assert.equal(source.split("acquireHeavyWorkSlot(").length - 1, 0, "build-release takes the slot only through the decision");
});

test("the cargo guard's heavy command runs as given under a gate step: no slot, and the gate's job count is not replaced", async () => {
  const calls = [];
  const run = async (command, argv, env, slot) => { calls.push({ command, argv, env, slot }); return 7; };
  const never = () => { throw new Error("the slot was asked for"); };
  const host = gateGiven({ CARGO_BUILD_JOBS: "12" });
  assert.equal(await runHeavyCommand(["--", "/toolchain/bin/cargo", "build", "--release"], { env: host, acquire: never, run }), 7);
  assert.deepEqual(calls, [{ command: "/toolchain/bin/cargo", argv: ["build", "--release"], env: host, slot: undefined }]);
  // Outside a gate step the slot is taken, held while the command runs, and given back; the command gets the owner mark.
  const order = [];
  const slot = { release: () => order.push("release") };
  const dev = outside();
  const code = await runHeavyCommand(["--", "cargo", "build"], { env: dev, acquire: () => { order.push("acquire"); return slot; }, run: async (command, argv, env, held) => { order.push("run"); assert.equal(held, slot); assert.equal(env.RIGHTSUITE_HEAVY_WORK_OWNER, "1"); assert.equal(env.CARGO_BUILD_JOBS, "2"); return 0; } });
  assert.equal(code, 0);
  assert.deepEqual(order, ["acquire", "run", "release"]);
  // An owner's child takes none, as before.
  calls.length = 0;
  await runHeavyCommand(["--", "cargo", "build"], { env: { ...dev, RIGHTSUITE_HEAVY_WORK_OWNER: "1" }, acquire: never, run });
  assert.equal(calls.length, 1);
  // And through the guard itself, with nothing injected between it and the heavy command but the slot and the spawn.
  calls.length = 0;
  const viaGuard = await runCargoGuard(["build", "--release"], {
    env: host, policyOptions: { exists: () => false }, resolveCargo: () => "/toolchain/bin/cargo", resolveRustc: () => "/toolchain/bin/rustc",
    runHeavy: (argv, options) => runHeavyCommand(argv, { ...options, acquire: never, run }), isBrokerHost: () => true,
  });
  assert.equal(viaGuard, 7);
  assert.equal(calls.length, 1);
  assert.equal(calls[0].command, "/toolchain/bin/cargo");
  assert.equal(calls[0].env.CARGO_BUILD_JOBS, "12");
  assert.equal(calls[0].env.RUSTC_WRAPPER, host.RUSTC_WRAPPER);
});

// The reviewer's nit on rightkit#2273 (bogusyogi/orthic#36, 7642183787): two things the follow-ups left as they are.
// They are stated in the CHANGELOG, and held here so that changing either is a decision and not an accident.
test("stated, not changed: a gate step's build keeps the gate's job count, and gets 2 and 2 when the gate gave none", () => {
  const given = heavyCommandEnvironment(gateGiven({ CARGO_BUILD_JOBS: "12", RUST_TEST_THREADS: "5" }));
  assert.equal(given.CARGO_BUILD_JOBS, "12");
  assert.equal(given.RUST_TEST_THREADS, "5");
  const none = heavyCommandEnvironment(gateGiven());
  assert.equal(none.CARGO_BUILD_JOBS, "2");
  assert.equal(none.RUST_TEST_THREADS, "2");
  // The gate's own names pass through untouched.
  for (const name of ["GATE_COMMIT", "GATE_WORKSPACE", "CARGO_TARGET_DIR", "RUSTC_WRAPPER"]) assert.equal(none[name], gateGiven()[name]);
  // build-release.mjs builds its environment through it, under a gate step as outside one.
  assert.match(readFileSync(path.join(here, "build-release.mjs"), "utf8"), /const baseEnv = macosCodesignEnvironment\(\{\n {4}\.\.\.heavyCommandEnvironment\(process\.env\),\n/);
});

test("stated, not changed: on a host with the old broker the cache commands are skipped, and under a gate step they are not", async () => {
  const cacheRoot = mkdtempSync(path.join(os.tmpdir(), "rk-gate-step-cache-"));
  try {
    const oldBroker = { RUSTRIGHT_BUILD_BROKER_SOCKET: "/tmp/rustright-broker.sock", RIGHT_RELEASE_PLATFORM: "linux", RIGHT_RELEASE_CACHE_ROOT: cacheRoot };
    // The machine's own answer, for a Mac that has nothing of the old broker on disk but its socket name.
    const isBrokerHost = (env) => brokerManagedHost(env, "darwin", () => false);
    const quiet = { stdout: () => {}, stderr: () => {}, isBrokerHost };
    for (const command of ["status", "prune"]) {
      const skipped = await runCacheCommand([command, "--json"], { env: { ...outside(), ...oldBroker }, ...quiet });
      assert.deepEqual({ skipped: skipped.skipped, brokerManaged: skipped.brokerManaged, cacheRoot: skipped.cacheRoot }, { skipped: true, brokerManaged: true, cacheRoot: null }, command);
      const ran = await runCacheCommand([command, "--json"], { env: { ...gateGiven(), ...oldBroker }, ...quiet });
      assert.equal(ran.skipped, undefined, `${command}: not skipped under a gate step`);
      assert.equal(ran.brokerManaged, undefined);
      assert.equal(ran.command, command);
    }
    // Prune is a dry run unless told to apply, so nothing here deleted anything.
    const prune = await runCacheCommand(["prune", "--json"], { env: { ...gateGiven(), ...oldBroker }, ...quiet });
    assert.equal(prune.dryRun, true);
    assert.deepEqual(prune.removedIds, []);
  } finally {
    rmSync(cacheRoot, { recursive: true, force: true });
  }
});

test("the gate-step signal is described as what it is: a scheduling bypass by hand, not a security boundary", () => {
  const header = readFileSync(path.join(here, "gate-step-env.mjs"), "utf8").split("\n/** ")[0];
  assert.ok(!/admits nothing/i.test(header), "the old claim is gone");
  for (const said of ["not a security boundary", "requires no sccache", "legacy cache mode", "no heavy-work slot", "old broker", "scheduling bypass"]) assert.ok(header.includes(said), said);
});
