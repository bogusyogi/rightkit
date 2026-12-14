// The consumer jobs receive the archive produced by the gate, never a new pack.
import assert from "node:assert/strict";
import { spawnSync, execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { admitStoredGateRelease, main as admitArchive, readGateStored } from "../../packages/release/gate-release-admission.mjs";
import { GATE_COMMIT } from "../../packages/release/gate/gate-pin.mjs";

const repo = fileURLToPath(new URL("../../", import.meta.url));
const { GITHUB_SHA: commit, RUNNER_TEMP: temp, RUSTRIGHT: engine } = process.env;
const git = (...args) => execFileSync("git", args, { cwd: repo, encoding: "utf8" }).trim();
assert.equal(git("rev-parse", "HEAD"), commit);
assert.equal(engine, GATE_COMMIT);
const tree = git("rev-parse", "HEAD^{tree}");
const workspace = "release-package";
const dir = path.join(temp, "candidate");
const archiveFile = path.join(dir, "rightkit-release.tgz");
const hash = (p) => createHash("sha256").update(fs.readFileSync(p)).digest("hex");
const env = { ...process.env, GATE_HOME: path.join(temp, "gate-home"),
  RK_GATE: path.join(temp, "gate-bin", process.platform === "win32" ? "gate.exe" : "gate") };
const version = JSON.parse(fs.readFileSync(path.join(repo, "packages/release/package.json"))).version;

if (process.argv[2] === "produce") {
  fs.mkdirSync(dir);
  execFileSync(env.RK_GATE, ["ci", ".", "--to", "package", "--commit", commit, "--workspace", workspace, "--json"],
    { env, cwd: repo, stdio: "inherit" });
  const stored = readGateStored({ repo, env, commit, workspace });
  assert.ok(stored.ok, stored.problems.join("\n"));
  assert.equal(stored.entries.length, 1);
  const [entry] = stored.entries;
  assert.equal(entry.rel, path.basename(archiveFile));
  fs.copyFileSync(path.join(entry.folder, entry.rel), archiveFile, fs.constants.COPYFILE_EXCL);
  const request = { archiveFile, repo, commit, workspace, version, env };
  const receipt = path.join(dir, "admission.json");
  assert.equal(admitArchive(["--archive", archiveFile, "--repo", repo, "--commit", commit,
    "--workspace", workspace, "--version", version, "--record", receipt], { env }), 0);
  assert.equal(JSON.parse(fs.readFileSync(receipt)).archiveSha256, hash(archiveFile));
  const wrong = path.join(temp, "altered.tgz");
  fs.copyFileSync(archiveFile, wrong);
  fs.appendFileSync(wrong, "changed");
  const refused = admitStoredGateRelease({ ...request, archiveFile: wrong });
  assert.equal(refused.ok, false);
  assert.match(refused.problems.join("\n"), /stale or foreign archive/);
  assert.equal(readGateStored({ repo, env, commit, workspace: "unknown-workspace" }).ok, false);
  fs.appendFileSync(process.env.GITHUB_OUTPUT, "digest=" + hash(archiveFile) + "\n");
  console.log("Admitted", commit, tree, version, hash(archiveFile));
} else {
  assert.equal(process.argv[2], "consume");
  assert.equal(hash(archiveFile), process.env.EXPECTED_DIGEST);
  const record = JSON.parse(fs.readFileSync(path.join(dir, "admission.json")));
  assert.equal(record.schema, "rightkit.gate-release-admission/1");
  assert.equal(record.ok, true);
  assert.equal(record.unit, "@rightkit/release");
  assert.equal(record.commit, commit);
  assert.equal(record.tree, tree);
  assert.equal(record.version, version);
  assert.equal(record.archiveSha256, hash(archiveFile));
  assert.equal(record.workspace, workspace);
  execFileSync("tar", ["-xzf", path.basename(archiveFile)], { cwd: dir });
  const pkg = path.join(dir, "package");
  const manifest = JSON.parse(fs.readFileSync(path.join(pkg, "package.json")));
  assert.equal(manifest.name, "@rightkit/release");
  assert.equal(manifest.version, version);
  const bin = path.join(pkg, manifest.bin["rightkit-gate"]);
  assert.equal((await import(pathToFileURL(path.join(pkg, "gate/gate-pin.mjs")))).GATE_COMMIT, engine);
  function run(args, exit, expected) {
    console.log("Running packed launcher", process.platform, commit, args.join(" "));
    const r = spawnSync(process.execPath, [bin, ...args, "--repo", repo, "--commit", commit], { env, cwd: repo, encoding: "utf8" });
    if (r.error) throw r.error;
    console.log(r.stdout, r.stderr);
    assert.equal(r.status, exit);
    assert.match(r.stdout + r.stderr, expected);
    if (!exit) assert.ok(r.stdout.includes("commit " + engine + ","));
  }
  run(["--to", "check"], 0, /--to check: pass/);
  run(["--to", "compile", "--workspace", workspace], 0, /--to compile: pass/);
  run(["--to", "ci", "--workspace", workspace], 2, /cannot be limited to a workspace/);
  const bad = spawnSync(env.RK_GATE, ["stored", ".", "--commit", commit, "--workspace", "unknown-workspace"], { env, cwd: repo, encoding: "utf8" });
  assert.equal(bad.status, 2);
  assert.match(bad.stderr, /unknown workspace/);
  console.log("Accepted", process.platform, commit, tree, hash(archiveFile));
}
