import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import {
  buildEnvName,
  buildEnvNameFor,
  fileScanCache,
  inheritedEnvDigest,
  inheritedEnvShape,
  runScans,
} from "./deterministic-scans.mjs";
import { openClassAHistory, openClassBHistory } from "./class-a-cache-history.mjs";
import {
  pnpmConfigIdentity,
  pnpmVersionAnswer,
  preparationInputComponents,
} from "./snapshot-dependency-reuse.mjs";

function makeTempDir(t, prefix) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}

test("RUSTRIGHT_* and PKG_CONFIG_PATH/PKG_CONFIG_LIBDIR are excluded from row env keys while RUSTC_*/RUSTUP_*/RUSTFLAGS stay included", () => {
  for (const name of [
    "RUSTRIGHT_CALLING_GATE",
    "RUSTRIGHT_GATE_COMMIT",
    "RUSTRIGHT_CLASS_A",
    "RUSTRIGHT_OPERATION_DEADLINE_MS",
    "RUSTRIGHT_GATE_LOCK_FILE",
    "RUSTRIGHT_QUIET_LEASE",
    "RUSTRIGHT_ANY_FUTURE_VAR",
    "PKG_CONFIG_PATH",
    "PKG_CONFIG_LIBDIR",
    "RUST_LOG",
    "RUST_BACKTRACE",
    "RUST_TEST_THREADS",
  ]) {
    assert.equal(buildEnvName(name), false, `${name} must be excluded from buildEnvName`);
    assert.equal(buildEnvNameFor("cargo")(name), false, `${name} must be excluded from cargo env`);
    assert.equal(buildEnvNameFor("node")(name), false, `${name} must be excluded from node env`);
  }

  for (const name of ["RUSTFLAGS", "RUSTDOCFLAGS", "RUSTC", "RUSTC_WRAPPER", "RUSTUP_TOOLCHAIN", "RUSTUP_HOME", "CARGO_INCREMENTAL"]) {
    assert.equal(buildEnvName(name), true, `${name} must remain included in buildEnvName`);
    assert.equal(buildEnvNameFor("cargo")(name), true, `${name} must remain included in cargo env`);
    assert.equal(buildEnvNameFor("node")(name), true, `${name} must remain included in node env`);
  }
});

test("cross-gate RUSTRIGHT_CALLING_GATE and PKG_CONFIG_PATH/LIBDIR produce identical scanCacheKey & reuse results for Cargo and Node Class A & B rows", async (t) => {
  const root = makeTempDir(t, "rk-cross-gate-keys-");
  const repo = path.join(root, "repo");
  const storeDir = path.join(root, "cache");
  const historyRoot = path.join(root, "history");
  fs.mkdirSync(repo, { recursive: true });
  fs.writeFileSync(path.join(repo, "Cargo.toml"), '[package]\nname = "demo"\nversion = "0.1.0"\n');
  fs.writeFileSync(path.join(repo, "entry.mjs"), "export const ok = true;\n");

  const dispatches = [];
  const spawn = async (cmd, args) => {
    if (args.includes("--version")) {
      return { status: 0, signal: null, stdout: cmd === "cargo" ? "cargo 1.98.0 (test)\n" : "v22.0.0\n", stderr: "" };
    }
    dispatches.push({ cmd, args: [...args] });
    return { status: 0, signal: null, stdout: "", stderr: "" };
  };

  const disk = fileScanCache(storeDir);
  const cache = { ...disk, digest: (scan) => `input-digest:${scan.id}` };

  const scans = [
    { id: "cargo-a", class: "A", root: "content", cwd: ".", tool: "cargo", args: ["metadata", "--no-deps"], command: "cargo metadata --no-deps" },
    { id: "node-a", class: "A", root: "content", cwd: ".", tool: "node", args: ["--check", "entry.mjs"], command: "node --check entry.mjs" },
    { id: "check:demo", class: "B", root: "content", cwd: ".", tool: "cargo", args: ["check", "-p", "demo", "--locked"], command: "cargo check -p demo --locked" },
    { id: "test:npm:demo", class: "B", root: "content", cwd: ".", tool: "node", args: ["--eval", "0"], command: "node --eval 0" },
  ];
  const plan = { roots: { contentRoot: repo, liveRoot: repo }, scans };

  const baseEnv = { PATH: process.env.PATH ?? "", CARGO_HOME: path.join(root, "cargo-home"), RUSTFLAGS: "-D warnings" };
  const gateAEnv = {
    ...baseEnv,
    RUSTRIGHT_CALLING_GATE: path.join(root, "sealed-gate-a", "bin", "rightkit-gate.mjs"),
    RUSTRIGHT_GATE_COMMIT: "a".repeat(40),
    RUSTRIGHT_CLASS_A: path.join(root, "verdicts-a.json"),
    RUSTRIGHT_OPERATION_DEADLINE_MS: "60000",
    RUSTRIGHT_GATE_LOCK_FILE: path.join(root, "gate-a.lock"),
    PKG_CONFIG_PATH: path.join(root, "shell-a", "pkgconfig"),
    PKG_CONFIG_LIBDIR: path.join(root, "shell-a", "lib", "pkgconfig"),
  };
  const gateBEnv = {
    ...baseEnv,
    RUSTRIGHT_CALLING_GATE: path.join(root, "sealed-gate-b", "bin", "rightkit-gate.mjs"),
    RUSTRIGHT_GATE_COMMIT: "b".repeat(40),
    RUSTRIGHT_CLASS_A: path.join(root, "verdicts-b.json"),
    RUSTRIGHT_OPERATION_DEADLINE_MS: "120000",
    RUSTRIGHT_GATE_LOCK_FILE: path.join(root, "gate-b.lock"),
    PKG_CONFIG_PATH: path.join(root, "shell-b", "pkgconfig"),
    PKG_CONFIG_LIBDIR: path.join(root, "shell-b", "lib", "pkgconfig"),
  };

  for (const tool of ["cargo", "node", null]) {
    assert.equal(inheritedEnvDigest(gateAEnv, tool), inheritedEnvDigest(gateBEnv, tool));
    assert.deepEqual(inheritedEnvShape(gateAEnv, tool), inheritedEnvShape(gateBEnv, tool));
  }

  const histA1 = openClassAHistory({ historyRoot, storeDir });
  const histB1 = openClassBHistory({ historyRoot, storeDir });
  const resA = await runScans(plan, {
    classes: ["A", "B"],
    env: gateAEnv,
    spawn,
    cache,
    classACacheForecast: histA1.forecast,
    classBCacheForecast: histB1.forecast,
  });
  assert.equal(resA.ok, true);
  assert.deepEqual(resA.classACacheDecision.dispatchedRows, ["cargo-a", "node-a"]);
  assert.deepEqual(resA.classBCacheDecision.dispatchedRows, ["check:demo", "test:npm:demo"]);
  assert.equal(dispatches.length, 4);
  histA1.record(resA.classACacheDecision);
  histB1.record(resA.classBCacheDecision);

  const histA2 = openClassAHistory({ historyRoot, storeDir });
  const histB2 = openClassBHistory({ historyRoot, storeDir });
  const resB = await runScans(plan, {
    classes: ["A", "B"],
    env: gateBEnv,
    spawn,
    cache,
    classACacheForecast: histA2.forecast,
    classBCacheForecast: histB2.forecast,
  });
  assert.equal(resB.ok, true);
  assert.deepEqual(
    resB.classACacheDecision.fingerprints.map((f) => f.key),
    resA.classACacheDecision.fingerprints.map((f) => f.key),
  );
  assert.deepEqual(
    resB.classBCacheDecision.fingerprints.map((f) => f.key),
    resA.classBCacheDecision.fingerprints.map((f) => f.key),
  );
  assert.deepEqual(resB.classACacheDecision.dispatchedRows, []);
  assert.deepEqual(resB.classBCacheDecision.dispatchedRows, []);
  assert.deepEqual(resB.cacheHits, ["cargo-a", "check:demo", "node-a", "test:npm:demo"]);
  assert.equal(dispatches.length, 4);
});

test("snapshot-dependency-reuse ignores RUSTRIGHT_* and PKG_CONFIG_PATH/LIBDIR across pnpmVersionAnswer, pnpmConfigIdentity & preparationInputComponents", (t) => {
  const dir = makeTempDir(t, "rk-reuse-env-");
  const user = path.join(dir, "user.npmrc");
  const global = path.join(dir, "global.npmrc");
  fs.writeFileSync(user, "registry=https://registry.npmjs.org/\n");
  fs.writeFileSync(global, "");

  const base = {
    PATH: process.env.PATH ?? "",
    USERPROFILE: dir,
    HOME: dir,
    NODE_OPTIONS: "--max-old-space-size=4096",
  };
  const envA = {
    ...base,
    RUSTRIGHT_CALLING_GATE: "/gate-a/bin/rightkit-gate.mjs",
    RUSTRIGHT_OPERATION_DEADLINE_MS: "1000",
    PKG_CONFIG_PATH: "/pkg-a",
    PKG_CONFIG_LIBDIR: "/lib-a",
  };
  const envB = {
    ...base,
    RUSTRIGHT_CALLING_GATE: "/gate-b/bin/rightkit-gate.mjs",
    RUSTRIGHT_OPERATION_DEADLINE_MS: "2000",
    PKG_CONFIG_PATH: "/pkg-b",
    PKG_CONFIG_LIBDIR: "/lib-b",
  };

  assert.deepEqual(
    preparationInputComponents({ source: "tree", toolchain: "tool", config: "cfg", store: "store", env: envA }),
    preparationInputComponents({ source: "tree", toolchain: "tool", config: "cfg", store: "store", env: envB }),
  );

  let configSpawns = 0;
  const configSpawn = (_cmd, args) => {
    configSpawns += 1;
    const sub = args.slice(1).join(" ");
    return { status: 0, stdout: sub === "list --json" ? '{"k":"v"}' : sub === "get userconfig" ? user : global };
  };
  const cfgA = pnpmConfigIdentity({ dir, env: envA, spawn: configSpawn });
  const cfgB = pnpmConfigIdentity({ dir, env: envB, spawn: configSpawn });
  assert.equal(cfgA, cfgB);
  assert.equal(configSpawns, 3, "changing only RUSTRIGHT_* and PKG_CONFIG_* must hit memoized pnpmConfigIdentity");

  const kept = new Map();
  const ask = (req) => {
    if (req.op === "answer-put") {
      kept.set(req.key, req.value);
      return { ok: true };
    }
    if (req.op === "answer-get") return { ok: true, value: kept.get(req.key) ?? null };
    return null;
  };
  let versionCalls = 0;
  const vA = pnpmVersionAnswer({ cwd: dir, env: envA, remember: true, run: () => { versionCalls += 1; return "10.0.0"; }, ask });
  const vB = pnpmVersionAnswer({ cwd: dir, env: envB, remember: true, run: () => { versionCalls += 1; return "10.0.0"; }, ask });
  assert.equal(vA, "10.0.0");
  assert.equal(vB, "10.0.0");
  if (kept.size > 0) {
    assert.equal(versionCalls, 1, "changing only RUSTRIGHT_* and PKG_CONFIG_* must reuse pnpmVersionAnswer");
  }
});

test("forecast() returns expected:'hit' on non-input key drift (inheritedEnv or toolVersion) and admission stops before dispatch (RK_CACHE_DIVERGENCE)", async (t) => {
  const root = makeTempDir(t, "rk-forecast-drift-");
  const repo = path.join(root, "repo");
  const storeDir = path.join(root, "cache");
  const historyRoot = path.join(root, "history");
  fs.mkdirSync(repo, { recursive: true });
  fs.writeFileSync(path.join(repo, "entry.mjs"), "export const ok = true;\n");

  let nodeVersion = "v22.0.0";
  let dispatches = 0;
  const spawn = async (_cmd, args) => {
    if (args.includes("--version")) return { status: 0, signal: null, stdout: `${nodeVersion}\n`, stderr: "" };
    dispatches += 1;
    return { status: 0, signal: null, stdout: "", stderr: "" };
  };

  const disk = fileScanCache(storeDir);
  let inputVersion = "v1";
  const cache = { ...disk, digest: (scan) => JSON.stringify({ id: scan.id, files: [["entry.mjs", inputVersion]] }) };
  const scans = [
    { id: "node-a", class: "A", root: "content", cwd: ".", tool: "node", args: ["--check", "entry.mjs"], command: "node --check entry.mjs" },
    { id: "node-b", class: "B", root: "content", cwd: ".", tool: "node", args: ["--eval", "0"], command: "node --eval 0" },
  ];
  const plan = { roots: { contentRoot: repo, liveRoot: repo }, scans };

  const hA0 = openClassAHistory({ historyRoot, storeDir });
  const hB0 = openClassBHistory({ historyRoot, storeDir });
  const seed = await runScans(plan, {
    classes: ["A", "B"],
    env: { PATH: process.env.PATH ?? "", NODE_OPTIONS: "--no-warnings" },
    spawn,
    cache,
    classACacheForecast: hA0.forecast,
    classBCacheForecast: hB0.forecast,
  });
  assert.equal(seed.ok, true);
  assert.equal(dispatches, 2);
  hA0.record(seed.classACacheDecision);
  hB0.record(seed.classBCacheDecision);

  const hA1 = openClassAHistory({ historyRoot, storeDir });
  const driftedEnv = await runScans(plan, {
    classes: ["A"],
    env: { PATH: process.env.PATH ?? "", NODE_OPTIONS: "--max-old-space-size=2048" },
    spawn,
    cache,
    classACacheForecast: hA1.forecast,
  });
  assert.equal(driftedEnv.ok, false);
  assert.equal(driftedEnv.classACacheDecision.forecast[0].expected, "hit");
  assert.ok(driftedEnv.classACacheDecision.forecast[0].unexpectedDrift);
  assert.equal(driftedEnv.classACacheDecision.mismatches.length, 1);
  assert.equal(driftedEnv.classACacheDecision.mismatches[0].id, "node-a");
  assert.equal(driftedEnv.classACacheDecision.mismatches[0].expected, "hit");
  assert.equal(driftedEnv.classACacheDecision.mismatches[0].actual, "run");
  assert.deepEqual(driftedEnv.classACacheDecision.dispatchedRows, []);
  assert.equal(driftedEnv.scans[0].code, "CLASS_A_CACHE_DISAGREEMENT");
  assert.equal(dispatches, 2, "must stop before dispatching Class A");

  nodeVersion = "v22.9.9";
  const hB1 = openClassBHistory({ historyRoot, storeDir });
  const driftedTool = await runScans(plan, {
    classes: ["B"],
    classAEarlier: true,
    env: { PATH: process.env.PATH ?? "", NODE_OPTIONS: "--no-warnings" },
    spawn,
    cache,
    classBCacheForecast: hB1.forecast,
  });
  assert.equal(driftedTool.ok, false);
  assert.equal(driftedTool.classBCacheDecision.forecast[0].expected, "hit");
  assert.ok(driftedTool.classBCacheDecision.forecast[0].unexpectedDrift?.tool);
  assert.ok(driftedTool.classBCacheDecision.mismatches.length >= 1);
  assert.ok(driftedTool.classBCacheDecision.mismatches.every((m) => m.id === "node-b" && m.expected === "hit" && m.actual === "run"));
  assert.deepEqual(driftedTool.classBCacheDecision.dispatchedRows, []);
  assert.equal(driftedTool.scans[0].code, "CLASS_B_CACHE_DISAGREEMENT");
  assert.equal(dispatches, 2, "must stop before dispatching Class B");

  nodeVersion = "v22.0.0";
  const [fp] = seed.classBCacheDecision.fingerprints;
  const hBCheck = openClassBHistory({ historyRoot, storeDir });
  const [inputChangedForecast] = hBCheck.forecast([
    { ...fp, key: "f".repeat(64), inputs: JSON.stringify({ id: "node-b", files: [["entry.mjs", "v2"]] }) },
  ]);
  assert.equal(inputChangedForecast.expected, "run");
  const [cmdChangedForecast] = hBCheck.forecast([
    { ...fp, key: "e".repeat(64), command: "node --eval 1" },
  ]);
  assert.equal(cmdChangedForecast.expected, "run");
});

test("a pass stored under exactly the row's key with no history row is taken as a hit; a failure or another key still diverges (AA19)", async () => {
  const { classACacheMismatch } = await import("./deterministic-scans.mjs");
  const row = { id: "pnpm-lockfile", key: "a".repeat(64), failureKey: "b".repeat(64) };
  assert.equal(classACacheMismatch({ id: row.id, expected: "run" }, { id: row.id, actual: "hit", status: "pass", key: row.key }, row), null);
  assert.ok(classACacheMismatch({ id: row.id, expected: "run" }, { id: row.id, actual: "hit", status: "fail", key: row.failureKey }, row));
  assert.ok(classACacheMismatch({ id: row.id, expected: "run" }, { id: row.id, actual: "hit", status: "pass", key: "c".repeat(64) }, row));
  assert.ok(classACacheMismatch({ id: row.id, expected: "hit", status: "pass", key: row.key }, { id: row.id, actual: "run", key: row.key }, row));
});
