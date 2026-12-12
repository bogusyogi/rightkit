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
