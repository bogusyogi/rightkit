// One producer, two native consumers and one joined verdict. Never repack for promotion.
import assert from "node:assert/strict";
import { spawnSync, execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { admitStoredGateRelease, main as admitArchive, readGateStored, gateAdmissionRecord } from "../../packages/release/gate-release-admission.mjs";
import { GATE_COMMIT } from "../../packages/release/gate/gate-pin.mjs";
import { nativeJourney } from "./gate-native-journey.mjs";
import { candidateIdentity } from "./gate-native-result.mjs";
import * as scannerOwner from "../../packages/release/secret-scan.mjs";
import { readArchiveEntries, scanArchiveForSecrets } from "./archive-secret-scan.mjs";
import { GATE_DISTRIBUTION_UNITS, GATE_QUALIFICATION_HOSTS, GATE_QUALIFICATION_SCHEMA, fileSha256, validateJourneySummary, validateLiveCIOnly, validateGateQualification } from "./gate-qualification.mjs";
import { cargoJourney } from "./hosted/gate-cargo-e2e.mjs";
import { engineRegressions } from "./hosted/gate-engine-regressions.mjs";
import { archiveTool } from "./registry-consumer.mjs";

const repo = fileURLToPath(new URL("../../", import.meta.url));
const { GITHUB_SHA: commit, RUNNER_TEMP: temp, RUSTRIGHT: engine } = process.env;
const git = (...args) => execFileSync("git", args, { cwd: repo, encoding: "utf8", windowsHide: true }).trim();
assert.equal(git("rev-parse", "HEAD"), commit);
assert.equal(commit, process.env.REQUESTED);
assert.equal(engine, GATE_COMMIT);
const tree = git("rev-parse", "HEAD^{tree}");
const workspace = "release-package";
const dir = path.join(temp, "candidate"), packDir = path.join(dir, "packed");
const archiveFile = path.join(packDir, "rightkit-release.tgz");
const env = { ...process.env, GATE_HOME: path.join(temp, "gate-home"), RK_GATE: path.join(temp, "gate-bin", process.platform === "win32" ? "gate.exe" : "gate") };
const engineRepo = path.join(path.dirname(repo), "rustright");
const inventory = path.join(engineRepo, "testkit", "manifest.json");
const read = (file) => JSON.parse(fs.readFileSync(file, "utf8"));
const write = (file, doc) => { fs.mkdirSync(path.dirname(file), { recursive: true }); fs.writeFileSync(file, JSON.stringify(doc, null, 2) + "\n"); };
const version = read(path.join(repo, "packages/release/package.json")).version;
const runIdentity = { runId: process.env.GITHUB_RUN_ID, runAttempt: process.env.GITHUB_RUN_ATTEMPT };
assert.match(runIdentity.runId, /^[1-9][0-9]*$/);
assert.match(runIdentity.runAttempt, /^[1-9][0-9]*$/);
const exact = (unit) => ({ name: unit.name, version: unit.version, file: unit.file, sha256: unit.sha256 });
const importFile = (file) => import(pathToFileURL(file));

function readCandidate() {
  const manifest = read(path.join(packDir, "manifest.json"));
  assert.equal(manifest.schema, 1);
  assert.equal(manifest.commit, commit);
  assert.equal(manifest.registry, "npm");
  assert.equal(manifest.runId, runIdentity.runId);
  assert.equal(manifest.runAttempt, runIdentity.runAttempt);
  assert.deepEqual(manifest.units.map((unit) => unit.name), GATE_DISTRIBUTION_UNITS);
  for (const unit of manifest.units) assert.equal(fileSha256(path.join(packDir, unit.file)), unit.sha256);
  assert.equal(fileSha256(path.join(dir, "testkit-manifest.json")), fileSha256(inventory));
  const record = read(path.join(dir, "stored-admission.json"));
  assert.equal(record.schema, "rightkit.gate-release-admission/1");
  assert.equal(record.ok, true);
  assert.equal(record.commit, commit);
  assert.equal(record.tree, tree);
  assert.equal(record.version, version);
  assert.equal(record.archiveSha256, manifest.units[0].sha256);
  return manifest;
}

async function produce() {
  fs.mkdirSync(packDir, { recursive: true });
  execFileSync(env.RK_GATE, ["ci", ".", "--to", "package", "--commit", commit, "--workspace", workspace, "--json"], { env, cwd: repo, stdio: "inherit", windowsHide: true });
  const stored = readGateStored({ repo, env, commit, workspace });
  assert.ok(stored.ok, stored.problems.join("\n"));
  assert.equal(stored.entries.length, GATE_DISTRIBUTION_UNITS.length);
  const units = [];
  for (const [i, name] of GATE_DISTRIBUTION_UNITS.entries()) {
    const file = i === 0 ? "rightkit-release.tgz" : "rightkit-ci.tgz";
    const entries = stored.entries.filter((entry) => entry.rel === file);
    assert.equal(entries.length, 1);
    const [entry] = entries, destination = path.join(packDir, file);
    fs.copyFileSync(path.join(entry.folder, entry.rel), destination, fs.constants.COPYFILE_EXCL);
    assert.equal(fileSha256(destination), entry.digest);
    const pkg = JSON.parse(readArchiveEntries(fs.readFileSync(destination), { root: "package" }).find((row) => row.path === "package.json").bytes);
    assert.equal(pkg.name, name);
    const source = i === 0 ? "release" : "ci";
    assert.equal(pkg.version, read(path.join(repo, "packages", source, "package.json")).version);
    units.push({ name, version: pkg.version, dir: `packages/${source}`, file, sha256: entry.digest, size: fs.statSync(destination).size });
  }
  write(path.join(packDir, "manifest.json"), { schema: 1, registry: "npm", commit, ...runIdentity, units });
  write(path.join(dir, "stored-outputs.json"), gateAdmissionRecord({ commit, stored }));
  fs.copyFileSync(inventory, path.join(dir, "testkit-manifest.json"));
  const receipt = path.join(dir, "stored-admission.json");
  assert.equal(admitArchive(["--archive", archiveFile, "--repo", repo, "--commit", commit, "--workspace", workspace, "--version", version, "--record", receipt], { env }), 0);
  const altered = path.join(temp, "altered.tgz");
  fs.copyFileSync(archiveFile, altered);
  fs.appendFileSync(altered, "changed");
  const refused = admitStoredGateRelease({ archiveFile: altered, repo, commit, workspace, version, env });
  assert.equal(refused.ok, false);
  assert.match(refused.problems.join("\n"), /stale or foreign archive/);
  assert.equal(readGateStored({ repo, env, commit, workspace: "unknown-workspace" }).ok, false);
  fs.appendFileSync(process.env.GITHUB_OUTPUT, `digest=${fileSha256(archiveFile)}\n`);
  console.log("Stored candidate", commit, tree, units.map((unit) => `${unit.name}@${unit.version}:${unit.sha256}`).join(" "));
}

async function exerciseGenerator(generatorDir, evidence) {
  const { RUSTRIGHT_GATE, GATE_FLOOR_SCRIPT, validateManifest } = await importFile(path.join(generatorDir, "manifest.mjs"));
  const { renderLanes } = await importFile(path.join(generatorDir, "sync.mjs"));
  assert.equal(RUSTRIGHT_GATE.commit, engine);
  const common = { schemaVersion: 1, compile: "github-actions-only", matrix: { os: ["macos-latest", "windows-2025"], node: ["26"] }, packageManager: "pnpm@12.29.0", templateVersion: "1.0.0" };
  const fixtures = [
    ["node", { ...common, lanes: ["ci"] }],
    ["hybrid", { ...common, profile: "rust-hybrid", gate: { path: "tools/gate" }, lanes: ["ci", "release-candidate"], candidate: { os: ["macos-latest"], buildScript: "build", checkScript: "check", artifactRoot: "dist", admissionScript: "admit", stageSummaryScript: "summary" } }],
  ];
  let executed = 0;
  for (const [name, manifest] of fixtures) {
    assert.deepEqual(validateManifest(manifest).errors, []);
    const fixture = path.join(evidence, "generated", name);
    fs.mkdirSync(fixture, { recursive: true });
    write(path.join(fixture, "package.json"), { name: `gate-${name}`, devDependencies: { "@rightkit/release": version } });
    for (const rendered of renderLanes(manifest, fixture)) {
      assert.match(rendered.content, /workflow_dispatch:/);
      assert.doesNotMatch(rendered.content, /^  (?:push|pull_request|schedule):/m);
      assert.ok(rendered.content.includes(engine), "generated workflow lost the exact engine pin");
      assert.match(rendered.content, /expected_sha/);
      assert.match(rendered.content, /expected_tree/);
      assert.match(rendered.content, /floor\.json/);
      assert.match(rendered.content, /rightkit-gate/);
      fs.writeFileSync(path.join(fixture, path.basename(rendered.filename)), rendered.content);
      executed++;
    }
  }
  return { executed, floor: GATE_FLOOR_SCRIPT };
}

async function consume() {
  const manifest = readCandidate();
  assert.equal(manifest.units[0].sha256, process.env.EXPECTED_DIGEST);
  const host = process.platform === "win32" ? "windows" : process.platform === "darwin" ? "macos" : null;
  assert.ok(host, "consumer must execute on Windows or macOS");
  const evidence = path.join(temp, "gate-proof");
  fs.mkdirSync(evidence, { recursive: true });
  const consumed = path.join(temp, "gate-consumed"), unpacked = new Map(), scans = new Map();
  for (const unit of manifest.units) {
    const file = path.join(packDir, unit.file);
    const scan = await scanArchiveForSecrets({ file, registry: "npm", name: unit.name, version: unit.version, scratchRoot: temp, scannerOwner });
    write(path.join(evidence, `${unit.name.split("/")[1]}-archive-scan.json`), scan);
    assert.equal(scan.status, "pass", scan.problems.join("\n"));
    assert.equal(scan.archiveSha256, unit.sha256);
    scans.set(unit.name, scan);
    const target = path.join(consumed, unit.name.split("/")[1]);
    fs.mkdirSync(target, { recursive: true });
    // The strict archive reader above rejected links, absolute paths and path traversal before extraction.
    execFileSync(archiveTool(), ["-xzf", file, "-C", target], { windowsHide: true }); // GNU tar reads D: as a host
    unpacked.set(unit.name, path.join(target, "package"));
  }
  const pkg = unpacked.get("@rightkit/release"), generator = unpacked.get("@rightkit/ci");
  const packedManifest = read(path.join(pkg, "package.json"));
  assert.equal(packedManifest.name, "@rightkit/release");
  assert.equal(packedManifest.version, version);
  const bin = path.join(pkg, packedManifest.bin["rightkit-gate"]);
  assert.equal((await importFile(path.join(pkg, "gate/gate-pin.mjs"))).GATE_COMMIT, engine);
  const generated = await exerciseGenerator(generator, evidence);
  const journeys = path.join(evidence, "journeys");
  const result = spawnSync("go", ["run", "./cmd/qualify", "-repo", engineRepo, "-lanes", "all", "-rightkit-entry", bin, "-rightkit-archive", archiveFile, "-node", process.execPath, "-out", journeys], { env, cwd: path.join(engineRepo, "testkit"), stdio: "inherit", windowsHide: true });
  if (result.error) throw result.error;
  assert.equal(result.status, 0, "native journey qualification failed; retained logs identify every phase");
  const runs = fs.readdirSync(journeys).filter((name) => fs.existsSync(path.join(journeys, name, "summary.json")));
  assert.equal(runs.length, 1, "qualification must have exactly one candidate run");
  const summaryFile = path.join(journeys, runs[0], "summary.json"), summary = read(summaryFile);
  validateJourneySummary(summary, { engine, host, archiveSha256: manifest.units[0].sha256, manifest: read(inventory), manifestSha256: fileSha256(inventory) });
  fs.copyFileSync(summaryFile, path.join(evidence, "summary.json"));
  const actualGate = summary.artifacts.find((row) => row.name === "gate");
  env.RK_GATE = actualGate.path;
  assert.equal(fileSha256(env.RK_GATE), actualGate.sha256);
  execFileSync(process.execPath, ["--input-type=commonjs", "-e", generated.floor], { env, cwd: repo, windowsHide: true });
  let attempt = 0;
  function run(args, exit, expected, cwd = repo, revision = commit, environment = env) {
    const argv = [bin, ...args, "--repo", cwd, "--commit", revision, "--json"];
    const started = performance.now();
    const r = spawnSync(process.execPath, argv, { env: environment, cwd, encoding: "utf8", windowsHide: true });
    write(path.join(evidence, `launcher-${++attempt}.json`), { commit: revision, engine, gateSha256: actualGate.sha256, archiveSha256: manifest.units[0].sha256, platform: process.platform, command: [process.execPath, ...argv], cwd, seconds: (performance.now() - started) / 1000, status: r.status, signal: r.signal, expectedExit: exit, error: r.error ? { code: r.error.code, message: r.error.message } : null, stdout: r.stdout ?? "", stderr: r.stderr ?? "" });
    if (r.error) throw r.error;
    console.log(r.stdout, r.stderr);
    assert.equal(r.status, exit);
    if (expected) assert.match(r.stdout + r.stderr, expected);
    const reply = JSON.parse(r.stdout);
    assert.equal(reply.door.exit_code, exit);
    if (exit === 0) assert.equal(reply.door.engine_commit, engine);
    return reply;
  }
  run(["--to", "preflight"], 2, /not under RUNNER_TEMP\/gate-bin/, repo, commit, { ...env, RK_GATE: process.execPath });
  run(["--to", "package"], 2, /unsupported stage/);
  run(["--to", "preflight"], 0);
  run(["--to", "compile", "--workspace", workspace], 0);
  run(["--to", "ci", "--workspace", workspace], 2);
  run(["--to", "ci-only", "--workspace", workspace], 2);
  const bad = spawnSync(env.RK_GATE, ["stored", ".", "--commit", commit, "--workspace", "unknown-workspace"], { env, cwd: repo, encoding: "utf8", windowsHide: true });
  assert.equal(bad.status, 2);
  assert.match(bad.stderr, /unknown workspace/);
  // Preserve PR2380's real standard, stale nested lock, stored reader and output-free test revocation proof.
  const probe = summary.artifacts.find((row) => row.name === "probe");
  assert.ok(probe && fileSha256(probe.path) === probe.sha256, "native observer changed after qualification");
  const journey = await nativeJourney({ pkg, env, run, engine, probe: probe.path });
  // Replay the SSOT-linked cases against the exact gate the packaged entry just ran.
  // A missing, skipped, duplicated or substituted result fails here and again at the join.
  const cargo = await cargoJourney({ pkg, env, run, engine });
  // RustRight's harness takes its programs by fixed names from one folder; the journey cache names the
  // gate by its key. Give the harness the same bytes under the name it reads, and nothing else.
  const replayBins = fs.mkdtempSync(path.join(temp, "regression-bins-"));
  const replayGate = path.join(replayBins, process.platform === "win32" ? "gate.exe" : "gate");
  fs.copyFileSync(actualGate.path, replayGate, fs.constants.COPYFILE_EXCL);
  assert.equal(fileSha256(replayGate), actualGate.sha256, "the replay would run another gate");
  const regressions = engineRegressions({ engine, gate: replayGate, workspace: path.dirname(engineRepo) });
  assert.equal(fileSha256(replayGate), actualGate.sha256, "the regression replay changed its gate");
  assert.equal(fileSha256(env.RK_GATE), actualGate.sha256, "the regression replay changed the qualified gate");
  assert.deepEqual(readCandidate(), manifest, "native consumption changed the admitted distribution");
  const manifestSha256 = fileSha256(path.join(packDir, "manifest.json"));
  const units = manifest.units.map((unit, i) => ({ ...exact(unit), archiveScan: scans.get(unit.name), bytesVerified: fileSha256(path.join(packDir, unit.file)) === unit.sha256, status: "pass", executed: i === 0 ? summary.subcase_counts.passed + attempt : generated.executed, ignored: 0, skipped: 0, consumer: { verified: true, qualification: i === 0 ? "real packaged launcher and native journeys" : "real packaged workflow generator", engine }, steps: i === 0 ? [{ command: "native packaged launcher journeys", executed: summary.subcase_counts.passed, failed: 0 }] : [{ command: "render node and hybrid workflows from packaged generator", executed: generated.executed, failed: 0 }] }));
  const standardFile = path.join(temp, "gate-bin", process.platform === "win32" ? "gate-standard.exe" : "gate-standard");
  const binaryIdentity = { commit: engine, gate_sha256: actualGate.sha256, standard_sha256: fileSha256(standardFile) };
  const identity = candidateIdentity({ record: read(path.join(dir, "stored-admission.json")), commit, tree, version, engine,
    archiveSha256: manifest.units[0].sha256, run: runIdentity.runId, attempt: runIdentity.runAttempt });
  write(path.join(evidence, "native.json"), { schema: "rightkit.gate-native/1", ok: true, platform: process.platform,
    identity, gate: binaryIdentity.gate_sha256, checker: binaryIdentity.standard_sha256, journey, cargo, regressions });
  write(path.join(evidence, "receipt.json"), { schema: 1, kind: "verify", host, registry: "npm", commit, manifestSha256, manifestRunId: manifest.runId, manifestRunAttempt: manifest.runAttempt, repository: process.env.GITHUB_REPOSITORY, ...runIdentity, engine: binaryIdentity, allowHostExclusion: [], allowNoTest: [], allowIgnored: [], allowMissingAssets: [], units });
  // The downloadable engine is the same executable the native journeys and launcher just used.
  fs.copyFileSync(actualGate.path, path.join(evidence, process.platform === "win32" ? "gate.exe" : "gate"));
  fs.copyFileSync(standardFile, path.join(evidence, process.platform === "win32" ? "gate-standard.exe" : "gate-standard"));
  console.log("Native candidate passed", host, commit, engine, actualGate.sha256);
}

// Only this separate workflow step receives the dispatch credential. Reuse the
// exact package, probe and engine just exercised by the native consumer.
async function live() {
  const manifest = readCandidate();
  assert.equal(manifest.units[0].sha256, process.env.EXPECTED_DIGEST);
  const host = process.platform === "win32" ? "windows" : process.platform === "darwin" ? "macos" : null;
  assert.ok(host, "live parent must execute on Windows or macOS");
  const evidence = path.join(temp, "gate-proof");
  const summary = read(path.join(evidence, "summary.json"));
  validateJourneySummary(summary, { engine, host, archiveSha256: manifest.units[0].sha256,
    manifest: read(inventory), manifestSha256: fileSha256(inventory) });
  const artifact = (name) => {
    const matching = summary.artifacts.filter((row) => row.name === name);
    assert.equal(matching.length, 1, `missing qualified ${name}`);
    const [selected] = matching;
    assert.equal(fileSha256(selected.path), selected.sha256, `qualified ${name} changed`);
    return selected;
  };
  const gate = artifact("gate"), probe = artifact("probe");
  assert.equal(fileSha256(summary.go_binary), summary.go_binary_sha256, "qualified Go tool changed");
  const pkg = path.join(temp, "gate-consumed", "release", "package");
  const packed = read(path.join(pkg, "package.json"));
  assert.equal(packed.name, "@rightkit/release"); assert.equal(packed.version, version);
  const entry = artifact("rightkit-launcher-entry");
  assert.equal(fileSha256(path.join(pkg, packed.bin["rightkit-gate"])), entry.sha256);
  env.RK_GATE = gate.path;
  const { liveCIOnly } = await import("./gate-live-ci-only.mjs");
  const report = await liveCIOnly({ pkg, env, engine, archiveSha256: manifest.units[0].sha256,
    fixtureCommit: process.env.CI_ONLY_FIXTURE, probe: probe.path, go: summary.go_binary,
    output: path.join(evidence, "dispatch.json") });
  validateLiveCIOnly(report, { host, commit, tree, engine, engineSha256: gate.sha256,
    archiveSha256: manifest.units[0].sha256, repository: process.env.GITHUB_REPOSITORY, ...runIdentity,
    childReportFile: path.join(evidence, "dispatch-child.json") });
  assert.deepEqual(readCandidate(), manifest, "live route changed the admitted distribution");
}

async function join() {
  const manifest = readCandidate(), destination = path.join(temp, "qualified");
  fs.cpSync(dir, destination, { recursive: true, errorOnExist: true, force: false });
  const hosts = {};
  for (const host of GATE_QUALIFICATION_HOSTS) {
    const source = path.join(temp, `native-${host}`);
    const proof = path.join(destination, "proofs", host, "summary.json"), receipt = path.join(destination, "receipts", host, "receipt.json");
    fs.mkdirSync(path.dirname(proof), { recursive: true });
    fs.mkdirSync(path.dirname(receipt), { recursive: true });
    fs.copyFileSync(path.join(source, "summary.json"), proof);
    const nativeFile = path.join(destination, "proofs", host, "native.json");
    fs.copyFileSync(path.join(source, "native.json"), nativeFile);
    const dispatchFile = path.join(destination, "proofs", host, "dispatch.json");
    for (const name of ["dispatch.json", "dispatch-child.json"]) fs.copyFileSync(path.join(source, name), path.join(destination, "proofs", host, name));
    fs.copyFileSync(path.join(source, "receipt.json"), receipt);
    const binaries = path.join(destination, "engines", host);
    fs.mkdirSync(binaries, { recursive: true });
    const suffix = host === "windows" ? ".exe" : "";
    for (const name of ["gate", "gate-standard"]) fs.copyFileSync(path.join(source, name + suffix), path.join(binaries, name + suffix));
    hosts[host] = { dispatch_sha256: fileSha256(dispatchFile), native_sha256: fileSha256(nativeFile), summary_sha256: fileSha256(proof), receipt_sha256: fileSha256(receipt), gate_sha256: fileSha256(path.join(binaries, "gate" + suffix)), standard_sha256: fileSha256(path.join(binaries, "gate-standard" + suffix)) };
  }
  write(path.join(destination, "qualification.json"), { schema: GATE_QUALIFICATION_SCHEMA, status: "pass", repository: process.env.GITHUB_REPOSITORY, rightkit_commit: commit, rightkit_tree: tree, rustright_commit: engine, run_id: runIdentity.runId, run_attempt: runIdentity.runAttempt, manifest_sha256: fileSha256(path.join(packDir, "manifest.json")), testkit_manifest_sha256: fileSha256(inventory), stored_outputs_sha256: fileSha256(path.join(dir, "stored-outputs.json")), stored_admission_sha256: fileSha256(path.join(dir, "stored-admission.json")), required_hosts: GATE_QUALIFICATION_HOSTS, hosts });
  validateGateQualification({ dir: destination, commit, engine, tree, repository: process.env.GITHUB_REPOSITORY, ...runIdentity });
  console.log("Complete candidate qualified", commit, engine, manifest.units.map((unit) => `${unit.name}@${unit.version}:${unit.sha256}`).join(" "));
}

const mode = process.argv[2];
assert.ok(["produce", "consume", "live", "join"].includes(mode), "expected produce, consume, live or join");
await ({ produce, consume, live, join })[mode]();
