import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmodSync, existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { packLinuxInstaller, renderLinuxInstaller, validateLinuxInstallSpec } from "./linux-installer.mjs";

const spec = { name: "demo", title: "Demo", completions: true };
const onLinux = { skip: process.platform !== "linux" && "the installer is a Linux shell script" };
const temp = () => mkdtempSync(join(tmpdir(), "rk-li-"));
const executable = (file, text) => {
  writeFileSync(file, text);
  chmodSync(file, 0o755);
};
const PROGRAM = '#!/bin/sh\ncase "$1" in\n  --version) echo "demo 1.2.3" ;;\n  completion) echo "completion $2" ;;\nesac\n';

function unpacked() {
  const dir = temp();
  mkdirSync(join(dir, "bin"));
  executable(join(dir, "bin", "demo"), PROGRAM);
  executable(join(dir, "install.sh"), renderLinuxInstaller(spec));
  return dir;
}
const sh = (script, args) => spawnSync("sh", [script, ...args], { encoding: "utf8" });
function installed() {
  const source = unpacked();
  const prefix = join(temp(), "prefix");
  const script = join(source, "install.sh");
  const result = sh(script, ["--prefix", prefix]);
  assert.equal(result.status, 0, result.stderr);
  return { prefix, script, manifest: join(prefix, "share", "demo", "install-manifest") };
}

test("the config is closed and its names are plain", () => {
  assert.throws(() => validateLinuxInstallSpec({ name: "../x" }), /name/);
  assert.throws(() => validateLinuxInstallSpec({ name: "demo", title: "a\nb" }), /title/);
  assert.throws(() => validateLinuxInstallSpec({ name: "demo", extra: 1 }), /unknown/);
});

test("install writes the program, completions and a manifest, and uninstall removes exactly them", onLinux, () => {
  const { prefix, script, manifest } = installed();
  const listed = readFileSync(manifest, "utf8").trim().split("\n");
  assert.equal(listed.length, 4);
  for (const file of listed) assert.ok(existsSync(file), file);
  writeFileSync(join(prefix, "bin", "other"), "mine");
  assert.equal(sh(script, ["--uninstall", "--prefix", prefix]).status, 0);
  for (const file of listed) assert.ok(!existsSync(file), file);
  assert.ok(!existsSync(manifest));
  assert.ok(existsSync(join(prefix, "bin", "other")));
});

test("uninstall keeps a listed path outside the prefix, also one that climbs out of it", onLinux, () => {
  const { prefix, script, manifest } = installed();
  const outside = join(temp(), "keep");
  const sibling = join(prefix, "..", "beside");
  writeFileSync(outside, "mine");
  writeFileSync(sibling, "mine");
  writeFileSync(manifest, `${outside}\n${prefix}/../beside\n`);
  const result = sh(script, ["--uninstall", "--prefix", prefix]);
  assert.equal(result.status, 0, result.stderr);
  assert.ok(existsSync(outside));
  assert.ok(existsSync(sibling));
  assert.match(result.stdout, /skipping/);
});

test("uninstall removes a listed symlink and leaves what it points at", onLinux, () => {
  const { prefix, script, manifest } = installed();
  const target = join(temp(), "target");
  writeFileSync(target, "mine");
  const link = join(prefix, "bin", "link");
  symlinkSync(target, link);
  writeFileSync(manifest, `${link}\n`);
  assert.equal(sh(script, ["--uninstall", "--prefix", prefix]).status, 0);
  assert.throws(() => lstatSync(link));
  assert.equal(readFileSync(target, "utf8"), "mine");
});

test("an upgrade replaces a symlinked completion file without writing through it, and drops only listed stale files inside the prefix", onLinux, () => {
  const { prefix, script, manifest } = installed();
  const target = join(temp(), "rc");
  writeFileSync(target, "mine");
  const completion = join(prefix, "share", "zsh", "site-functions", "_demo");
  spawnSync("rm", ["-f", completion]);
  symlinkSync(target, completion);
  const stale = join(prefix, "bin", "old");
  const outside = join(temp(), "keep");
  writeFileSync(stale, "old");
  writeFileSync(outside, "mine");
  writeFileSync(manifest, `${stale}\n${outside}\n`);
  const result = sh(script, ["--prefix", prefix]);
  assert.equal(result.status, 0, result.stderr);
  assert.equal(readFileSync(target, "utf8"), "mine");
  assert.ok(!lstatSync(completion).isSymbolicLink());
  assert.ok(!existsSync(stale));
  assert.ok(existsSync(outside));
});

test("a wrong or empty checksum stops before anything is written", onLinux, () => {
  const source = unpacked();
  const tarball = join(temp(), "demo-1.2.3-linux-x86_64.tar.gz");
  writeFileSync(tarball, "not the release");
  const prefix = join(temp(), "prefix");
  const script = join(source, "install.sh");
  writeFileSync(`${tarball}.sha256`, `${"0".repeat(64)}  x\n`);
  assert.match(sh(script, ["--prefix", prefix, "--tarball", tarball]).stderr, /checksum mismatch/);
  writeFileSync(`${tarball}.sha256`, "");
  assert.match(sh(script, ["--prefix", prefix, "--tarball", tarball]).stderr, /no hash/);
  assert.match(sh(script, ["--prefix", prefix, "--tarball", tarball, "--sha256", "f".repeat(64)]).stderr, /checksum mismatch/);
  assert.ok(!existsSync(prefix));
});

test("the packed tarball carries its checksum and installs", onLinux, () => {
  const work = temp();
  executable(join(work, "demo"), PROGRAM);
  writeFileSync(join(work, "LICENSE"), "text");
  const made = packLinuxInstaller({ spec, binary: join(work, "demo"), license: join(work, "LICENSE"), outDir: join(work, "out"), log: () => {} });
  assert.equal(createHash("sha256").update(readFileSync(made.path)).digest("hex"), made.sha256);
  assert.ok(readFileSync(`${made.path}.sha256`, "utf8").startsWith(`${made.sha256}  demo-1.2.3-linux-`));
  const prefix = join(temp(), "prefix");
  const result = sh(join(unpacked(), "install.sh"), ["--prefix", prefix, "--tarball", made.path]);
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /Checksum OK/);
  assert.ok(existsSync(join(prefix, "bin", "demo")));
});
