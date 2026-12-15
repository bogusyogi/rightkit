// One invocation for all the SSOT-linked gate-module cases on this host.
// Use the exact gate the packaged entry just ran, including its commit stamp.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import path from "node:path";
import { engineCases, goPasses } from "../gate-regressions.mjs";

export function engineRegressions({ engine, gate, workspace }) {
  const cwd = path.join(workspace, "rustright/qualification-gate/src");
  const git = (...args) => execFileSync("git", args, { cwd, encoding: "utf8" }).trim();
  assert.equal(git("rev-parse", "HEAD"), engine, "foreign RustRight checkout");
  assert.equal(git("status", "--porcelain", "--untracked-files=no"), "", "modified RustRight checkout");
  const bin = path.dirname(gate);
  const exe = process.platform === "win32" ? ".exe" : "";
  const build = (name, ...args) => execFileSync("go", ["build", "-trimpath", "-buildvcs=false",
    "-o", path.join(bin, name + exe), ...args], { cwd, stdio: "inherit" });
  // RustRight's TestMain requires the version-change control and step witness
  // alongside the shared gate. It would otherwise build a second gate.
  build("gate-alt", "-ldflags", "-X main.version=9.9.9", ".");
  build("teststep", "./e2e/testdata/teststep/main.go");

  const expected = engineCases(process.platform);
  const packages = new Set();
  const names = [];
  for (const id of expected) {
    const [pkg, name] = id.split(":");
    packages.add(pkg.replace(/^gate/, "."));
    names.push(name);
  }
  // Run the machine-lock probe separately from the other packages' compiles.
  // The E2E harness still schedules its independent clients concurrently.
  const result = spawnSync("go", ["test", "-json", "-p=1", "-count=1", "-timeout=10m",
    "-run", "^(" + names.join("|") + ")$", ...packages], {
    cwd, env: { ...process.env, GATE_E2E_BINS: bin }, encoding: "utf8", maxBuffer: 32 << 20, windowsHide: true,
  });
  assert.ifError(result.error);
  const lines = result.stdout.split(/\r?\n/);
  try {
    assert.equal(result.status, 0, "RustRight regression command failed");
    const passed = goPasses(lines, expected);
    console.log("Passed", passed.length, "RustRight controls on", process.platform);
    return passed;
  } catch (error) {
    console.error(result.stderr, lines.filter(line => /"Action":"(fail|skip|build-fail)"/.test(line)).join("\n"),
      result.stdout.slice(-6000));
    throw error;
  }
}
