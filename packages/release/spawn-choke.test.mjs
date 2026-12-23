// `right-release package` never starts a compiler: the choke point refuses it, in this process and in the node processes it starts.
// A fake cargo and a fake rustc sit first on PATH; if either ever runs it writes a marker file and the test fails.
import test from "node:test";
import assert from "node:assert/strict";
import childProcess from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { CHOKE_ENV, PACKAGE_ALLOWLIST, SpawnRefusedError, assertSpawnAllowed, chokeEnvironment, installSpawnChoke, logicalCall, spawnRefusal } from "./spawn-choke.mjs";
import { resolveTargetRoot } from "./cargo-target.mjs";

const call = (program, args = [], shell = false) => ({ program, args, shell });
const IS_WINDOWS = process.platform === "win32";

function fakeCompilers(body) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-fake-compilers-"));
  try {
    const bin = path.join(dir, "bin"); fs.mkdirSync(bin);
    const marker = path.join(dir, "COMPILER-RAN");
    for (const name of ["cargo", "rustc", "xcodebuild", "swiftc"]) {
      const file = path.join(bin, name + (IS_WINDOWS ? ".cmd" : ""));
      fs.writeFileSync(file, IS_WINDOWS ? `@echo ${name} >> "${marker}"\r\n@exit /b 1\r\n` : `#!/bin/sh\necho ${name} >> '${marker}'\nexit 1\n`);
      if (!IS_WINDOWS) fs.chmodSync(file, 0o755);
    }
    return body({ dir, bin, marker, env: { ...process.env, PATH: `${bin}${path.delimiter}${process.env.PATH ?? ""}` } });
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
}

test("choke point: every compiler is refused by name, bare or behind a wrapper", () => {
  for (const [program, args] of [
    ["cargo", ["build", "--release"]], ["/Users/x/.cargo/bin/cargo", ["metadata"]], ["rustc", ["-vV"]], ["xcodebuild", ["-version"]], ["swiftc", ["a.swift"]],
    ["swift", ["build", "-c", "release"]], ["go", ["build", "./..."]], ["tauri", ["build", "--target", "x"]], ["cargo.exe", ["--version"]],
    ["pnpm", ["exec", "tauri", "build", "--no-sign"]], ["pnpm", ["--dir", "app", "exec", "tauri", "build"]], ["xcrun", ["swift", "build"]], ["xcrun", ["xcodebuild", "-version"]],
    ["sh", ["-c", "cargo build"]], ["sh", ["-lc", "cd app && go build ./..."]], ["cmd", ["/c", "cargo build"]], ["pnpm", ["exec", "cargo", "metadata"]], ["env", ["RUSTFLAGS=x", "cargo", "check"]],
  ]) {
    assert.match(spawnRefusal(call(program, args)) ?? "", /compiler/, `${program} ${args.join(" ")} must be refused as a compiler`);
    assert.match(spawnRefusal(call(program, args), { allowList: false }) ?? "", /compiler/, "the compiler rule holds without the allow-list too");
  }
  assert.throws(() => assertSpawnAllowed(call("cargo", ["build"])), (error) => error instanceof SpawnRefusedError && error.code === "RK_SPAWN_REFUSED" && /never starts a compiler/.test(error.message) && /build-app/.test(error.message));
});

test("choke point: signing, notarization, disk images, tauri bundle, makensis, archives, git, gate and node/pnpm are allowed", () => {
  for (const [program, args] of [
    ["/usr/bin/codesign", ["--sign", "x", "a.app"]], ["xcrun", ["notarytool", "submit", "a.dmg"]], ["xcrun", ["stapler", "staple", "a.app"]], ["/usr/bin/hdiutil", ["create"]], ["/usr/bin/ditto", ["-c"]], ["tar", ["-czf", "a.tgz", "a"]],
    ["pnpm", ["exec", "tauri", "bundle", "--bundles", "nsis"]], ["makensis", ["x.nsi"]], ["signtool", ["sign"]], ["git", ["rev-parse", "HEAD"]], ["/Users/x/Library/RustRight/bin/gate", ["stored"]], ["gate.exe", ["stored"]],
    [process.execPath, ["sign-macos.mjs"]], ["pnpm", ["install", "--frozen-lockfile"]], ["sh", ["-lc", "command -v 'pnpm'"]], ["/usr/libexec/PlistBuddy", ["-c", "Print"]], ["cmd.exe", ["/d", "/s", "/c", "pnpm --version"]],
  ]) assert.equal(spawnRefusal(call(program, args)), null, `${program} ${args.join(" ")}`);
});

test("choke point: a program that is not on the allow-list is refused, and the list is exactly this", () => {
  assert.match(spawnRefusal(call("brew", ["install", "x"])), /brew is not on the package allow-list/);
  assert.match(spawnRefusal(call("python3", ["x.py"])), /not on the package allow-list/);
  assert.equal(spawnRefusal(call("python3", ["x.py"]), { allowList: false }), null);
  assert.equal(PACKAGE_ALLOWLIST.some((name) => ["cargo", "rustc", "xcodebuild", "swiftc", "swift", "go", "rustup", "sccache", "cc", "clang", "make", "cmake"].includes(name)), false, "no compiler or build tool is on the list");
  assert.deepEqual([...PACKAGE_ALLOWLIST], [
    "node", "pnpm", "corepack", "git", "gate", "sh", "bash", "cmd", "powershell", "pwsh", "where", "which", "uname", "sw_vers",
    "ps", "pgrep", "pkill", "kill", "taskkill", "tasklist", "lsof", "df", "du", "sleep", "chmod", "ls", "cp", "mv", "rm", "mkdir", "cat", "file", "stat", "shasum", "openssl", "defaults", "mdfind", "ioreg", "caffeinate", "whoami", "id", "date",
    "codesign", "security", "xcrun", "notarytool", "stapler", "spctl", "hdiutil", "diskutil", "ditto", "tar", "plutil", "plistbuddy", "xattr", "lipo", "otool", "launchctl", "osascript", "open", "lsregister", "mdutil",
    "tauri", "makensis", "signtool", "azuresigntool", "makeappx", "makepri", "certutil", "reg", "wevtutil", "schtasks", "gh",
  ]);
});

test("logicalCall reads exec strings, cmd.exe shims and fork the way the process will run them", () => {
  assert.deepEqual(logicalCall("exec", "cargo build --release"), { program: "cargo", args: ["build", "--release"], shell: true, line: "cargo build --release" });
  assert.equal(logicalCall("spawnSync", "cmd.exe", ["/d", "/s", "/c", "\"cargo.cmd\" build"]).program.replace(/\.cmd$/, ""), "cargo");
  assert.equal(logicalCall("fork", "script.mjs", []).program, process.execPath);
  assert.deepEqual(logicalCall("spawn", "pnpm", { shell: true }), { program: "pnpm", args: [], shell: true });
});

test("installed in node:child_process, spawn/spawnSync/execFile/execFileSync/exec/execSync refuse a fake cargo and rustc on PATH, and it never runs", () => fakeCompilers(({ env, marker }) => {
  const uninstall = installSpawnChoke({ sync: false });
  try {
    for (const run of [
      () => childProcess.spawnSync("cargo", ["build"], { env }),
      () => childProcess.spawnSync("rustc", ["-vV"], { env, shell: true }),
      () => childProcess.execFileSync("cargo", ["metadata"], { env }),
      () => childProcess.execSync("rustc --version", { env }),
      () => childProcess.exec("cargo check", { env }),
      () => childProcess.execFile("xcodebuild", ["-version"], { env }, () => {}),
      () => childProcess.spawn("pnpm", ["exec", "tauri", "build"], { env }),
      () => childProcess.spawnSync("sh", ["-c", "cargo build"], { env }),
      () => childProcess.spawnSync("brew", ["install", "x"], { env }),
    ]) assert.throws(run, SpawnRefusedError);
    assert.equal(fs.existsSync(marker), false, "the fake compiler was never executed");
    const ok = childProcess.spawnSync(process.execPath, ["-e", "process.stdout.write('fine')"], { encoding: "utf8" });
    assert.equal(ok.stdout, "fine", "an allowed program still starts");
  } finally { uninstall(); }
  assert.equal(childProcess.spawnSync(process.execPath, ["-e", "0"]).status, 0, "uninstalled: the original is back");
}));

test("a node process started with the preload is held to the compiler rule (a script outside right-release gets that rule only), and the control without it reaches the fake compilers", () => fakeCompilers(({ dir, env, marker }) => {
  const preload = chokeEnvironment({}).NODE_OPTIONS.replace(/^--import=/, "");
  const script = path.join(dir, "probe.mjs");
  fs.writeFileSync(script, `import cp from "node:child_process";
const out = {};
for (const [name, args] of [["cargo", ["build"]], ["rustc", ["-vV"]], ["echo", ["not-a-compiler"]]]) {
  try { const r = cp.spawnSync(name, args, { encoding: "utf8" }); out[name] = { ran: true, status: r.status }; } catch (error) { out[name] = { code: error.code }; }
}
console.log(JSON.stringify(out));`);
  const result = childProcess.spawnSync(process.execPath, [`--import=${preload}`, script], { env: { ...env, [CHOKE_ENV]: "1" }, encoding: "utf8" });
  assert.equal(result.status, 0, result.stderr);
  const seen = JSON.parse(result.stdout);
  assert.equal(seen.cargo.code, "RK_SPAWN_REFUSED");
  assert.equal(seen.rustc.code, "RK_SPAWN_REFUSED");
  assert.equal(seen.echo.ran, true, "a script that is not right-release's gets the compiler rule only");
  assert.equal(fs.existsSync(marker), false, "neither fake compiler ran");
  const without = childProcess.spawnSync(process.execPath, [script], { env, encoding: "utf8" });
  assert.equal(JSON.parse(without.stdout).cargo.ran, true, "control: without the choke the same call does reach the fake compiler");
  assert.equal(fs.existsSync(marker), true);
}));

test("the Cargo target of a manifest is read without cargo metadata when the choke is on", () => fakeCompilers(({ dir, env, marker }) => {
  const manifest = path.join(dir, "app", "src-tauri", "Cargo.toml");
  assert.equal(resolveTargetRoot(manifest, { env: { ...env, [CHOKE_ENV]: "1" } }), path.join(dir, "app", "src-tauri", "target"));
  assert.equal(resolveTargetRoot(manifest, { env: { ...env, [CHOKE_ENV]: "1", CARGO_TARGET_DIR: path.join(dir, "named") } }), path.join(dir, "named"));
  assert.equal(fs.existsSync(marker), false, "cargo metadata was not started");
}));

test("chokeEnvironment adds the preload to NODE_OPTIONS once and sets the flag", () => {
  const first = chokeEnvironment({ NODE_OPTIONS: "--max-old-space-size=4096" });
  assert.equal(first[CHOKE_ENV], "1");
  assert.match(first.NODE_OPTIONS, /^--max-old-space-size=4096 --import=file:.*spawn-choke-preload\.mjs$/);
  assert.equal(chokeEnvironment(first).NODE_OPTIONS, first.NODE_OPTIONS);
});

test("build-release.mjs decides the half and installs the choke before admission starts any program; only build-app may compile", () => {
  const source = fs.readFileSync(new URL("./build-release.mjs", import.meta.url), "utf8");
  const admit = source.slice(source.indexOf("async function admit()"));
  assert.ok(admit.indexOf("enterHalf(config)") > 0 && admit.indexOf("enterHalf(config)") < admit.indexOf("runAdmission({"), "enterHalf runs before runAdmission");
  assert.match(source, /installSpawnChoke\(\);/);
  assert.match(source, /signOnly \? null : swiftPlan/, "the sign half resolves no Cargo target");
  assert.match(source, /!isRecipeTarget\(platform, raw\)\) return;\s+(?:\/\/[^\n]*\n\s+)?if \(resumeFrom\) fail\(RESUME_REFUSED\);\s+try \{ assertPackageOutsideGate/, "a recipe target's package refuses a resume, then a gate step, before the choke is installed");
});
