import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { findLockroots, readPins, readSetupConfig, resolveNodeVersion, setup } from "./linux-setup.mjs";

const app = () => {
  const r = mkdtempSync(join(tmpdir(), "rk-ls-"));
  writeFileSync(join(r, "package.json"), JSON.stringify({ packageManager: "pnpm@11.25.0+sha512.abc", engines: { node: "26.8.x" } }));
  writeFileSync(join(r, "rust-toolchain.toml"), '[toolchain]\nchannel = "1.91.0"\n');
  writeFileSync(join(r, "pnpm-lock.yaml"), "");
  mkdirSync(join(r, "hub")); writeFileSync(join(r, "hub", "pnpm-lock.yaml"), "");
  mkdirSync(join(r, "node_modules", "x"), { recursive: true }); writeFileSync(join(r, "node_modules", "x", "pnpm-lock.yaml"), "");
  return r;
};

test("reads pins", () => {
  assert.deepEqual(readPins(app()), { node: "26.8.x", pnpm: "11.25.0", rust: "1.91.0" });
});
test("resolves node range to newest patch", () => {
  const idx = [{ version: "v26.8.2" }, { version: "v26.8.10" }, { version: "v26.9.0" }, { version: "v25.1.0" }];
  assert.equal(resolveNodeVersion("26.8.x", idx), "26.8.10");
  assert.equal(resolveNodeVersion("26.8.1", idx), "26.8.1");
});
test("finds lockroots outside node_modules", () => {
  assert.deepEqual(findLockroots(app()), [".", "hub"]);
});
test("setup is a no-op for installed tools and fetches each lockroot with a throwaway virtual store", () => {
  const root = app();
  const calls = [];
  const run = (cmd, args, o) => {
    calls.push({ cmd, args, cwd: o.cwd });
    if (cmd === "node") return { status: 0, stdout: "v26.8.3\n" };
    if (cmd === "pnpm" && args[0] === "--version") return { status: 0, stdout: "11.25.0\n" };
    if (cmd === "rustup" && args[0] === "--version") return { status: 0, stdout: "rustup 1.28\n" };
    return { status: 0, stdout: "" };
  };
  const r = setup({ root, home: root, run, fetchText: () => JSON.stringify([{ version: "v26.8.3" }]) });
  assert.deepEqual(r.lockroots, [".", "hub"]);
  const fetches = calls.filter((c) => c.cmd === "pnpm" && c.args[0] === "fetch");
  assert.equal(fetches.length, 2);
  for (const f of fetches) assert.ok(f.args.includes("--virtual-store-dir"));
  assert.ok(!calls.some((c) => c.cmd === "sh" || c.cmd === "bash" || c.cmd === "corepack"));
});
test("dry run lists install steps without running", () => {
  const r = setup({ root: app(), home: "/h", dryRun: true, run: () => assert.fail("ran"), fetchText: () => assert.fail("fetched") });
  assert.ok(r.steps.some((s) => s.includes("corepack prepare pnpm@11.25.0")));
  assert.ok(r.steps.some((s) => s.includes("rustup toolchain install")));
});

test("the corepack folder exists before corepack is enabled into it, and rustup may set up the shell's PATH", () => {
  const home = mkdtempSync(join(tmpdir(), "rk-ls-home-"));
  const bin = join(home, ".local", "bin");
  let present = null;
  let rustup = "";
  const run = (cmd, args) => {
    if (cmd === "corepack" && args[0] === "enable") present = existsSync(bin);
    if (cmd === "bash") rustup = args[1];
    if (cmd === "corepack" && args[0] === "--version") return { status: 0, stdout: "0.34.0\n" };
    return { status: 0, stdout: "" };
  };
  const root = app();
  writeFileSync(join(root, "package.json"), JSON.stringify({ packageManager: "pnpm@11.25.0" }));
  setup({ root, home, run, fetchText: () => assert.fail("fetched") });
  assert.equal(present, true);
  assert.match(rustup, /^set -o pipefail; .*rustup\.rs/);
  assert.doesNotMatch(rustup, /--no-modify-path/);
});

test("apt packages come first, through sudo only when not root, and an option is not a package", () => {
  const dry = (more) => setup({ root: app(), home: "/h", dryRun: true, run: () => ({ status: 0, stdout: "" }), fetchText: () => "[]", ...more }).steps;
  assert.equal(dry({ aptPackages: ["cmake", "g++"], uid: 1000 })[1], "sudo apt-get install -y --no-install-recommends cmake g++");
  assert.equal(dry({ aptPackages: ["cmake"], uid: 0 })[0], "apt-get update -y");
  assert.throws(() => dry({ aptPackages: ["-o"] }), /apt package/);
  assert.ok(dry({}).some((step) => step.includes("curl --proto '=https' --tlsv1.2")));
});
test("pins come from the package folder, and the config is closed", () => {
  const root = app();
  mkdirSync(join(root, "desk"));
  writeFileSync(join(root, "desk", "package.json"), JSON.stringify({ packageManager: "pnpm@12.0.0" }));
  const r = setup({ root, home: root, dryRun: true, packageDir: "desk", run: () => ({ status: 0, stdout: "" }), fetchText: () => "[]" });
  assert.equal(r.pins.pnpm, "12.0.0");
  assert.equal(r.pins.rust, "1.91.0");
  assert.deepEqual(readSetupConfig('{"apt":["cmake"],"systemNode":true}'), { packageDir: null, aptPackages: ["cmake"], systemNode: true, chromiumFrom: null, fetch: false });
  assert.equal(readSetupConfig('{"fetch":true}').fetch, true);
  const quiet = setup({ root, home: root, dryRun: true, ...readSetupConfig("{}"), run: () => ({ status: 0, stdout: "" }), fetchText: () => "[]" });
  assert.ok(!quiet.steps.some((step) => step.startsWith("pnpm fetch")));
  assert.throws(() => readSetupConfig('{"other":1}'), /unknown/);
});
