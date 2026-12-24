import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { spawn, spawnSync } from "./background-process.mjs";
import { GUEST_SCRIPTS, checkGuestValues, writeGuestScripts } from "./linux-guest.mjs";

const VALUES = Object.freeze({
  mark: "# tool-guest-managed",
  unit: "tool-engine.service",
  cli: "tool",
  tool: "helper",
  engine: "rkfix-engine",
  context: "context",
  dataDir: "rkfix",
  stateDir: "Vendor/Tool",
  tmpPrefix: "tool-guest",
  passPrefix: "tool-join",
  product: "Tool",
  owner: "Owner",
  approveNote: "Ask the owner to approve this guest.",
  revokeNote: "Ask the owner to revoke this guest.",
});

function scratch(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-guest-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  return root;
}

test("the guest scripts carry the app's names and leave no token", (t) => {
  const out = scratch(t);
  const written = writeGuestScripts({ values: VALUES, out });
  assert.deepEqual(written.map((file) => path.basename(file)), [...GUEST_SCRIPTS]);
  for (const file of written) {
    const text = fs.readFileSync(file, "utf8");
    assert.doesNotMatch(text, /@[A-Z_]+@/);
    assert.match(text, /^MARK='# tool-guest-managed'$/m);
  }
});

test("a value the scripts cannot carry, or an unknown one, is refused", () => {
  assert.throws(() => checkGuestValues({ ...VALUES, product: "Tool $(id)" }), /product/);
  assert.throws(() => checkGuestValues({ ...VALUES, extra: "x" }), /unknown value/);
});

function installed(t) {
  const root = scratch(t);
  const home = path.join(root, "home");
  const version = path.join(home, ".local", "share", VALUES.dataDir, "versions", "v1");
  fs.mkdirSync(version, { recursive: true });
  fs.mkdirSync(path.join(home, ".local", "bin"), { recursive: true });
  fs.writeFileSync(path.join(version, VALUES.cli), "#!/bin/sh\n");
  fs.symlinkSync(path.join(version, VALUES.cli), path.join(home, ".local", "bin", VALUES.cli));
  writeGuestScripts({ values: VALUES, out: root });
  const uninstall = () => spawnSync("sh", [path.join(root, "uninstall.sh")], { env: { PATH: process.env.PATH, HOME: home }, encoding: "utf8" });
  return { home, version, uninstall, data: path.join(home, ".local", "share", VALUES.dataDir), link: path.join(home, ".local", "bin", VALUES.cli) };
}

// The uninstaller proves the engine stopped from /proc, so these two run on Linux.
const linuxOnly = { skip: process.platform !== "linux" && "reads /proc" };

test("uninstall removes the install when no engine runs", linuxOnly, (t) => {
  const { uninstall, data, link } = installed(t);
  const result = uninstall();
  assert.equal(result.status, 0, result.stderr);
  assert.equal(fs.existsSync(data), false);
  assert.throws(() => fs.lstatSync(link));
});

test("uninstall removes nothing while an engine from the install still runs", linuxOnly, async (t) => {
  const { uninstall, version, data, link } = installed(t);
  const engine = path.join(version, VALUES.engine);
  fs.copyFileSync(process.execPath, engine);
  fs.chmodSync(engine, 0o755);
  const running = spawn(engine, ["-e", "setInterval(() => {}, 1000)"], { stdio: "ignore" });
  t.after(() => running.kill("SIGKILL"));
  await new Promise((resolve, reject) => running.once("spawn", resolve).once("error", reject));
  const result = uninstall();
  assert.equal(result.status, 1, result.stdout);
  assert.match(result.stderr, /Nothing was removed/);
  assert.equal(fs.existsSync(data), true);
  assert.equal(fs.lstatSync(link).isSymbolicLink(), true);
});
