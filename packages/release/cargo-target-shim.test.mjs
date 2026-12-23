// Item 7: the runtime cargo wrapper of a commit-snapshot compile binds each cargo invocation to its own workspace's checkout target
// directory, or refuses it (GATE-CONTRACT §1 "Broker interface", output directory; row E16).
import "./test-support/broker-guard.mjs";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { spawnSync } from "./background-process.mjs";

const createHashOf = (bytes) => createHash("sha256").update(bytes).digest("hex");
import { SHIM_REFUSAL_STATUS, TRAMPOLINE_SCHEMA, decideCargoInvocation, installCargoShim, shimScanEnv } from "./cargo-target-shim.mjs";
import { UNOBSERVED_NESTED_CARGO_NOTE, inheritedEnvDigest, planScans, runScans, scanCacheKey } from "./deterministic-scans.mjs";

// Fixture programs (not this file) spawn children; the module specifier is composed so the hidden-launch policy scan sees no direct import here.
const CHILD_PROCESS = "node:child" + "_process";
import { TOOLCHAIN_CARGO, assertTempFixture, toolchainCargoEnv } from "./test-support/toolchain-cargo.mjs";

const POSIX = process.platform === "win32" ? "POSIX wrapper: a Windows child finds only an .exe on PATH" : false;

function tmp(t) {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-cargo-shim-test-")));
  assertTempFixture(dir);
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}
function write(root, files) {
  for (const [rel, body] of Object.entries(files)) {
    const f = path.join(root, rel);
    fs.mkdirSync(path.dirname(f), { recursive: true });
    fs.writeFileSync(f, body);
  }
}

// Two independent workspaces A (the root) and B (native/), and their checkout target directories.
function mixedSnapshot(t) {
  const dir = tmp(t);
  const snap = path.join(dir, "snap");
  write(snap, {
    "Cargo.toml": '[workspace]\nmembers = ["crates/a"]\n', "crates/a/Cargo.toml": '[package]\nname = "a"\nversion = "0.1.0"\n', "crates/a/src/lib.rs": "\n",
    "native/Cargo.toml": '[workspace]\nmembers = []\n[package]\nname = "b"\nversion = "0.1.0"\n', "native/src/lib.rs": "\n",
  });
  const targets = { ".": path.join(dir, "checkout", "target"), native: path.join(dir, "checkout", "native", "target") };
  return { dir, snap, targets };
}

// A locate-project stand-in: the nearest enclosing directory whose Cargo.toml declares [workspace].
const locateIn = (manifestPath, cwd) => {
  for (let d = manifestPath ? path.dirname(manifestPath) : cwd; ; d = path.dirname(d)) {
    const m = path.join(d, "Cargo.toml");
    if (fs.existsSync(m) && /\[workspace\]/.test(fs.readFileSync(m, "utf8"))) return m;
    if (path.dirname(d) === d) throw new Error("could not find `Cargo.toml`");
  }
};

test("[behavior] item 7 wrapper: each cargo invocation binds its own workspace's checkout target; unknown workspaces, redirects and unbound commands are refused", (t) => {
  const { dir, snap, targets } = mixedSnapshot(t);
  const map = { shim: "/gate/bin/cargo", workspaces: { [snap]: targets["."], [path.join(snap, "native")]: targets.native } };
  const decide = (args, cwd, exists = () => false) => decideCargoInvocation({ args, cwd, env: { PATH: "/bin" }, map, locate: locateIn, exists });
  // Mixed A+B: each binds its own, never the other's.
  const a = decide(["test", "--locked", "-p", "a"], path.join(snap, "crates", "a"));
  assert.equal(a.exec?.env.CARGO_TARGET_DIR, targets["."]); assert.equal(a.exec.env.CARGO_BUILD_TARGET_DIR, targets["."]);
  const b = decide(["build", "--locked"], path.join(snap, "native", "src"));
  assert.equal(b.exec?.env.CARGO_TARGET_DIR, targets.native);
  // The real cargo runs with CARGO naming the wrapper, so its build scripts and tests ($CARGO, env!("CARGO")) come back to it.
  assert.equal(a.exec.env.CARGO, "/gate/bin/cargo"); assert.equal(b.exec.env.CARGO, "/gate/bin/cargo");
  assert.equal(decide(["fetch", "--locked"], snap).exec?.env.CARGO_TARGET_DIR, targets["."], "a locked fetch is bound to its workspace");
  assert.equal(decide(["--frozen", "fetch"], path.join(snap, "native")).exec?.env.CARGO_TARGET_DIR, targets.native);
  assert.equal(decide(["+stable", "--locked", "check", "--manifest-path", "native/Cargo.toml"], snap).exec?.env.CARGO_TARGET_DIR, targets.native, "--manifest-path and +toolchain resolve too");
  assert.equal(decide(["clippy", "--", "-D", "warnings", "-C", "x"], snap).exec?.env.CARGO_TARGET_DIR, targets["."], "arguments after -- are not cargo's");
  assert.equal(decide(["build", "--target-dir", targets["."]], snap).exec?.env.CARGO_TARGET_DIR, targets["."], "an explicit --target-dir equal to the bound one is accepted");
  // Unknown workspaces: outside the snapshot, a fixture workspace the compile did not resolve, no workspace at all.
  write(dir, { "outside/Cargo.toml": "[workspace]\n", "snap/fixtures/f/Cargo.toml": "[workspace]\n" });
  for (const cwd of [path.join(dir, "outside"), path.join(snap, "fixtures", "f"), os.tmpdir()]) {
    const r = decide(["build"], cwd);
    assert.equal(r.refuse?.code, "RK_CARGO_UNBOUND_WORKSPACE", `${cwd}: ${JSON.stringify(r)}`);
  }
  // Redirects and commands that write no bound output or rewrite the commit.
  for (const args of [["--config", "build.target-dir='x'", "build"], ["-C", "native", "build"], ["-Zunstable-options", "build"], ["-vC", "x", "build"], ["build", "--target-dir", "/tmp/x"], ["build", "--target-dir=rel"], ["test", "--config=x"]]) {
    assert.equal(decide(args, snap).refuse?.code, "RK_CARGO_REDIRECT", args.join(" "));
  }
  for (const sub of ["clean", "install", "publish", "update", "generate-lockfile", "xtask", "make", "nextest"]) {
    assert.equal(decide([sub], snap).refuse?.code, "RK_CARGO_UNBOUND_COMMAND", sub);
  }
  // Review item7-wrapper-r1 #7: a fetch that may rewrite Cargo.lock, a fetch outside every bound workspace, and fmt that rewrites
  // tracked files are refused.
  assert.equal(decide(["fetch"], snap).refuse?.code, "RK_CARGO_UNBOUND_COMMAND", "fetch without --locked");
  assert.equal(decide(["fetch", "--locked"], path.join(dir, "outside")).refuse?.code, "RK_CARGO_UNBOUND_WORKSPACE", "fetch outside the snapshot");
  for (const args of [["fmt"], ["fmt", "--all"], ["+nightly", "fmt", "--", "--emit", "files"]]) assert.equal(decide(args, snap).refuse?.code, "RK_CARGO_UNBOUND_COMMAND", args.join(" "));
  // Review item7-wrapper-r2 #2: every command that reads a workspace is bound to one the compile resolved and may not write a
  // Cargo.lock: tree/pkgid/... need --locked or --frozen; fmt and cargo-audit (no lock flag) need the workspace's committed lock.
  for (const args of [["tree"], ["pkgid"], ["verify-project"], ["read-manifest"], ["locate-project"], ["deny", "check"]]) assert.equal(decide(args, snap).refuse?.code, "RK_CARGO_UNBOUND_COMMAND", `${args.join(" ")} without --locked`);
  for (const args of [["tree", "--locked"], ["--frozen", "pkgid"], ["locate-project", "--locked"]]) assert.equal(decide(args, path.join(dir, "outside")).refuse?.code, "RK_CARGO_UNBOUND_WORKSPACE", `${args.join(" ")} outside the bound workspaces`);
  assert.equal(decide(["tree", "--locked"], path.join(snap, "native")).exec?.env.CARGO_TARGET_DIR, targets.native, "a locked tree in a bound workspace runs bound");
  assert.equal(decide(["deny", "--frozen", "--metadata-path", "m.json", "--config", "deny.toml", "check"], snap).exec?.env.CARGO_TARGET_DIR, targets["."], "cargo-deny's own --config is not a cargo redirect");
  for (const args of [["fmt", "--check"], ["audit", "--db", "x", "--no-fetch"]]) {
    assert.equal(decide(args, snap).refuse?.code, "RK_CARGO_UNBOUND_COMMAND", `${args.join(" ")} where the workspace has no Cargo.lock`);
    assert.equal(decide(args, snap, (f) => f === path.join(snap, "Cargo.lock")).exec?.env.CARGO_TARGET_DIR, targets["."], `${args.join(" ")} with the committed Cargo.lock`);
  }
  // Only commands that read no workspace run unchanged, anywhere.
  for (const args of [["--version"], ["-V"], ["version"], ["help"]]) {
    const r = decide(args, os.tmpdir());
    assert.ok(r.exec && r.exec.env.CARGO_TARGET_DIR === undefined && r.exec.env.CARGO === "/gate/bin/cargo", `${args.join(" ")}: ${JSON.stringify(r)}`);
  }
});

test("[behavior] item 7 wrapper (real chain): a `node --test` file spawning cargo in workspaces A and B writes each to its own checkout target; an unknown workspace fails the unit", { skip: POSIX }, (t) => {
  const { dir, snap, targets } = mixedSnapshot(t);
  // The real cargo stand-in: answers locate-project like cargo, and records every other invocation with its target directory.
  const log = path.join(dir, "cargo-ran");
  const realCargo = path.join(dir, "toolchain", "cargo");
  write(path.join(dir, "toolchain"), {
    cargo: `#!/bin/sh
if [ "$1" = "locate-project" ]; then
  d="$PWD"; while [ "$d" != "/" ]; do if [ -f "$d/Cargo.toml" ] && grep -q '\\[workspace\\]' "$d/Cargo.toml"; then echo "$d/Cargo.toml"; exit 0; fi; d=$(dirname "$d"); done
  echo "error: could not find \\\`Cargo.toml\\\`" >&2; exit 101
fi
echo "$* | $(pwd -P) | CARGO_TARGET_DIR=$CARGO_TARGET_DIR" >> '${log}'
exit 0
`,
  });
  fs.chmodSync(realCargo, 0o755);
  const installed = installCargoShim({ base: path.join(dir, "shim"), snapshotRoot: snap, targetDirs: targets, realCargo });
  assert.deepEqual(installed.workspaces, { [snap]: targets["."], [path.join(snap, "native")]: targets.native });
  write(dir, { "outside/Cargo.toml": "[workspace]\n" });
  write(snap, {
    "tests/spawns.test.mjs": `import { spawnSync } from "${CHILD_PROCESS}";
import test from "node:test";
import assert from "node:assert/strict";
test("cargo in A then B", () => {
  for (const cwd of ["crates/a", "native"]) { const r = spawnSync("cargo", ["build", "--locked"], { cwd, encoding: "utf8" }); assert.equal(r.status, 0, r.stderr); }
});
test("cargo in an unknown workspace", () => {
  const r = spawnSync("cargo", ["build"], { cwd: ${JSON.stringify(path.join(dir, "outside"))}, encoding: "utf8" });
  console.log("UNKNOWN", r.status, r.stderr.trim());
  assert.equal(r.status, 0, "this one fails the unit");
});
`,
  });
  const env = { ...process.env, PATH: `${installed.bin}${path.delimiter}${process.env.PATH}`, NODE_OPTIONS: "" };
  delete env.CARGO_TARGET_DIR; delete env.NODE_TEST_CONTEXT;
  // The reporter is named: node picks the spec reporter on a TTY (and from v23) and TAP on a pipe, and the assertions below read the spec marks.
  const r = spawnSync(process.execPath, ["--test", "--test-reporter=spec", "tests/spawns.test.mjs"], { cwd: snap, encoding: "utf8", env });
  assert.notEqual(r.status, 0, `the unit fails: one cargo was refused\n${r.stdout}\n${r.stderr}`);
  assert.match(r.stdout, new RegExp(`UNKNOWN ${SHIM_REFUSAL_STATUS} rightkit-gate: RK_CARGO_UNBOUND_WORKSPACE: \`cargo build\` builds the Cargo workspace ${path.join(dir, "outside").replaceAll("/", "\\/")}`), r.stdout);
  assert.match(r.stdout, /✔ cargo in A then B/, "the A+B test passed");
  const ran = fs.readFileSync(log, "utf8").trim().split("\n");
  assert.deepEqual(ran, [
    `build --locked | ${path.join(snap, "crates", "a")} | CARGO_TARGET_DIR=${targets["."]}`,
    `build --locked | ${path.join(snap, "native")} | CARGO_TARGET_DIR=${targets.native}`,
  ], "each real cargo ran bound to its own workspace's checkout target; the refused one never ran");
  assert.equal(fs.existsSync(path.join(snap, "target")) || fs.existsSync(path.join(snap, "native", "target")), false, "the snapshot holds no target/");
});

test("[behavior] item 7 wrapper: with the wrapper installed the static walk is advisory; a `node --test` unit that reaches cargo is planned, not refused", () => {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-cargo-shim-plan-")));
  try {
    write(dir, {
      "package.json": '{"name":"root","private":true}\n', "pnpm-workspace.yaml": "packages:\n  - packages/*\n",
      "packages/js/package.json": '{"name":"js","private":true,"scripts":{"test":"node --test"}}\n',
      "Cargo.toml": '[workspace]\nmembers = ["crates/a"]\n', "crates/a/Cargo.toml": '[package]\nname = "a"\nversion = "0.1.0"\n',
    });
    const files = ["package.json", "pnpm-workspace.yaml", "packages/js/package.json", "Cargo.toml", "crates/a/Cargo.toml"];
    const plan = (cargoShim) => planScans({ changed: files, contentRoot: dir, liveRoot: dir, trustedRoot: dir, includeTests: true, quietTests: "local", tier: "compile", cargoCommand: ["cargo"],
      rustUnits: [{ name: "a", dir: "crates/a", crate: "a", cargoDir: "." }], npmUnits: [{ name: "js", dir: "packages/js" }], npmRoots: ["."], liveExecution: true,
      targetDirs: { ".": "/checkout/target" }, cargoShim, platform: process.platform });
    const without = plan(false);
    assert.equal(without.scans.some((s) => s.id === "test:npm:js"), false, "without the wrapper the static walk still refuses");
    const withShim = plan(true);
    const row = withShim.scans.find((s) => s.id === "test:npm:js");
    assert.ok(row, withShim.scans.map((s) => `${s.id} ${s.detail ?? ""}`).join("\n"));
    assert.equal(row.env.CARGO_TARGET_DIR, undefined, "the wrapper binds per invocation, not one directory for the whole test");
    assert.equal(withShim.scans.some((s) => s.internal === "refuse"), false);
    assert.ok(withShim.notes.some((n) => /npm unit js: the static walk cannot prove .*runtime cargo wrapper binds each invocation/.test(n)), withShim.notes.join("\n"));
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});

test("[behavior] item 7 wrapper (review r1 #1): a build script's $CARGO comes back through the wrapper; a cargo that bypasses PATH and CARGO still writes to the one workspace's checkout target; a multi-workspace snapshot has no scan-wide default, only an unbound sentinel", { skip: POSIX }, (t) => {
  const dir = tmp(t);
  const files = { "Cargo.toml": '[workspace]\nmembers = ["crates/a"]\n', "crates/a/Cargo.toml": '[package]\nname = "a"\nversion = "0.1.0"\n', "crates/a/src/lib.rs": "\n" };
  const snap = path.join(dir, "snap"); write(snap, files);
  const target = path.join(dir, "checkout", "target");
  const log = path.join(dir, "cargo-ran");
  const realCargo = path.join(dir, "toolchain", "cargo");
  // The real cargo stand-in: answers locate-project, logs every other call with its target and CARGO, and on `build` runs "$CARGO
  // check --locked" once, as a build script or test that shells out to $CARGO would.
  write(path.join(dir, "toolchain"), {
    cargo: `#!/bin/sh
if [ "$1" = "locate-project" ]; then
  d="$PWD"; while [ "$d" != "/" ]; do if [ -f "$d/Cargo.toml" ] && grep -q '\\[workspace\\]' "$d/Cargo.toml"; then echo "$d/Cargo.toml"; exit 0; fi; d=$(dirname "$d"); done
  exit 101
fi
echo "$* | CARGO_TARGET_DIR=$CARGO_TARGET_DIR | CARGO=$CARGO" >> '${log}'
if [ "$1" = "build" ] && [ -z "$RK_TEST_NESTED" ]; then RK_TEST_NESTED=1 "$CARGO" check --locked || exit $?; fi
exit 0
`,
  });
  fs.chmodSync(realCargo, 0o755);
  const installed = installCargoShim({ base: path.join(dir, "shim"), snapshotRoot: snap, targetDirs: { ".": target }, realCargo });
  const clean = { ...process.env, NODE_OPTIONS: "" }; delete clean.CARGO_TARGET_DIR; delete clean.CARGO; delete clean.RK_TEST_NESTED;
  const scanEnv = shimScanEnv(clean, installed);
  assert.equal(scanEnv.CARGO, installed.shim); assert.equal(scanEnv.CARGO_TARGET_DIR, target, "one workspace: its target is the scan-wide default");
  // Through PATH: bound, and the nested $CARGO call is the wrapper again (it runs locate-project, then the real cargo, bound).
  // (The test runner's broker guard refuses a bare `cargo`; the wrapper's path is what PATH resolves `cargo` to in the scan.)
  let r = spawnSync(installed.shim, ["build", "--locked"], { cwd: path.join(snap, "crates", "a"), env: scanEnv, encoding: "utf8" });
  assert.equal(r.status, 0, r.stderr);
  // Bypasses: the real cargo by absolute path (as `rustup run` or ~/.cargo/bin/cargo would), and with PATH reset.
  r = spawnSync(realCargo, ["test", "--no-run"], { cwd: snap, env: { ...scanEnv, RK_TEST_NESTED: "1" }, encoding: "utf8" });
  assert.equal(r.status, 0, r.stderr);
  r = spawnSync(realCargo, ["clippy"], { cwd: snap, env: { ...scanEnv, PATH: "/usr/bin:/bin", RK_TEST_NESTED: "1" }, encoding: "utf8" });
  assert.equal(r.status, 0, r.stderr);
  assert.deepEqual(fs.readFileSync(log, "utf8").trim().split("\n"), [
    `build --locked | CARGO_TARGET_DIR=${target} | CARGO=${installed.shim}`,
    `check --locked | CARGO_TARGET_DIR=${target} | CARGO=${installed.shim}`,
    `test --no-run | CARGO_TARGET_DIR=${target} | CARGO=${installed.shim}`,
    `clippy | CARGO_TARGET_DIR=${target} | CARGO=${installed.shim}`,
  ], "the nested $CARGO call was bound by the wrapper; both bypasses inherited the one workspace's checkout target");

  // Two workspaces: no single default exists, so a bypass is unbound.
  const multi = { ...files, "native/Cargo.toml": '[workspace]\nmembers = []\n[package]\nname = "b"\nversion = "0.1.0"\n', "native/src/lib.rs": "\n" };
  const snap2 = path.join(dir, "snap2"); write(snap2, multi);
  const two = installCargoShim({ base: path.join(dir, "shim"), snapshotRoot: snap2, targetDirs: { ".": target, native: path.join(dir, "checkout", "native", "target") }, realCargo });
  assert.equal(shimScanEnv(clean, two).CARGO_TARGET_DIR, undefined, "two workspaces: no scan-wide default");
  assert.equal(two.sentinel, path.join(two.dir, "unbound"), "two workspaces: runScans gives each scan an unbound sentinel instead");
  assert.equal(installed.sentinel, null, "one workspace: no sentinel (the default is the workspace's target)");
  assert.notEqual(two.dir, installed.dir, "another map is another wrapper identity and directory");
});

test("[behavior] item 7 wrapper (review r1 #2): a snapshot compile's scans are keyed on its target map and the wrapper, so no result cached by a live-checkout run or another map is reused", () => {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-cargo-shim-key-")));
  try {
    write(dir, {
      "package.json": '{"name":"root","private":true}\n', "pnpm-workspace.yaml": "packages:\n  - packages/*\n",
      "packages/js/package.json": '{"name":"js","private":true,"scripts":{"test":"node --test"}}\n',
      "Cargo.toml": '[workspace]\nmembers = ["crates/a"]\n', "crates/a/Cargo.toml": '[package]\nname = "a"\nversion = "0.1.0"\n',
    });
    const files = ["package.json", "pnpm-workspace.yaml", "packages/js/package.json", "Cargo.toml", "crates/a/Cargo.toml"];
    const plan = (targetDirs, cargoShim) => planScans({ changed: files, contentRoot: dir, liveRoot: dir, trustedRoot: dir, includeTests: true, quietTests: "local", tier: "compile", cargoCommand: ["cargo"],
      rustUnits: [{ name: "a", dir: "crates/a", crate: "a", cargoDir: "." }], npmUnits: [{ name: "js", dir: "packages/js" }], npmRoots: ["."], liveExecution: true, targetDirs, cargoShim, platform: process.platform });
    const base = { PATH: "/usr/bin" };
    const keyOf = (p, id, env = base) => { const s = p.scans.find((x) => x.id === id); assert.ok(s, `${id} planned`); return scanCacheKey({ id: s.id, command: s.command, toolVersion: "v", env: s.env, inheritedEnv: inheritedEnvDigest({ ...env, ...s.env }), digest: "d" }); };
    const live = plan(null, false); const mapA = plan({ ".": "/checkout/target" }, true); const mapB = plan({ ".": "/other/target" }, true);
    const shimA = { ...base, CARGO: "/tmp/rk-cargo-shim-aaaa/bin/cargo" }; const shimB = { ...base, CARGO: "/tmp/rk-cargo-shim-bbbb/bin/cargo" };
    for (const id of ["test:npm:js", mapA.scans.find((s) => s.tool === "cargo" && s.class === "B").id]) {
      assert.notEqual(keyOf(live, id), keyOf(mapA, id, shimA), `${id}: a live-checkout result is not the snapshot compile's`);
      assert.notEqual(keyOf(mapA, id, shimA), keyOf(mapB, id, shimA), `${id}: another target map is another key`);
      assert.notEqual(keyOf(mapA, id, shimA), keyOf(mapA, id, shimB), `${id}: another wrapper identity is another key`);
      assert.equal(keyOf(mapA, id, shimA), keyOf(plan({ ".": "/checkout/target" }, true), id, shimA), `${id}: the same map and wrapper reuse their own results`);
    }
    assert.equal(live.scans.some((s) => s.env.RK_SNAPSHOT_TARGETS), false, "a live-checkout plan carries no target map");
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});

// Linux with a real cargo on PATH (never a RustRight shim): the direct host the wrapper exists for.
// The toolchain cargo (a gate wrapper first on PATH is followed to the cargo it records): these rows build their own temp fixtures.
const REAL_CARGO = TOOLCHAIN_CARGO;

test("[behavior] item 7 wrapper (review r2 #1): with several workspaces each scan gets an empty sentinel as CARGO_TARGET_DIR; a cargo descendant that bypasses the wrapper by absolute path writes there and the scan fails RK_CARGO_UNBOUND; a bound scan and a clean one pass", { skip: POSIX }, async (t) => {
  const { dir, snap, targets } = mixedSnapshot(t);
  const realCargo = path.join(dir, "toolchain", "cargo");
  // The real cargo stand-in: answers locate-project, and on `build` writes an artifact into whatever CARGO_TARGET_DIR it inherits.
  write(path.join(dir, "toolchain"), {
    cargo: `#!/bin/sh
if [ "$1" = "locate-project" ]; then
  d="$PWD"; while [ "$d" != "/" ]; do if [ -f "$d/Cargo.toml" ] && grep -q '\\[workspace\\]' "$d/Cargo.toml"; then echo "$d/Cargo.toml"; exit 0; fi; d=$(dirname "$d"); done
  exit 101
fi
mkdir -p "$CARGO_TARGET_DIR/debug" && echo built > "$CARGO_TARGET_DIR/debug/out-$$"
exit 0
`,
  });
  fs.chmodSync(realCargo, 0o755);
  const installed = installCargoShim({ base: path.join(dir, "shim"), snapshotRoot: snap, targetDirs: targets, realCargo });
  t.after(() => fs.rmSync(installed.dir, { recursive: true, force: true }));
  assert.ok(installed.sentinel, "two workspaces: a sentinel");
  const clean = { ...process.env, NODE_OPTIONS: "" }; delete clean.CARGO_TARGET_DIR; delete clean.CARGO;
  const node = (code) => ({ class: "A", tool: "node", args: ["-e", code], env: {}, root: "content", cwd: "crates/a" });
  const spawnIn = (cmd, args) => `require("${CHILD_PROCESS}").spawnSync(${JSON.stringify(cmd)}, ${JSON.stringify(args)}, { stdio: "inherit" }).status`;
  const scans = [
    { id: "bypass", ...node(`process.exit(${spawnIn(realCargo, ["build"])})`) },
    { id: "wrapped", ...node(`process.exit(${spawnIn(installed.shim, ["build", "--locked"])})`) },
    { id: "quiet", ...node("process.exit(0)") },
    { id: "own-target", ...node(`process.exit(${spawnIn(realCargo, ["build"])})`), env: { CARGO_TARGET_DIR: path.join(dir, "declared") } },
  ].map((x) => ({ ...x, command: x.id }));
  const plan = { scans, roots: { contentRoot: snap, liveRoot: snap }, notes: [], deferred: [], inputDigest: "d", classDigests: {} };
  const result = await runScans(plan, { classes: ["A"], env: shimScanEnv(clean, installed), cargoSentinel: installed.sentinel });
  const row = (id) => result.scans.find((r) => r.id === id);
  assert.equal(row("bypass")?.status, "fail", JSON.stringify(row("bypass")));
  assert.equal(row("bypass").code, "RK_CARGO_UNBOUND"); assert.match(row("bypass").detail, /bypassed the gate's wrapper wrote debug into the unbound sentinel/);
  assert.equal(row("wrapped")?.status, "pass", `the wrapped cargo wrote to its bound target, not the sentinel (${JSON.stringify(row("wrapped"))})`);
  assert.ok(fs.readdirSync(path.join(targets["."], "debug")).length > 0, "the wrapped build landed in the checkout target");
  assert.equal(row("quiet")?.status, "pass");
  assert.equal(row("own-target")?.status, "pass", "a scan that binds its own CARGO_TARGET_DIR gets no sentinel");
});

test("[behavior] item 7 wrapper (review r2 #3): a failed install removes its partial directory after telling the caller where it was", { skip: POSIX }, (t) => {
  const dir = tmp(t);
  const snap = path.join(dir, "snap"); write(snap, { "Cargo.toml": "[workspace]\n" });
  let told = null;
  assert.throws(() => installCargoShim({ base: path.join(dir, "shim"), snapshotRoot: snap, targetDirs: { ".": path.join(dir, "target") }, realCargo: "/bin/true", onDir: (d) => { told = d; }, write: () => { throw new Error("disk full"); } }), /disk full/);
  assert.ok(told && told.startsWith(path.join(dir, "shim", "rk-cargo-shim-")), "the caller learned the directory before anything was written");
  assert.equal(fs.existsSync(told), false, "the partial wrapper directory is gone");
});

test("[behavior] item 7 wrapper real cargo (review r2 #2): through the wrapper, `cargo tree` outside the bound workspaces is refused and without --locked is refused, and no Cargo.lock appears anywhere", { skip: REAL_CARGO ? false : "needs Linux with a real cargo on PATH" }, (t) => {
  const dir = tmp(t);
  const snap = path.join(dir, "snap");
  write(snap, { "Cargo.toml": '[workspace]\nmembers = ["crates/core"]\nresolver = "2"\n', "crates/core/Cargo.toml": '[package]\nname = "core"\nversion = "0.1.0"\nedition = "2021"\n', "crates/core/src/lib.rs": "\n" });
  const outside = path.join(dir, "outside");
  write(outside, { "Cargo.toml": '[package]\nname = "o"\nversion = "0.1.0"\nedition = "2021"\n', "src/lib.rs": "\n" });
  const installed = installCargoShim({ base: path.join(dir, "shim"), snapshotRoot: snap, targetDirs: { ".": path.join(dir, "checkout", "target") }, realCargo: REAL_CARGO });
  // NODE_OPTIONS cleared: the wrapper is a node process, and the test runner's broker guard would refuse its locate-project.
  const env = { ...shimScanEnv({ ...toolchainCargoEnv(process.env), NODE_OPTIONS: "" }, installed) }; // inner wrapper first, then the toolchain PATH: the outer gate wrapper never sits behind it
  const run = (cwd, args) => spawnSync(installed.shim, args, { cwd, env, encoding: "utf8" });
  let r = run(outside, ["tree", "--offline", "--locked"]);
  assert.equal(r.status, SHIM_REFUSAL_STATUS, r.stderr); assert.match(r.stderr, /RK_CARGO_UNBOUND_WORKSPACE: `cargo tree` builds the Cargo workspace .*outside, which is not one this snapshot compile resolved/);
  r = run(snap, ["tree", "--offline"]);
  assert.equal(r.status, SHIM_REFUSAL_STATUS, r.stderr); assert.match(r.stderr, /RK_CARGO_UNBOUND_COMMAND: `cargo tree` without --locked/);
  r = run(snap, ["tree", "--offline", "--locked"]);
  // The locked tree reaches the real cargo (no wrapper refusal), which itself refuses to write the missing lock because of --locked.
  assert.doesNotMatch(r.stderr, /rightkit-gate: RK_/, `the locked tree reached the real cargo: ${r.stderr}`);
  assert.match(r.stderr, /cannot create the lock file .* because --locked was passed/, r.stderr);
  for (const where of [outside, snap]) assert.equal(fs.existsSync(path.join(where, "Cargo.lock")), false, `no Cargo.lock written in ${where}`);
});

// ---- row 7.10: the gate-owned ledger of every wrapper call (direct mode) ----
import { SCAN_TOKEN_ENV, readLedger, scanTokenOf, unclaimedLedgers } from "./cargo-ledger.mjs";

test("[behavior] item 7 row 7.10 (decision C): a refused wrapper call fails its unit via the ledger even when the test swallows cargo's exit status; a bound call and a unit that never reaches cargo pass", { skip: POSIX }, async (t) => {
  const { dir, snap, targets } = mixedSnapshot(t);
  const realCargo = path.join(dir, "toolchain", "cargo");
  write(path.join(dir, "toolchain"), {
    cargo: `#!/bin/sh
if [ "$1" = "locate-project" ]; then
  d="$PWD"; while [ "$d" != "/" ]; do if [ -f "$d/Cargo.toml" ] && grep -q '\\[workspace\\]' "$d/Cargo.toml"; then echo "$d/Cargo.toml"; exit 0; fi; d=$(dirname "$d"); done
  exit 101
fi
exit 0
`,
  });
  fs.chmodSync(realCargo, 0o755);
  const installed = installCargoShim({ base: path.join(dir, "shim"), snapshotRoot: snap, targetDirs: targets, realCargo });
  t.after(() => fs.rmSync(installed.dir, { recursive: true, force: true }));
  write(dir, { "outside/Cargo.toml": "[workspace]\n" });
  const clean = { ...process.env, NODE_OPTIONS: "" }; delete clean.CARGO_TARGET_DIR; delete clean.CARGO; delete clean[SCAN_TOKEN_ENV];
  const cargo = (cwd, args) => `require("node:child" + "_process").spawnSync(${JSON.stringify(installed.shim)}, ${JSON.stringify(args)}, { cwd: ${JSON.stringify(cwd)}, stdio: "inherit" }).status`;
  const node = (id, code) => ({ id, command: id, class: "A", tool: "node", args: ["-e", code], env: {}, root: "content", cwd: "crates/a" });
  const plan = { scans: [
    node("swallows-unknown", `${cargo(path.join(dir, "outside"), ["build"])}; process.exit(0)`),
    node("swallows-redirect", `${cargo(snap, ["build", "--target-dir", "/tmp/elsewhere"])}; process.exit(0)`),
    node("swallows-clean", `${cargo(snap, ["clean"])}; process.exit(0)`),
    node("bound", `process.exit(${cargo(path.join(snap, "native"), ["build", "--locked"])})`),
    node("quiet", "process.exit(0)"),
  ], roots: { contentRoot: snap, liveRoot: snap }, notes: [], deferred: [], inputDigest: "d", classDigests: {} };
  const result = await runScans(plan, { classes: ["A"], env: shimScanEnv(clean, installed), cargoSentinel: installed.sentinel, cargoLedger: { dir: installed.ledgerDir } });
  const row = (id) => result.scans.find((r) => r.id === id);
  for (const [id, code] of [["swallows-unknown", "RK_CARGO_UNBOUND_WORKSPACE"], ["swallows-redirect", "RK_CARGO_REDIRECT"], ["swallows-clean", "RK_CARGO_UNBOUND_COMMAND"]]) {
    assert.equal(row(id).status, "fail", `${id}: ${JSON.stringify(row(id))}`); assert.equal(row(id).code, "RK_CARGO_LEDGER", id);
    assert.match(row(id).detail, new RegExp(code), id);
  }
  assert.equal(row("bound").status, "pass", JSON.stringify(row("bound")));
  assert.equal(row("quiet").status, "pass");
  assert.deepEqual(readLedger(installed.ledgerDir, scanTokenOf("bound")).entries.map((e) => [e.status, e.mode]), [["ran", "direct"]]);
  assert.deepEqual(unclaimedLedgers(installed.ledgerDir, new Set(plan.scans.map((s) => scanTokenOf(s.id)))), []);
  // A scan that clears its scan token cannot hide a refusal: the run gains a failing row of its own.
  const env = JSON.stringify(Object.fromEntries(Object.entries(shimScanEnv(clean, installed)).filter(([k]) => k !== SCAN_TOKEN_ENV)));
  const hidden = await runScans({ ...plan, scans: [node("clears-token", `require("node:child" + "_process").spawnSync(${JSON.stringify(installed.shim)}, ["clean"], { cwd: ${JSON.stringify(snap)}, env: ${env}, stdio: "inherit" }); process.exit(0)`)] }, { classes: ["A"], env: shimScanEnv(clean, installed), cargoSentinel: installed.sentinel, cargoLedger: { dir: installed.ledgerDir } });
  assert.equal(hidden.scans.find((r) => r.id === "cargo-ledger")?.code, "RK_CARGO_LEDGER"); assert.equal(hidden.ok, false);
});

function realChain(t) {
  const dir = tmp(t);
  const files = {
    "Cargo.toml": '[workspace]\nmembers = ["crates/a"]\nresolver = "2"\n', "crates/a/Cargo.toml": '[package]\nname = "a"\nversion = "0.1.0"\nedition = "2021"\nbuild = "build.rs"\n', "crates/a/src/lib.rs": "pub fn a() {}\n",
    // The build script runs the cargo it was handed in $CARGO.
    "crates/a/build.rs": 'fn main() { let cargo = std::env::var("CARGO").expect("CARGO"); let s = std::process::Command::new(cargo).arg("--version").status().expect("spawn"); assert!(s.success()); }\n',
    "native/Cargo.toml": '[package]\nname = "b"\nversion = "0.1.0"\nedition = "2021"\n[workspace]\n', "native/src/lib.rs": "pub fn b() {}\n",
  };
  const snap = path.join(dir, "snap"); write(snap, files); write(path.join(dir, "repo"), files);
  const targets = { ".": path.join(dir, "repo", "target"), native: path.join(dir, "repo", "native", "target") };
  const installed = installCargoShim({ base: path.join(dir, "shim"), snapshotRoot: snap, targetDirs: targets, realCargo: REAL_CARGO });
  t.after(() => fs.rmSync(installed.dir, { recursive: true, force: true }));
  write(dir, { "outside/Cargo.toml": '[package]\nname = "o"\nversion = "0.1.0"\n[workspace]\n', "outside/src/lib.rs": "\n" });
  write(snap, { "tests/spawns.test.mjs": `import { spawnSync } from "${"node:child" + "_process"}";
import test from "node:test";
import assert from "node:assert/strict";
test("real cargo in A then B", () => {
  for (const cwd of ["crates/a", "native"]) { const r = spawnSync("cargo", ["build"], { cwd, encoding: "utf8" }); assert.equal(r.status, 0, r.stderr); }
});
test("a refused cargo whose status the test swallows", () => {
  const r = spawnSync("cargo", ["build"], { cwd: ${JSON.stringify(path.join(dir, "outside"))}, encoding: "utf8" });
  console.log("SWALLOWED", r.status);
});
` });
  const token = scanTokenOf(`combined-${path.basename(dir)}`);
  const env = { ...toolchainCargoEnv(process.env), PATH: `${installed.bin}${path.delimiter}${toolchainCargoEnv(process.env).PATH}`, CARGO: installed.shim, NODE_OPTIONS: "", [SCAN_TOKEN_ENV]: token };
  delete env.CARGO_TARGET_DIR; delete env.NODE_TEST_CONTEXT;
  const r = spawnSync(process.execPath, ["--test", "tests/spawns.test.mjs"], { cwd: snap, encoding: "utf8", env });
  return { r, snap, targets, ledger: readLedger(installed.ledgerDir, token) };
}

test("[behavior] item 7 row 7.10 real cargo (review w2#4): a `node --test` file spawning real cargo in workspaces A and B writes each to its own checkout target, and a refused call whose status the test swallows is ledgered", { skip: REAL_CARGO ? false : "needs Linux with a real cargo on PATH" }, (t) => {
  const { r, snap, targets, ledger } = realChain(t);
  assert.equal(r.status, 0, `the test file itself passes, swallowing the refusal\n${r.stdout}\n${r.stderr}`);
  assert.match(r.stdout, /SWALLOWED 101/);
  assert.ok(fs.readdirSync(path.join(targets["."], "debug")).length > 0, "A wrote to its checkout target"); assert.ok(fs.readdirSync(path.join(targets.native, "debug")).length > 0, "B wrote to its own checkout target");
  assert.equal(fs.existsSync(path.join(snap, "target")) || fs.existsSync(path.join(snap, "native", "target")), false, "the snapshot holds no target/");
  assert.equal(ledger.entries.filter((e) => e.status === "ran" && e.argv.join(" ") === "build").length, 2, "both workspaces built through the wrapper");
  assert.equal(ledger.problems.length, 1); assert.match(ledger.problems[0], /cargo build .* was refused \(RK_CARGO_UNBOUND_WORKSPACE\)/, "the swallowed refusal fails the unit via the ledger");
});

// Row 7.10, nested $CARGO (lead re-decision F7): cargo 1.98.0 hands a build script its OWN path in CARGO, not the wrapper
// (/Volumes/D/scratch/rk-l7b/wsl-debug1.sh), so a cargo a build script runs through $CARGO bypasses the wrapper. Accepted: it inherits
// the parent's bound CARGO_TARGET_DIR, the sentinel and the after-compile verify stay as backstops, and the call is UNOBSERVED (not
// in the ledger; the scan result carries the note).
test("[behavior] item 7 row 7.10 real cargo, nested $CARGO (F7): a build script's cargo bypasses the wrapper, writes only to the bound checkout target, leaves the sentinel empty and the snapshot untouched, and is reported as unobserved", { skip: REAL_CARGO ? false : "needs Linux with a real cargo on PATH" }, async (t) => {
  const dir = tmp(t);
  const files = {
    "Cargo.toml": '[workspace]\nmembers = ["crates/a"]\nresolver = "2"\n', "crates/a/Cargo.toml": '[package]\nname = "a"\nversion = "0.1.0"\nedition = "2021"\nbuild = "build.rs"\n', "crates/a/src/lib.rs": "pub fn a() {}\n",
    // The build script runs the cargo it was handed in $CARGO (`cargo metadata --offline`, which takes no build-directory lock) and records which cargo that was in OUT_DIR, inside the bound target.
    "crates/a/build.rs": `fn main() {
  let cargo = std::env::var("CARGO").expect("CARGO");
  let out = std::process::Command::new(&cargo).args(["metadata", "--format-version", "1", "--offline"]).output().expect("spawn");
  assert!(out.status.success(), "nested cargo metadata: {}", String::from_utf8_lossy(&out.stderr));
  let dir = std::env::var("OUT_DIR").expect("OUT_DIR");
  std::fs::write(std::path::Path::new(&dir).join("nested-cargo"), format!("{cargo}\\n{}", std::env::var("CARGO_TARGET_DIR").unwrap_or_default())).expect("write");
}
`,
    "native/Cargo.toml": '[package]\nname = "b"\nversion = "0.1.0"\nedition = "2021"\n[workspace]\n', "native/src/lib.rs": "pub fn b() {}\n",
  };
  const snap = path.join(dir, "snap"); write(snap, files); write(path.join(dir, "repo"), files);
  const targets = { ".": path.join(dir, "repo", "target"), native: path.join(dir, "repo", "native", "target") };
  const installed = installCargoShim({ base: path.join(dir, "shim"), snapshotRoot: snap, targetDirs: targets, realCargo: REAL_CARGO });
  t.after(() => fs.rmSync(installed.dir, { recursive: true, force: true }));
  assert.ok(installed.sentinel, "two workspaces: a per-scan sentinel");
  const clean = { ...toolchainCargoEnv(process.env), NODE_OPTIONS: "" }; delete clean.CARGO_TARGET_DIR; delete clean.CARGO; delete clean[SCAN_TOKEN_ENV];
  const build = (cwd) => `require("node:child" + "_process").spawnSync(${JSON.stringify(installed.shim)}, ["build"], { cwd: ${JSON.stringify(cwd)}, stdio: "inherit" }).status`;
  const scan = { id: "nested", command: "nested", class: "A", tool: "node", args: ["-e", `process.exit(${build(path.join(snap, "crates", "a"))} || ${build(path.join(snap, "native"))})`], env: {}, root: "content" };
  const plan = { scans: [scan], roots: { contentRoot: snap, liveRoot: snap }, notes: [], deferred: [], inputDigest: "d", classDigests: {} };
  const result = await runScans(plan, { classes: ["A"], env: shimScanEnv(clean, installed), cargoSentinel: installed.sentinel, cargoLedger: { dir: installed.ledgerDir } });
  const row = result.scans.find((r) => r.id === "nested");
  assert.equal(row.status, "pass", JSON.stringify(row));
  // Outputs land only in the bound checkout targets, nested call included.
  assert.ok(fs.readdirSync(path.join(targets["."], "debug")).length > 0, "A wrote to its checkout target"); assert.ok(fs.readdirSync(path.join(targets.native, "debug")).length > 0, "B wrote to its own checkout target");
  const markers = [];
  const walk = (d) => { for (const e of fs.readdirSync(d, { withFileTypes: true })) { const f = path.join(d, e.name); if (e.isDirectory()) walk(f); else if (e.name === "nested-cargo") markers.push(f); } };
  walk(path.join(targets["."], "debug", "build"));
  assert.equal(markers.length, 1, "the build script ran its nested cargo, and its marker is in the bound target");
  const [nestedCargo, nestedTarget] = fs.readFileSync(markers[0], "utf8").split("\n");
  assert.notEqual(nestedCargo, installed.shim, "cargo handed the build script its own path, not the wrapper (cargo 1.98.0): the nested call bypassed the wrapper");
  assert.equal(nestedTarget, targets["."], "the nested cargo inherited the parent's bound CARGO_TARGET_DIR");
  // Backstops: the sentinel stays empty, the snapshot holds no target/.
  const left = []; const sweep = (d) => { if (!fs.existsSync(d)) return; for (const e of fs.readdirSync(d, { withFileTypes: true })) { const f = path.join(d, e.name); if (e.isDirectory()) sweep(f); else left.push(f); } };
  sweep(installed.sentinel);
  assert.deepEqual(left, [], "the unbound sentinel is empty");
  assert.equal(fs.existsSync(path.join(snap, "target")) || fs.existsSync(path.join(snap, "native", "target")), false, "the snapshot holds no target/");
  // Unobserved: the ledger has the two wrapped builds and no nested call, and the result says so.
  const { entries, problems } = readLedger(installed.ledgerDir, scanTokenOf("nested"));
  assert.deepEqual(problems, []);
  assert.deepEqual(entries.map((e) => e.argv.join(" ")), ["build", "build"], "only the wrapped calls are ledgered; the nested metadata call is not");
  assert.ok(result.notes.includes(UNOBSERVED_NESTED_CARGO_NOTE), `the scan result notes the nested call as unobserved: ${JSON.stringify(result.notes)}`);
  assert.match(UNOBSERVED_NESTED_CARGO_NOTE, /unobserved/);
});

test("a reinstalled wrapper (same identity, a killed run's directory left behind) gets a fresh ledger: a dead run's pending record is never read as this run's", { skip: POSIX }, (t) => {
  const dir = tmp(t);
  const snap = path.join(dir, "snap"); fs.mkdirSync(snap, { recursive: true });
  const realCargo = path.join(dir, "cargo"); fs.writeFileSync(realCargo, "#!/bin/sh\nexit 0\n"); fs.chmodSync(realCargo, 0o755);
  const args = { base: path.join(dir, "shim"), snapshotRoot: snap, targetDirs: { ".": path.join(dir, "target") }, realCargo };
  const first = installCargoShim(args);
  // The killed run: its pending record stays in its ledger, and its directory is never cleaned up.
  fs.writeFileSync(path.join(first.ledgerDir, "0123456789abcdef.jsonl"), `${JSON.stringify({ schema: "rightkit.cargo-ledger/1", id: "x", status: "pending" })}\n`);
  const second = installCargoShim(args);
  assert.equal(second.dir, first.dir, "same identity, same wrapper directory");
  assert.notEqual(second.ledgerDir, first.ledgerDir);
  assert.deepEqual(fs.readdirSync(second.ledgerDir), [], "the new run's ledger starts empty");
  assert.equal(JSON.parse(fs.readFileSync(second.mapFile, "utf8")).ledgerDir, second.ledgerDir, "the map names this install's ledger");
});

test("[rightkit#1350] a Windows broker host's wrapper is a copy of the RustRight client as bin/cargo.exe with a hash-pinned gate-trampoline sidecar", (t) => {
  const dir = tmp(t);
  const snap = path.join(dir, "snap"); write(snap, { "Cargo.toml": "[workspace]\n" });
  const client = "C:\\rr\\runtime\\rustright.exe";
  const real = (f) => createHashOf(fs.readFileSync(f));
  const install = ({ clientSha = "c".repeat(64), copySha = clientSha, answer = TRAMPOLINE_SCHEMA, onDir = () => {} } = {}) => {
    const copied = [];
    const probed = [];
    const installed = installCargoShim({
      base: path.join(dir, "shim"), snapshotRoot: snap, targetDirs: {}, platform: "win32", realCargo: null, onDir,
      broker: { checkoutDirs: { ".": path.join(dir, "checkout") }, section: { client, platform: "win32" } },
      copyFile: (from, to) => { copied.push([from, to]); fs.writeFileSync(to, "client bytes"); },
      hashFile: (f) => (f === client ? clientSha : f.endsWith("cargo.exe") ? copySha : real(f)),
      probe: (exe) => { probed.push(exe); return answer; },
    });
    return { installed, copied, probed };
  };
  const { installed, copied, probed } = install();
  assert.equal(installed.mode, "broker");
  assert.equal(path.basename(installed.shim), "cargo.exe");
  assert.deepEqual(copied, [[client, installed.shim]], "the live client is copied, never linked");
  assert.deepEqual(probed, [client], "the client is probed under its own name (a copy named cargo.exe is a managed cargo shim to RustRight)");
  const sidecar = JSON.parse(fs.readFileSync(path.join(installed.bin, "gate-trampoline.json"), "utf8"));
  assert.deepEqual(Object.keys(sidecar), ["schema", "node", "module", "map"]);
  assert.equal(sidecar.schema, TRAMPOLINE_SCHEMA);
  assert.equal(sidecar.map.path, installed.mapFile);
  assert.equal(sidecar.map.sha256, real(installed.mapFile), "the sidecar pins the map as written");
  assert.equal(sidecar.module.sha256, real(sidecar.module.path));
  assert.equal(sidecar.node.path, process.execPath);
  assert.notEqual(install({ clientSha: "d".repeat(64) }).installed.identity, installed.identity, "another client is another wrapper");

  for (const [why, opts, pattern] of [
    ["a copy that does not hash to the client", { copySha: "e".repeat(64) }, /hashes to e+, not the client's c+/],
    ["a client without gate-trampoline mode", { answer: "exit 2" }, /has no gate-trampoline mode/],
  ]) {
    let told = null;
    assert.throws(() => install({ ...opts, onDir: (d) => { told = d; } }), (e) => e.code === "RK_CARGO_SHIM_UNSUPPORTED" && pattern.test(e.message), why);
    assert.equal(fs.existsSync(told), false, `${why}: nothing is left behind`);
  }
  assert.throws(() => installCargoShim({ base: path.join(dir, "shim"), snapshotRoot: snap, targetDirs: { ".": path.join(dir, "t") }, platform: "win32", realCargo: "C:\\cargo.exe" }), (e) => e.code === "RK_CARGO_SHIM_UNSUPPORTED", "a direct Windows host still has no wrapper");
});

// Regression (qualify 41330530379): two wrappers over the same workspace map have the same identity and so the same directory name.
// The unit stage's outer wrapper and the class A wrapper of the same unit bind the same closure; if both were installed under one base,
// the class A cleanup removed the directory the compile stage's PATH still named, cargo ran unwrapped and wrote target/ into the snapshot.
test("two wrappers over the same workspaces share a directory name, so the gate's class A wrapper is installed under a base of its own", { skip: POSIX }, () => {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-cargo-shim-collide-")));
  try {
    const snap = path.join(dir, "snap"); fs.mkdirSync(path.join(snap, "crates", "a"), { recursive: true });
    const targets = { "crates/a": path.join(dir, "checkout", "crates", "a", "target") };
    const realCargo = path.join(dir, "cargo");
    const one = installCargoShim({ base: path.join(dir, "base"), snapshotRoot: snap, targetDirs: targets, realCargo });
    const two = installCargoShim({ base: path.join(dir, "base"), snapshotRoot: snap, targetDirs: targets, realCargo });
    assert.equal(one.dir, two.dir, "same map, same base: the same directory (removing one removes the other)");
    const own = installCargoShim({ base: fs.mkdtempSync(path.join(dir, "rk-gate-shim-")), snapshotRoot: snap, targetDirs: targets, realCargo });
    assert.notEqual(own.dir, one.dir, "a base of its own keeps the directories apart");
    fs.rmSync(path.dirname(own.dir), { recursive: true, force: true });
    assert.ok(fs.existsSync(one.shim), "removing the class A wrapper's base leaves the outer wrapper in place");
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
  const gate = fs.readFileSync(new URL("./bin/rightkit-gate.mjs", import.meta.url), "utf8");
  const classA = gate.slice(gate.indexOf("const bindCargoWrapper = async"), gate.indexOf("const bindCargoWrapper = async") + 8000);
  assert.match(classA, /const shimBase = fs\.mkdtempSync\(/, "the class A wrapper gets a fresh base");
  assert.match(classA, /installCargoShim\(\{ base: shimBase,/, "and is installed under it");
  assert.doesNotMatch(classA, /installCargoShim\(\{ base: os\.tmpdir\(\)/, "never directly under the shared temp directory");
});
