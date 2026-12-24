import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmodSync, chownSync, existsSync, lstatSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, renameSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { packFromArguments, packLinuxInstaller, renderLinuxInstaller, validateLinuxInstallSpec } from "./linux-installer.mjs";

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
// The script asks `id -u` who is installing; a stand-in on PATH answers, so both rules run under any account.
function sh(script, args, uid = 1000) {
  const fake = temp();
  executable(join(fake, "id"), `#!/bin/sh\necho ${uid}\n`);
  return spawnSync("sh", [script, ...args], { encoding: "utf8", env: { ...process.env, PATH: `${fake}:${process.env.PATH}` } });
}
function someoneElses() {
  if (process.getuid() !== 0) return "/usr";
  const dir = temp();
  chownSync(dir, 65534, 65534);
  return dir;
}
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
  const entries = `${outside}\n${prefix}/../beside\n${prefix}/bin/demo\n`;
  writeFileSync(manifest, entries);
  const result = sh(script, ["--uninstall", "--prefix", prefix]);
  assert.notEqual(result.status, 0);
  assert.ok(existsSync(outside));
  assert.ok(existsSync(sibling));
  assert.ok(!existsSync(join(prefix, "bin", "demo")));
  assert.ok(result.stdout.includes(`skipping ${outside}`));
  assert.ok(result.stdout.includes(`skipping ${prefix}/../beside`));
  assert.doesNotMatch(result.stdout, /removed from/);
  assert.match(result.stderr, /not fully removed/);
  assert.equal(readFileSync(manifest, "utf8"), entries);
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

test("for root and --system, a listed path under a folder link out of the prefix survives upgrade and uninstall", onLinux, () => {
  const { prefix, script, manifest } = installed();
  const outside = temp();
  const kept = join(outside, "keep");
  writeFileSync(kept, "mine");
  symlinkSync(outside, join(prefix, "lib"));
  writeFileSync(manifest, `${prefix}/lib/keep\n`);
  const upgraded = sh(script, ["--prefix", prefix], 0);
  assert.equal(upgraded.status, 0, upgraded.stderr);
  assert.ok(existsSync(kept));
  writeFileSync(manifest, `${prefix}/lib/keep\n`);
  const removed = sh(script, ["--uninstall", "--system", "--prefix", prefix], 0);
  assert.notEqual(removed.status, 0);
  assert.match(removed.stdout, /skipping/);
  assert.ok(existsSync(kept));
  assert.ok(existsSync(manifest));
});

test("root and --system refuse a destination folder that leads out of the prefix and write nothing", onLinux, () => {
  for (const args of [[], ["--system"]]) {
    const prefix = join(temp(), "prefix");
    const outside = temp();
    mkdirSync(join(prefix, "share"), { recursive: true });
    symlinkSync(outside, join(prefix, "share", "zsh"));
    const result = sh(join(unpacked(), "install.sh"), [...args, "--prefix", prefix], 0);
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /leads outside/);
    assert.deepEqual(readdirSync(outside), []);
    assert.ok(!existsSync(join(prefix, "bin")));
  }
});

test("a user install, upgrade and uninstall follow a folder link to the user's own folder", onLinux, () => {
  const prefix = join(temp(), "prefix");
  const elsewhere = temp();
  mkdirSync(prefix);
  symlinkSync(elsewhere, join(prefix, "share"));
  const script = join(unpacked(), "install.sh");
  for (let pass = 0; pass < 2; pass++) {
    const result = sh(script, ["--prefix", prefix]);
    assert.equal(result.status, 0, result.stderr);
  }
  assert.ok(existsSync(join(elsewhere, "demo", "install-manifest")));
  const removed = sh(script, ["--uninstall", "--prefix", prefix]);
  assert.equal(removed.status, 0, removed.stderr);
  assert.ok(!existsSync(join(elsewhere, "zsh", "site-functions", "_demo")));
  assert.ok(!existsSync(join(elsewhere, "demo")));
});

test("a user install refuses a folder link to someone else's folder", onLinux, () => {
  const prefix = join(temp(), "prefix");
  mkdirSync(join(prefix, "share"), { recursive: true });
  symlinkSync(someoneElses(), join(prefix, "share", "zsh"));
  const result = sh(join(unpacked(), "install.sh"), ["--prefix", prefix]);
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /leads outside/);
  assert.ok(!existsSync(join(prefix, "bin")));
});

test("root refuses to uninstall from a manifest folder that leads out of the prefix", onLinux, () => {
  const { prefix, script } = installed();
  const moved = join(temp(), "demo");
  renameSync(join(prefix, "share", "demo"), moved);
  symlinkSync(moved, join(prefix, "share", "demo"));
  const result = sh(script, ["--uninstall", "--prefix", prefix], 0);
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /leads outside/);
  assert.ok(existsSync(join(moved, "install-manifest")));
  assert.ok(existsSync(join(prefix, "bin", "demo")));
});

test("a prefix that is itself a link installs and uninstalls", onLinux, () => {
  const script = join(unpacked(), "install.sh");
  for (const uid of [1000, 0]) {
    const real = temp();
    const prefix = join(temp(), "link");
    symlinkSync(real, prefix);
    const result = sh(script, ["--prefix", prefix], uid);
    assert.equal(result.status, 0, result.stderr);
    assert.ok(existsSync(join(real, "bin", "demo")));
    assert.equal(sh(script, ["--uninstall", "--prefix", prefix], uid).status, 0);
    assert.ok(!existsSync(join(real, "bin", "demo")));
  }
});

test("a destination that is a link to a folder is replaced, not written into", onLinux, () => {
  const { prefix, script, manifest } = installed();
  const outside = temp();
  const destinations = [join(prefix, "share", "zsh", "site-functions", "_demo"), join(prefix, "bin", "demo"), manifest];
  for (const destination of destinations) {
    rmSync(destination);
    symlinkSync(outside, destination);
  }
  const result = sh(script, ["--prefix", prefix]);
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(readdirSync(outside), []);
  for (const destination of destinations) assert.ok(lstatSync(destination).isFile(), destination);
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
  const unpack = temp();
  assert.equal(spawnSync("tar", ["-xzf", made.path, "-C", unpack]).status, 0);
  const shipped = join(unpack, `demo-1.2.3-linux-${made.arch}`, "install.sh");
  for (const [args, said] of [[[], /Installed demo 1\.2\.3/], [["--tarball", made.path], /Checksum OK/]]) {
    const prefix = join(temp(), "prefix");
    const result = sh(shipped, ["--prefix", prefix, ...args]);
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.stdout, said);
    assert.ok(existsSync(join(prefix, "bin", "demo")));
  }
});

test("a wrong command line or system exits 2, a missing program 1", () => {
  assert.throws(() => packFromArguments(["--nope", "x"]), { exitCode: 2 });
  assert.throws(() => packFromArguments([]), { exitCode: 2 });
  const on = (system) => () => packLinuxInstaller({ spec, binary: join(temp(), "absent"), license: "x", outDir: "x", run: () => ({ status: 0, stdout: `${system}\n` }) });
  assert.throws(on("Darwin"), { exitCode: 2 });
  assert.throws(on("Linux"), (error) => error.exitCode === undefined && /no executable/.test(error.message));
});
