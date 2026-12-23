// L206: the packaged launcher (bin/rightkit-gate.mjs) is run as a process. Only the gate that the hosted pipeline built
// under RUNNER_TEMP/gate-bin is started; every other RK_GATE is refused with the gate never started. The gate here is
// a small stand-in program that records each call, so what is observed is which binary the launcher hands over to.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { GATE_COMMIT, MIN_GATE_VERSION } from "../../../packages/release/gate/gate-pin.mjs";

const launcher = fileURLToPath(new URL("../../../packages/release/bin/rightkit-gate.mjs", import.meta.url));

function fixture(t) {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-ssot-")));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const repo = path.join(dir, "app");
  fs.mkdirSync(repo);
  const git = (...args) => execFileSync("git", args, { cwd: repo, env: { PATH: process.env.PATH, HOME: dir, GIT_CONFIG_NOSYSTEM: "1", GIT_CONFIG_GLOBAL: os.devNull } });
  git("init", "-q");
  fs.writeFileSync(path.join(repo, "a.txt"), "a\n");
  git("add", ".");
  git("-c", "user.name=Acceptance", "-c", "user.email=gate@example.invalid", "commit", "-qm", "input");
  const witness = path.join(dir, "witness.log");
  const stand = (folder) => {
    fs.mkdirSync(folder, { recursive: true });
    const file = path.join(folder, "gate");
    fs.writeFileSync(file, `#!/bin/sh\necho "$@" >> '${witness}'\nif [ "$1" = version ]; then echo "simple-gate ${MIN_GATE_VERSION} ${GATE_COMMIT}"; exit 0; fi\necho '{"status":"fail"}'\nexit 1\n`, { mode: 0o755 });
    return file;
  };
  const run = (env) => spawnSync(process.execPath, [launcher, "--to", "ci-only", "--repo", repo], {
    cwd: repo, encoding: "utf8", timeout: 30000,
    env: { PATH: process.env.PATH, HOME: dir, ...env },
  });
  const calls = () => (fs.existsSync(witness) ? fs.readFileSync(witness, "utf8").trim().split("\n") : []);
  return { dir, stand, run, calls };
}

test("L206 the launcher starts only the gate built under RUNNER_TEMP/gate-bin and refuses every other override", (t) => {
  const { dir, stand, run, calls } = fixture(t);
  const temp = path.join(dir, "runner-tmp");
  const built = stand(path.join(temp, "gate-bin"));
  const hosted = { GITHUB_ACTIONS: "true", GATE_HOME: path.join(dir, "gate-home"), RUNNER_TEMP: temp };

  // Good control: the gate the pipeline built is asked its version, found to be the pinned commit and run.
  const good = run({ ...hosted, RK_GATE: built });
  assert.ifError(good.error);
  assert.deepEqual(calls().slice(0, 1), ["version"], good.stdout + good.stderr);
  assert.ok(calls().length >= 2 && calls()[1].startsWith("remote"), "the pinned gate was not run: " + calls().join(" | "));
  assert.match(good.stderr + good.stdout, new RegExp(`the RustRight gate: commit ${GATE_COMMIT}`));
  fs.rmSync(path.join(dir, "witness.log"));

  // Defect arms: each is exit 2 with its own sentence, and no gate is started, not even for its version.
  const other = stand(path.join(temp, "other"));
  const deeper = stand(path.join(temp, "gate-bin", "sub"));
  const arms = [
    ["a gate outside gate-bin", { ...hosted, RK_GATE: other }, /is not under RUNNER_TEMP\/gate-bin/],
    ["a deeper folder of gate-bin", { ...hosted, RK_GATE: deeper }, /is not under RUNNER_TEMP\/gate-bin/],
    ["no RUNNER_TEMP", { ...hosted, RUNNER_TEMP: "", RK_GATE: built }, /is not under RUNNER_TEMP\/gate-bin/],
    ["a local host (not hosted CI)", { ...hosted, GITHUB_ACTIONS: "", RK_GATE: built }, /RK_GATE is not honoured on a managed host/],
    ["hosted CI without GATE_HOME", { ...hosted, GATE_HOME: "", RK_GATE: built }, /RK_GATE is not honoured on a managed host/],
  ];
  for (const [name, env, said] of arms) {
    const r = run(env);
    assert.ifError(r.error);
    assert.equal(r.status, 2, name + "\n" + r.stdout + r.stderr);
    assert.match(r.stderr, said, name);
    assert.deepEqual(calls(), [], name + ": a gate was started");
  }
});
