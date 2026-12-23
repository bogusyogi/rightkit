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
// A root with an installed pnpm CLI of its own, so resolution does not depend on the pnpm this computer has.
function pnpmRoot(t) {
  const root = temp();
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const bin = path.join(root, "node_modules", ".pnpm", "pnpm@11.0.0", "node_modules", "pnpm", "bin");
  mkdirSync(bin, { recursive: true });
  writeFileSync(path.join(bin, "pnpm.cjs"), "// fixture\n");
  return root;
}

test("Windows pnpm command resolves to its JavaScript CLI and node uses current runtime", (t) => {
  const pnpm = resolveCommand("pnpm", ["exec", "node", "-e", "console.log('x')"], { root: pnpmRoot(t) });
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
    assert.equal(path.dirname(lease.path), path.join(managed, "build-control", "global", "runs")); // leaf renamed by 4a566ab1f
    assert.equal(JSON.parse(readFileSync(lease.path, "utf8")).pid, 4242);
    lease.release(); assert.equal(existsSync(lease.path), false);
    assert.equal(acquireManagedRunLease({ env: {}, platform: "linux" }).path, null);
  } finally { rmSync(managed, { recursive: true, force: true }); }
});

test("a dev step naming right-release runs the door's own cli, also through `pnpm exec right-release` and `pnpm right-release` (HeardRight G5 follow-up)", (t) => {
  const own = path.join(path.dirname(fileURLToPath(import.meta.url)), "cli", "right-release.mjs");
  assert.deepEqual(resolveCommand("right-release", ["web-build", "--config", "x"], { root: process.cwd() }), { command: process.execPath, args: [own, "web-build", "--config", "x"] });
  assert.deepEqual(resolveCommand("pnpm", ["exec", "right-release", "stage-sidecar", "--target", "t"], { root: process.cwd() }), { command: process.execPath, args: [own, "stage-sidecar", "--target", "t"] });
  assert.deepEqual(resolveCommand("pnpm", ["right-release", "web-build"], { root: process.cwd() }), { command: process.execPath, args: [own, "web-build"] });
  assert.match(resolveCommand("pnpm", ["exec", "tauri", "build"], { root: pnpmRoot(t) }).args[0], /pnpm\.(?:cjs|mjs)$/, "other pnpm steps still run pnpm");
});

test("data: inside a gate run outside the broker by exception, `rustright cargo|rustc` resolves to the real tool on the Mac", () => {
  const env = { RIGHTKIT_GATE_NO_BROKER: "adrian-2026-10-31-hr-blockers", RK_GATE_RUN: "run-1", PATH: "/usr/bin" };
  assert.equal(resolveCommand("rustright", ["rustc", "-vV"], { env, platform: "darwin" }).command, "rustc");
  assert.equal(resolveCommand("rustright", ["cargo", "build"], { env, platform: "darwin" }).command, "cargo");
  assert.throws(() => resolveCommand("rustright", ["storage", "gc"], { env, platform: "darwin" }), /no direct form/);
});
