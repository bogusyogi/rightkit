// What is left of the dev module's tests after `right-release dev` was removed (development.mjs, 2eee8e4d3): command
// resolution (command-resolve.mjs) and the managed run lease (managed-cargo.mjs).
import assert from "node:assert/strict";
import { existsSync, mkdtempSync, mkdirSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { resolveCommand, resolvePnpmCli } from "./command-resolve.mjs";

function temp() { return mkdtempSync(path.join(os.tmpdir(), "rightkit-dev-test-")); }

test("Windows pnpm command resolves to its JavaScript CLI and node uses current runtime", () => {
  const pnpm = resolveCommand("pnpm", ["exec", "node", "-e", "console.log('x')"], { root: process.cwd() });
  assert.equal(pnpm.command, process.execPath);
  assert.match(pnpm.args[0], /pnpm\.(?:js|cjs|mjs)$/i);
  assert.equal(resolveCommand("node", ["--version"]).command, process.execPath);
});

test("pnpm resolver follows a Unix PATH symlink to its JavaScript CLI", { skip: process.platform === "win32" }, () => {
  const root = temp();
  try {
    const bin = path.join(root, "bin");
    const entry = path.join(root, "global", "node_modules", "pnpm", "bin", "pnpm.mjs");
    mkdirSync(bin, { recursive: true });
    mkdirSync(path.dirname(entry), { recursive: true });
    writeFileSync(entry, "// fixture\n");
    symlinkSync(entry, path.join(bin, "pnpm"));
    const wrapper = path.join(root, "wrapper-pnpm");
    writeFileSync(wrapper, "#!/bin/sh\nexit 1\n");
    assert.equal(resolvePnpmCli({ root, env: { PATH: bin, npm_execpath: wrapper } }), realpathSync(entry));
  } finally { rmSync(root, { recursive: true, force: true }); }
});

test("managed run lease is written under the managed root and removed on release", async () => {
  const { acquireManagedRunLease } = await import("./managed-cargo.mjs");
  const managed = temp();
  try {
    const client = path.join(managed, "runtime-current", "rustright");
    mkdirSync(path.dirname(client), { recursive: true }); writeFileSync(client, "");
    // A broker-managed host (Mac); Linux never finds a broker client and writes no lease (managed-cargo directPlatform, joint plan step 4).
    assert.equal(acquireManagedRunLease({ command: "right-release dev", env: { RIGHTKIT_MANAGED_ROOT: managed }, platform: "linux", pid: 4242 }).path, null);
    const lease = acquireManagedRunLease({ command: "right-release dev --platform win", env: { RIGHTKIT_MANAGED_ROOT: managed, HOME: managed }, platform: "darwin", pid: 4242 });
    assert.equal(path.dirname(lease.path), path.join(managed, "rightkit-build-control", "global", "runs"));
    assert.equal(JSON.parse(readFileSync(lease.path, "utf8")).pid, 4242);
    lease.release(); assert.equal(existsSync(lease.path), false);
    assert.equal(acquireManagedRunLease({ env: {}, platform: "linux" }).path, null);
  } finally { rmSync(managed, { recursive: true, force: true }); }
});

test("a dev step naming right-release runs the door's own cli, also through `pnpm exec right-release` and `pnpm right-release` (HeardRight G5 follow-up)", () => {
  const own = path.join(path.dirname(fileURLToPath(import.meta.url)), "cli", "right-release.mjs");
  assert.deepEqual(resolveCommand("right-release", ["web-build", "--config", "x"], { root: process.cwd() }), { command: process.execPath, args: [own, "web-build", "--config", "x"] });
  assert.deepEqual(resolveCommand("pnpm", ["exec", "right-release", "stage-sidecar", "--target", "t"], { root: process.cwd() }), { command: process.execPath, args: [own, "stage-sidecar", "--target", "t"] });
  assert.deepEqual(resolveCommand("pnpm", ["right-release", "web-build"], { root: process.cwd() }), { command: process.execPath, args: [own, "web-build"] });
  assert.equal(resolveCommand("pnpm", ["exec", "tauri", "build"], { root: process.cwd() }).args[0].endsWith("pnpm.cjs") || resolveCommand("pnpm", ["exec", "tauri", "build"], { root: process.cwd() }).args[0].endsWith("pnpm.mjs"), true, "other pnpm steps still run pnpm");
});

test("data: inside a gate run outside the broker by exception, `rustright cargo|rustc` resolves to the real tool on the Mac", () => {
  const env = { RIGHTKIT_GATE_NO_BROKER: "adrian-2026-10-31-hr-blockers", RK_GATE_RUN: "run-1", PATH: "/usr/bin" };
  assert.equal(resolveCommand("rustright", ["rustc", "-vV"], { env, platform: "darwin" }).command, "rustc");
  assert.equal(resolveCommand("rustright", ["cargo", "build"], { env, platform: "darwin" }).command, "cargo");
  assert.throws(() => resolveCommand("rustright", ["storage", "gc"], { env, platform: "darwin" }), /no direct form/);
});
