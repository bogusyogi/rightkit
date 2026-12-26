import assert from "node:assert/strict";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { assertDistTag, distTagFor, parseArgs, publishLocalNpm, toolCommand } from "./publish-local-npm.mjs";

const SHA = "a".repeat(40);
const manifest = { name: "@rightkit/ci", version: "9.9.9" };

const GATE_TOML = '[workspace.release-package]\ndir = "packages/release"\n\n[workspace.vault-web]\ndir = "packages/vault-web"\n';

function fakeHost({ packedManifest = manifest } = {}) {
  const calls = [];
  let published = false; let sha1 = null; let tag = null;
  const run = (command, args, options = {}) => {
    calls.push({ command, args, env: options.env });
    if (command === "git") {
      if (args[0] === "rev-parse") return { status: 0, stdout: `${SHA}\n` };
      if (args[0] === "show" && args[1].endsWith(":.gate.toml")) return { status: 0, stdout: GATE_TOML };
      if (args[0] === "show") return { status: 0, stdout: JSON.stringify(manifest) };
      return { status: 0, stdout: "" };
    }
    if (command === "curl") {
      if (!published) return { status: 0, stdout: "{}\n404" };
      const { version } = packedManifest;
      if (!args.at(-1).endsWith(`/${version}`) && !args.at(-1).endsWith(`/${manifest.version}`)) return { status: 0, stdout: JSON.stringify({ versions: { [version]: {} }, "dist-tags": { [tag ?? "latest"]: version } }) };
      return { status: 0, stdout: `${JSON.stringify({ version: manifest.version, dist: { shasum: sha1 } })}\n200` };
    }
    if (command === process.execPath) return { status: 0 };
    if (/(^|\\)tar(\.exe)?$/.test(command)) return { status: 0, stdout: JSON.stringify(packedManifest) };
    const inner = command.endsWith("cmd.exe") ? args.slice(3) : [command, ...args];
    if (inner[0] === "pnpm" && inner[1] === "pack") {
      fs.writeFileSync(path.join(inner[inner.indexOf("--pack-destination") + 1], "packed.tgz"), "packed bytes");
      return { status: 0, stdout: "" };
    }
    if (inner[0] === "npm" && inner[1] === "publish") {
      published = true;
      sha1 = sha1Of(fs.readFileSync(inner[2]));
      tag = inner.includes("--tag") ? inner[inner.indexOf("--tag") + 1] : null;
      return { status: 0, stdout: "" };
    }
    return { status: 0, stdout: "" };
  };
  return { run, calls };
}
// A checkout that was installed once, so its pnpm store is known.
function installedRepo() {
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), "pln-repo-"));
  fs.mkdirSync(path.join(repo, "node_modules"));
  fs.writeFileSync(path.join(repo, "node_modules", ".modules.yaml"), '{ "storeDir": "/x/store/v10" }\n');
  return repo;
}
const sha1Of = (bytes) => crypto.createHash("sha1").update(bytes).digest("hex");

function archive() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "pln-"));
  const file = path.join(dir, "rightkit-ci-9.9.9.tgz");
  fs.writeFileSync(file, "packed bytes");
  return file;
}

test("on Windows npm and pnpm start through cmd.exe; elsewhere and for other programs they start as they are", () => {
  assert.deepEqual(toolCommand("npm", ["publish", "x.tgz"], "win32", "C:\\Windows\\system32\\cmd.exe"), ["C:\\Windows\\system32\\cmd.exe", ["/d", "/s", "/c", "npm", "publish", "x.tgz"]]);
  assert.deepEqual(toolCommand("npm", ["publish"], "darwin"), ["npm", ["publish"]]);
  assert.deepEqual(toolCommand("git", ["status"], "win32"), ["git", ["status"]]);
});

test("Windows publishes with the account's own npm sign-in file and never reads a token", () => {
  const { host, run } = gateHost();
  let tokenRead = false;
  const file = archive();
  const admit = () => ({ ok: true, problems: [], facts: { archiveSha256: sha256Of(fs.readFileSync(file)), storedFile: file } });
  const out = publishLocalNpm(GATE_ARGS(file), {
    run, admit, log: () => {}, platform: "win32", npmrc: () => "C:\\Users\\someone\\.npmrc", exists: () => true,
    readToken: () => { tokenRead = true; return "secret"; }, verifyTries: 1, verifyDelaySeconds: 0,
  });
  assert.equal(tokenRead, false);
  const pub = host.calls.find((c) => c.args.includes("publish"));
  assert.ok(pub.command.endsWith("cmd.exe"));
  assert.equal(pub.args[pub.args.indexOf("--userconfig") + 1], "C:\\Users\\someone\\.npmrc");
  assert.equal(pub.env, undefined);
  assert.equal(out.version, "9.9.9");
  // Git Bash puts its own tar first on PATH, and that one cannot open a Windows path.
  const tars = host.calls.map((c) => c.command).filter((command) => /tar(\.exe)?$/.test(command));
  assert.ok(tars.length > 0 && tars.every((command) => /\\System32\\tar\.exe$/.test(command)), tars.join(", "));
});

test("Windows without an npm sign-in, and any host other than the Mac or Windows, publish nothing", () => {
  assert.throws(() => publishLocalNpm(["npm", "--package", "@rightkit/ci", "--commit", SHA], { run: fakeHost().run, platform: "win32", npmrc: () => "C:\\none\\.npmrc", exists: () => false }), /does not exist: run npm login/);
  assert.throws(() => publishLocalNpm(["npm", "--package", "@rightkit/ci", "--commit", SHA], { run: fakeHost().run, platform: "linux" }), /runs on the Mac .* or Windows/);
});

test("--archive must be the commit's package at its version", () => {
  const { host, run } = gateHost("9.9.8");
  assert.throws(() => publishLocalNpm(GATE_ARGS(archive()), win(run)), /is @rightkit\/release@9\.9\.8, not /);
  assert.ok(!host.calls.some((c) => c.args.includes("publish")));
});

test("--archive of a package the gate does not vouch for is refused before anything runs", () => {
  const host = fakeHost();
  assert.throws(() => publishLocalNpm(["npm", "--package", "@rightkit/ci", "--commit", SHA, "--archive", archive()], win(host.run)), /--archive is only for @rightkit\/release/);
  assert.equal(host.calls.length, 0);
});

const GATE_ARGS = (file) => ["npm", "--package", "@rightkit/release", "--commit", SHA, "--archive", file];
const gateHost = (packedVersion = "9.9.9") => {
  const gate = { name: "@rightkit/release", version: "9.9.9" };
  const host = fakeHost({ packedManifest: { ...gate, version: packedVersion } });
  const run = (command, args, options) => (command === "git" && args[0] === "show" && !args[1].endsWith(".gate.toml") ? { status: 0, stdout: JSON.stringify(gate) } : host.run(command, args, options));
  return { host, run };
};
const sha256Of = (bytes) => crypto.createHash("sha256").update(bytes).digest("hex");
const win = (run) => ({ run, log: () => {}, platform: "win32", npmrc: () => "x", exists: () => true, verifyTries: 1, verifyDelaySeconds: 0 });

test("the gate package is refused before any credential is used when the gate's stored output does not admit the archive", () => {
  const { host, run } = gateHost();
  const asked = [];
  const admit = (input) => { asked.push(input); return { ok: false, problems: ["stale or foreign archive: no output the gate stored has that SHA-256"], facts: {} }; };
  assert.throws(() => publishLocalNpm(GATE_ARGS(archive()), { ...win(run), admit }), /is not published without the gate's own stored output .*NN31.*stale or foreign archive/);
  assert.equal(asked.length, 1);
  assert.equal(asked[0].workspace, "release-package");
  assert.ok(!host.calls.some((c) => c.args.includes("publish")));
});

test("the gate package without --archive is refused before any child process starts", () => {
  const { host, run } = gateHost();
  assert.throws(() => publishLocalNpm(["npm", "--package", "@rightkit/release", "--commit", SHA], win(run)), /--archive .* is required for @rightkit\/release.*gate stored/);
  assert.deepEqual(host.calls, []);
});

test("the gate package publishes the admitted archive without install, workspace build or pack", () => {
  const { host, run } = gateHost();
  const file = archive();
  const admit = ({ archiveFile }) => ({ ok: true, problems: [], facts: { archiveSha256: sha256Of(fs.readFileSync(archiveFile)), storedFile: "D:\\gate\\store\\release.tgz" } });
  const logged = [];
  const out = publishLocalNpm(GATE_ARGS(file), { ...win(run), log: (m) => logged.push(m), admit });
  assert.equal(out.name, "@rightkit/release");
  const argvs = host.calls.map((c) => (c.command.endsWith("cmd.exe") ? c.args.slice(3) : [c.command, ...c.args]));
  assert.ok(argvs.some((a) => a[0] === "npm" && a[1] === "publish"));
  for (const a of argvs) {
    assert.ok(!["pnpm", "pack", "install"].includes(a[0]) && !a.includes("install") && !a.includes("-r") && !a.includes("pack"), `rebuild call: ${a.join(" ")}`);
  }
  assert.ok(!argvs.some((a) => a[0] === "git" && a[1] === "archive"));
  assert.ok(logged.some((m) => m.includes("admitted D:\\gate\\store\\release.tgz sha256 ")));
});

test("an archive that changes between the gate's admission and the publish is refused before npm publish", () => {
  const { host, run } = gateHost();
  const admit = ({ archiveFile }) => {
    const admittedSha = sha256Of(fs.readFileSync(archiveFile));
    fs.writeFileSync(archiveFile, "swapped bytes");
    return { ok: true, problems: [], facts: { archiveSha256: admittedSha, storedFile: "x" } };
  };
  assert.throws(() => publishLocalNpm(GATE_ARGS(archive()), { ...win(run), admit }), /changed between the gate's admission .* and the publish/);
  assert.ok(!host.calls.some((c) => c.args.includes("publish")));
});

test("a package other than the gate package still publishes without asking the gate", () => {
  const host = fakeHost();
  const out = publishLocalNpm(["npm", "--package", "@rightkit/ci", "--commit", SHA, "--repo", installedRepo()], { ...win(host.run), admit: () => { throw new Error("the gate must not be asked"); } });
  assert.equal(out.name, "@rightkit/ci");
});

test("L306: the check before a publish names one workspace, never the whole repository, which the gate refuses", () => {
  const named = (name) => {
    const own = { name, version: "9.9.9" };
    const host = fakeHost({ packedManifest: own });
    const run = (command, args, options) => (command === "git" && args[0] === "show" && !args[1].endsWith(".gate.toml") ? { status: 0, stdout: JSON.stringify(own) } : host.run(command, args, options));
    publishLocalNpm(["npm", "--package", name, "--commit", SHA, "--repo", installedRepo()], win(run));
    const asked = host.calls.filter((c) => c.command === process.execPath && c.args.includes("--to"));
    assert.equal(asked.length, 1);
    return asked[0].args.slice(1);
  };
  assert.deepEqual(named("@rightkit/vault-web"), ["--to", "check", "--workspace", "vault-web", "--commit", SHA]);
  assert.deepEqual(named("@rightkit/ci"), ["--to", "check", "--workspace", "release-package", "--commit", SHA], "a package with no workspace of its own");
});

test("a pre-release publishes only under a named dist-tag that is not latest; the origin/main and gate admission checks are unchanged", () => {
  const rc = { name: "@rightkit/release", version: "0.6.120-rc.1" };
  const rcHost = () => {
    const host = fakeHost({ packedManifest: rc });
    const run = (command, args, options) => (command === "git" && args[0] === "show" && !args[1].endsWith(".gate.toml") ? { status: 0, stdout: JSON.stringify(rc) } : host.run(command, args, options));
    return { host, run };
  };
  const argvOf = (host) => host.calls.map((c) => (c.command.endsWith("cmd.exe") ? c.args.slice(3) : [c.command, ...c.args]));
  const admitted = [];
  const admit = (asked) => { admitted.push(asked); return { ok: true, problems: [], facts: { archiveSha256: sha256Of(fs.readFileSync(asked.archiveFile)), storedFile: "release.tgz" } }; };

  // No tag, or latest: refused before the registry, the gate or npm is asked.
  for (const [extra, why] of [[[], /is a pre-release: name its dist-tag with --tag/], [["--tag", "latest"], /cannot be published as `latest`/]]) {
    const { host, run } = rcHost();
    assert.throws(() => publishLocalNpm([...GATE_ARGS(archive()), ...extra], { ...win(run), admit }), why);
    assert.ok(!argvOf(host).some((a) => a[0] === "curl" || a[1] === "publish"), "nothing was asked or published");
  }
  assert.equal(admitted.length, 0);

  // --tag rc: published under rc, after the same ancestor check and the same gate admission.
  const { host, run } = rcHost();
  const logged = [];
  const out = publishLocalNpm([...GATE_ARGS(archive()), "--tag", "rc"], { ...win(run), log: (m) => logged.push(m), admit });
  assert.deepEqual([out.version, out.tag], ["0.6.120-rc.1", "rc"]);
  const argvs = argvOf(host);
  const pub = argvs.find((a) => a[0] === "npm" && a[1] === "publish");
  assert.equal(pub[pub.indexOf("--tag") + 1], "rc");
  const ancestor = argvs.findIndex((a) => a[0] === "git" && a[1] === "merge-base" && a.includes("origin/main"));
  assert.ok(ancestor >= 0 && ancestor < argvs.indexOf(pub), "the commit is checked against origin/main before the publish");
  assert.equal(admitted.length, 1);
  assert.equal(admitted[0].workspace, "release-package");
  assert.equal(admitted[0].version, "0.6.120-rc.1");
  assert.ok(logged.some((m) => m.includes("under dist-tag rc")));

  // A full release publishes with no --tag unless one is named, and a named one is passed through.
  const plain = fakeHost();
  publishLocalNpm(["npm", "--package", "@rightkit/ci", "--commit", SHA, "--repo", installedRepo()], win(plain.run));
  assert.ok(!argvOf(plain).find((a) => a[1] === "publish").includes("--tag"));
  const next = fakeHost();
  publishLocalNpm(["npm", "--package", "@rightkit/ci", "--commit", SHA, "--tag", "next", "--repo", installedRepo()], win(next.run));
  const nextPub = argvOf(next).find((a) => a[1] === "publish");
  assert.equal(nextPub[nextPub.indexOf("--tag") + 1], "next");

  // The tag is one safe word: nothing that reads as a version, an option or a shell fragment.
  for (const bad of ["1.2.3", "v1", "RC", "-rc", "rc;rm", "rc tag", "", undefined, "a".repeat(33)]) assert.throws(() => assertDistTag(bad), /--tag <dist-tag> must be/, String(bad));
  assert.throws(() => parseArgs(["npm", "--package", "@rightkit/ci", "--commit", SHA, "--tag"]), /--tag <dist-tag> must be/);
  assert.equal(assertDistTag("rc"), "rc");
  assert.equal(distTagFor("1.0.0", null), null);
  assert.equal(distTagFor("1.0.0-beta.2", "beta"), "beta");
});
