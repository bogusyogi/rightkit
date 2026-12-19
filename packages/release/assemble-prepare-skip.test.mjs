import assert from "node:assert/strict";
import path from "node:path";
import test from "node:test";
import { gateStagedSkip, runPrepare } from "./assemble-app-command.mjs";

const root = path.resolve("assemble-skip-root");
const triple = "x86_64-pc-windows-msvc";
const real = (p) => path.resolve(p);
const spec = {
  prepare: {
    release: [
      { cmd: "pnpm", args: ["install", "--frozen-lockfile"] },
      { cmd: "right-release", args: ["web-build", "--config", "right-release.config.json"] },
      { cmd: "right-release", args: ["stage-sidecar", "--target", "host"] },
      { cmd: "pnpm", args: ["run", "other"] },
    ],
  },
};

function prepare(env, specOverride = spec) {
  const ran = [];
  const logs = [];
  runPrepare({
    root, spec: specOverride, env,
    run: (command, args) => { ran.push([command, ...args].join(" ")); return { status: 0 }; },
    resolveCommand: (cmd, args) => ({ command: cmd, args }),
    door: () => ({}),
    log: (line) => logs.push(line),
    real, hostTriple: () => triple,
  });
  return { ran, logs };
}

test("runPrepare runs every step when the gate staged nothing", () => {
  const { ran } = prepare({});
  assert.equal(ran.length, 4);
});

test("runPrepare skips install, web-build and stage-sidecar the gate already did for this root and target", () => {
  const { ran, logs } = prepare({ RK_GATE_DEPS_INSTALLED: root, RK_GATE_WEB_BUILT: root, RK_GATE_SIDECARS_STAGED: root, RK_GATE_SIDECARS_TARGET: triple });
  assert.deepEqual(ran, ["pnpm run other"]);
  assert.equal(logs.filter((line) => /skipped; the gate already did/.test(line)).length, 3);
});

test("a marker for another root or another target never skips", () => {
  const other = path.resolve("elsewhere");
  assert.equal(prepare({ RK_GATE_DEPS_INSTALLED: other, RK_GATE_WEB_BUILT: other, RK_GATE_SIDECARS_STAGED: other, RK_GATE_SIDECARS_TARGET: triple }).ran.length, 4);
  const wrongTarget = prepare({ RK_GATE_SIDECARS_STAGED: root, RK_GATE_SIDECARS_TARGET: "aarch64-apple-darwin" });
  assert.equal(wrongTarget.ran.length, 4, "sidecars staged for another triple are not reused");
  assert.equal(prepare({ RK_GATE_SIDECARS_STAGED: root }).ran.length, 4, "no recorded target: stage again");
});

test("gateStagedSkip: explicit target, host and package; install covers a workspace subdirectory", () => {
  const env = { RK_GATE_SIDECARS_STAGED: root, RK_GATE_SIDECARS_TARGET: triple };
  const sidecar = (args, e = env) => gateStagedSkip({ command: { cmd: "right-release", args }, args, cwd: root, env: e, real, hostTriple: () => triple });
  assert.equal(sidecar(["stage-sidecar", "--target", triple]), "stage-sidecar");
  assert.equal(sidecar(["stage-sidecar", "--target", "host"]), "stage-sidecar");
  assert.equal(sidecar(["stage-sidecar"]), "stage-sidecar");
  assert.equal(sidecar(["stage-sidecar", "--target", "package"]), null);
  assert.equal(sidecar(["stage-sidecar", "--target", "aarch64-apple-darwin"]), null);
  const exec = ["exec", "right-release", "web-build"];
  assert.equal(gateStagedSkip({ command: { cmd: "pnpm", args: exec }, args: exec, cwd: root, env: { RK_GATE_WEB_BUILT: root }, real }), "web-build");
  const sub = path.join(root, "apps", "x");
  assert.equal(gateStagedSkip({ command: { cmd: "pnpm", args: ["install"] }, args: ["install"], cwd: sub, env: { RK_GATE_DEPS_INSTALLED: root }, real }), "install");
  assert.equal(gateStagedSkip({ command: { cmd: "pnpm", args: ["install"] }, args: ["install"], cwd: root, env: { RK_GATE_DEPS_INSTALLED: sub }, real }), null);
  const dirForm = ["--dir", path.basename(sub), "install", "--frozen-lockfile"];
  assert.equal(gateStagedSkip({ command: { cmd: "pnpm", args: dirForm }, args: dirForm, cwd: root, env: { RK_GATE_DEPS_INSTALLED: root }, real }), "install", "pnpm --dir <app> install is the same install");
  assert.equal(gateStagedSkip({ command: { cmd: "pnpm", args: dirForm }, args: dirForm, cwd: root, env: {}, real }), null, "and still runs when the gate installed nothing");
  assert.equal(gateStagedSkip({ command: { cmd: "pnpm", args: ["--dir", "elsewhere", "install"] }, args: ["--dir", "elsewhere", "install"], cwd: root, env: { RK_GATE_DEPS_INSTALLED: sub }, real }), null, "a different directory is not covered by an install of the subfolder");
});

// Prana 0.6.114 on the Dell: "prepare command failed (spawnSync pnpm ENOENT)". Windows has pnpm.cmd, not pnpm.exe, and the
// step was spawned without a shell.
test("on Windows a prepare pnpm step runs as pnpm itself does, or through a shell, never as a bare pnpm without one", () => {
  const launches = (env) => {
    const ran = [];
    runPrepare({
      root, spec: { ...spec, prepare: { release: [{ cmd: "pnpm", args: ["--dir", "hub", "install", "--frozen-lockfile"] }] } }, env,
      run: (command, args, opts) => { ran.push({ command, args, shell: opts.shell }); return { status: 0 }; },
      resolveCommand: (cmd, args) => ({ command: cmd, args }), door: (command, args) => ({ command, args }),
      log: () => {}, real, hostTriple: () => triple, platform: "win32",
    });
    return ran;
  };
  const native = "C:\\pnpm\\pnpm.exe";
  assert.deepEqual(launches({ npm_execpath: native }), [{ command: native, args: ["--dir", "hub", "install", "--frozen-lockfile"], shell: false }]);
  assert.deepEqual(launches({}), [{ command: "pnpm", args: ["--dir", "hub", "install", "--frozen-lockfile"], shell: true }]);
  for (const r of [...launches({ npm_execpath: native }), ...launches({})]) assert.ok(r.command !== "pnpm" || r.shell === true, "a bare pnpm never runs without a shell");
});
