// The consumer jobs receive the archive produced by the gate, never a new pack.
import assert from "node:assert/strict";
import { spawnSync, execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { admitStoredGateRelease, main as admitArchive, readGateStored } from "../../packages/release/gate-release-admission.mjs";
import { GATE_COMMIT } from "../../packages/release/gate/gate-pin.mjs";
import { nativeJourney } from "./gate-native-journey.mjs";
import { cargoJourney } from "./hosted/gate-cargo-e2e.mjs";
import { engineRegressions } from "./hosted/gate-engine-regressions.mjs";
import { candidateIdentity, hosts, qualification } from "./gate-native-result.mjs";

const repo = fileURLToPath(new URL("../../", import.meta.url));
const { GITHUB_SHA: commit, RUNNER_TEMP: temp, RUSTRIGHT: engine } = process.env;
const git = (...args) => execFileSync("git", args, { cwd: repo, encoding: "utf8" }).trim();
assert.equal(git("rev-parse", "HEAD"), commit);
assert.equal(commit, process.env.REQUESTED);
assert.equal(engine, GATE_COMMIT);
const tree = git("rev-parse", "HEAD^{tree}");
const workspace = "release-package";
const dir = path.join(temp, "candidate");
const archiveFile = path.join(dir, "rightkit-release.tgz");
const hash = (p) => createHash("sha256").update(fs.readFileSync(p)).digest("hex");
const env = { ...process.env, GATE_HOME: path.join(temp, "gate-home"),
  RK_GATE: path.join(temp, "gate-bin", process.platform === "win32" ? "gate.exe" : "gate") };
const version = JSON.parse(fs.readFileSync(path.join(repo, "packages/release/package.json"))).version;
const receipt = path.join(dir, "admission.json");
const readIdentity = () => candidateIdentity({ record: JSON.parse(fs.readFileSync(receipt)), commit, tree, version, engine,
  archiveSha256: hash(archiveFile), run: env.GITHUB_RUN_ID, attempt: env.GITHUB_RUN_ATTEMPT });
const write = (file, value) => fs.writeFileSync(file, JSON.stringify(value, null, 2) + "\n", { flag: "wx" });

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
  assert.equal(admitArchive(["--archive", archiveFile, "--repo", repo, "--commit", commit,
    "--workspace", workspace, "--version", version, "--record", receipt], { env }), 0);
  readIdentity();
  const wrong = path.join(temp, "altered.tgz");
  fs.copyFileSync(archiveFile, wrong);
  fs.appendFileSync(wrong, "changed");
  const refused = admitStoredGateRelease({ ...request, archiveFile: wrong });
  assert.equal(refused.ok, false);
  assert.match(refused.problems.join("\n"), /stale or foreign archive/);
  assert.equal(readGateStored({ repo, env, commit, workspace: "unknown-workspace" }).ok, false);
  fs.appendFileSync(process.env.GITHUB_OUTPUT, "digest=" + hash(archiveFile) + "\n");
  console.log("Admitted", commit, tree, version, hash(archiveFile));
} else if (process.argv[2] === "verify") {
  const identity = readIdentity();
  assert.equal(identity.archiveSha256, env.EXPECTED_DIGEST);
  const reports = hosts.map((host) => JSON.parse(fs.readFileSync(path.join(temp, host, "native.json"))));
  write(path.join(dir, "qualification.json"), qualification(identity, reports));
  console.log("Qualified", hosts, identity);
} else {
  assert.equal(process.argv[2], "consume");
  assert.ok(hosts.includes(process.platform));
  const identity = readIdentity();
  assert.equal(identity.archiveSha256, env.EXPECTED_DIGEST);
  execFileSync("tar", ["-xzf", path.basename(archiveFile)], { cwd: dir });
  const pkg = path.join(dir, "package");
  const manifest = JSON.parse(fs.readFileSync(path.join(pkg, "package.json")));
  assert.equal(manifest.name, "@rightkit/release");
  assert.equal(manifest.version, version);
  const bin = path.join(pkg, manifest.bin["rightkit-gate"]);
  assert.equal((await import(pathToFileURL(path.join(pkg, "gate/gate-pin.mjs")))).GATE_COMMIT, engine);
  function run(args, exit, expected, cwd = repo, revision = commit, environment = env) {
    console.log("Running packed launcher", process.platform, revision, args.join(" "));
    const r = spawnSync(process.execPath, [bin, ...args, "--repo", cwd, "--commit", revision], { env: environment, cwd, encoding: "utf8" });
    if (r.error) throw r.error;
    console.log(r.stdout, r.stderr);
    assert.equal(r.status, exit);
    assert.match(r.stdout + r.stderr, expected);
    if (!exit) assert.ok(r.stdout.includes("commit " + engine + ","));
  }
  run(["--to", "preflight"], 2, /not under RUNNER_TEMP\/gate-bin/, repo, commit, { ...env, RK_GATE: process.execPath });
  run(["--to", "package"], 2, /unsupported stage/);
  run(["--to", "ci", "--workspace", workspace], 2, /cannot be limited to a workspace/);
  run(["--to", "ci-only", "--workspace", workspace], 2, /cannot be limited to a workspace/);
  run(["--to", "preflight"], 0, /--to preflight: pass/);
  // Retain the RightKit workspace regression. Its syntax check alone cannot prove a Rust build.
  run(["--to", "compile", "--workspace", workspace], 0, /--to compile: pass/);
  const bad = spawnSync(env.RK_GATE, ["stored", ".", "--commit", commit, "--workspace", "unknown-workspace"], { env, cwd: repo, encoding: "utf8" });
  assert.equal(bad.status, 2);
  assert.match(bad.stderr, /unknown workspace/);
  const gate = hash(env.RK_GATE);
  const journey = await nativeJourney({ pkg, env, run, engine });
  const cargo = await cargoJourney({ pkg, env, run, engine });
  const regressions = engineRegressions({ engine, gate: env.RK_GATE, workspace: env.GITHUB_WORKSPACE });
  assert.equal(hash(env.RK_GATE), gate);
  assert.deepEqual(readIdentity(), identity);
  const checker = hash(path.join(temp, "gate-bin", process.platform === "win32" ? "gate-standard.exe" : "gate-standard"));
  write(path.join(temp, "native.json"), { schema: "rightkit.gate-native/1", ok: true, platform: process.platform,
    identity, gate, checker, journey, cargo, regressions });
  console.log("Accepted", process.platform, commit, tree, hash(archiveFile));
}
