// Synthetic GitHub/receipt data exercises the promotion verifier, not native
// qualification. ZIP/TGZ reads are real; no candidate command or uploader runs.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync, execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import zlib from "node:zlib";
import { prepareQualified, assertAuthenticatedContext } from "./reviewed-candidate.mjs";
import { syntheticLiveCIOnly } from "./fixtures/synthetic-live-ci-only.mjs";
import { syntheticNativeTransitions } from "./fixtures/synthetic-native-transitions.mjs";
import { syntheticRegressionReplay } from "./fixtures/synthetic-regression-replay.mjs";
import { archiveTool } from "./registry-consumer.mjs";

const sourceSha = "1".repeat(40), engine = "2".repeat(40), tree = "3".repeat(40), repository = "bogusyogi/rightkit";
const hash = (data) => createHash("sha256").update(data).digest("hex");
const json = (data) => Buffer.from(JSON.stringify(data) + "\n");
const crc32 = (bytes) => { let crc = -1; for (const byte of bytes) { crc ^= byte; for (let bit = 0; bit < 8; bit++) crc = crc >>> 1 ^ (crc & 1 ? 0xedb88320 : 0); } return (crc ^ -1) >>> 0; };
function zip(files, deflate = false, flip = null) {
  const local = [], directory = []; let offset = 0;
  for (let [name, bytes] of Object.entries(files)) {
    const plain = bytes; bytes = deflate ? zlib.deflateRawSync(plain) : plain;
    if (name === flip) { bytes = Buffer.from(bytes); bytes[bytes.length - 1] ^= 1; } // changed after its CRC was taken
    const encoded = Buffer.from(name), crc = crc32(plain), head = Buffer.alloc(30), entry = Buffer.alloc(46);
    head.writeUInt32LE(0x04034b50); head.writeUInt16LE(20, 4); head.writeUInt32LE(crc, 14); head.writeUInt16LE(deflate ? 8 : 0, 8); head.writeUInt32LE(bytes.length, 18); head.writeUInt32LE(plain.length, 22); head.writeUInt16LE(encoded.length, 26);
    entry.writeUInt32LE(0x02014b50); entry.writeUInt16LE(0x0314, 4); entry.writeUInt16LE(20, 6); entry.writeUInt32LE(crc, 16); entry.writeUInt16LE(deflate ? 8 : 0, 10); entry.writeUInt32LE(bytes.length, 20); entry.writeUInt32LE(plain.length, 24); entry.writeUInt16LE(encoded.length, 28); entry.writeUInt32LE((0o100644 << 16) >>> 0, 38); entry.writeUInt32LE(offset, 42);
    local.push(head, encoded, bytes); directory.push(entry, encoded); offset += head.length + encoded.length + bytes.length;
  }
  const central = Buffer.concat(directory), end = Buffer.alloc(22), count = Object.keys(files).length;
  end.writeUInt32LE(0x06054b50); end.writeUInt16LE(count, 8); end.writeUInt16LE(count, 10); end.writeUInt32LE(central.length, 12); end.writeUInt32LE(offset, 16);
  return Buffer.concat([...local, central, end]);
}
function content(file, bytes) {
  return { type: "file", path: file, encoding: "base64", content: bytes.toString("base64"), size: bytes.length, sha: createHash("sha1").update(Buffer.concat([Buffer.from(`blob ${bytes.length}\0`), bytes])).digest("hex") };
}
const routes = ["preflight_admits_without_local_compilation", "ci_only_dispatches_without_local_build_or_go_qa", "ci_only_reuses_its_bound_dispatch", "compile_runs_local_work_without_dispatch", "ci_runs_local_work_before_dispatch", "declared_go_compilation_has_a_real_authorized_positive", "preflight_refuses_hidden_go_compilation_even_if_the_child_error_is_swallowed"];

function fixture(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-qualified-source-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const files = {}, run = { runId: "123", runAttempt: "1" };
  const units = ["release", "ci"].map((name) => {
    const folder = path.join(root, name), packageDir = path.join(folder, "package"); fs.mkdirSync(packageDir, { recursive: true });
    fs.writeFileSync(path.join(packageDir, "package.json"), JSON.stringify({ name: `@rightkit/${name}`, version: "1.2.3", repository: { type: "git", url: `https://github.com/${repository}.git`, directory: `packages/${name}` } }));
    const file = `rightkit-${name}.tgz`, archive = path.join(root, file);
    execFileSync(archiveTool(), ["-czf", archive, "package"], { cwd: folder });
    const bytes = fs.readFileSync(archive); files[`packed/${file}`] = bytes;
    return { name: `@rightkit/${name}`, version: "1.2.3", dir: `packages/${name}`, file, sha256: hash(bytes), size: bytes.length };
  });
  const manifest = { schema: 1, registry: "npm", commit: sourceSha, ...run, units };
  files["packed/manifest.json"] = json(manifest);
  files["stored-outputs.json"] = json({ commit: sourceSha, to: "package", entries: units.map((unit) => ({ rel: unit.file, sha256: unit.sha256 })) });
  files["stored-admission.json"] = json({ schema: "rightkit.gate-release-admission/1", ok: true, unit: units[0].name, version: units[0].version, archiveSha256: units[0].sha256, commit: sourceSha, tree, workspace: "release-package", rel: "rightkit-release.tgz" });
  const journeys = ["TestCommittedSourceAndClassA", "TestEnforcementLeaseAuthority", "TestRecoveryCancellationQueueProgressAndRestart", "TestGoQAIndependentAfterClassA", "TestRecoveryFailureRepairAndStatusContract", "TestNativeCargo", "TestAdditionalRequiredBehavior"].map((name) => ({ name, lane: name === "TestNativeCargo" ? "native" : "process", phases: name === "TestNativeCargo" ? ["frontend", "reuse", "rustup-progress"] : name === "TestRecoveryFailureRepairAndStatusContract" ? routes : [] }));
  const inventory = json({ schema: "rustright.testkit.manifest/1", journeys }); files["testkit-manifest.json"] = inventory;
  const qualification = { schema: "rightkit.gate-qualification/2", status: "pass", repository, rightkit_commit: sourceSha, rightkit_tree: tree, rustright_commit: engine, run_id: "123", run_attempt: "1", manifest_sha256: hash(files["packed/manifest.json"]), testkit_manifest_sha256: hash(inventory), stored_outputs_sha256: hash(files["stored-outputs.json"]), stored_admission_sha256: hash(files["stored-admission.json"]), required_hosts: ["windows", "macos"], hosts: {} };
  for (const host of ["windows", "macos"]) {
    const suffix = host === "windows" ? ".exe" : "", gate = Buffer.from(`${host} synthetic engine bytes`), standard = Buffer.from(`${host} synthetic standard bytes`);
    const probeHash = "6".repeat(64);
    files[`engines/${host}/gate${suffix}`] = gate; files[`engines/${host}/gate-standard${suffix}`] = standard;
    const cases = journeys.flatMap((journey) => [journey.name, ...journey.phases.map((phase) => `${journey.name}/${phase}`)]).map((name) => ({ name, outcome: "pass", excluded: false }));
    const counts = { passed: cases.length, failed: 0, skipped: 0, excluded: 0 };
    files[`proofs/${host}/summary.json`] = json({ schema: "rustright.testkit.result/1", status: "passed", full_qualification: true, exit_code: 0, candidate_sha: engine, candidate_dirty: false, os: host === "windows" ? "windows" : "darwin", selected_lanes: ["process", "native"], excluded_lanes: [], manifest_sha256: hash(inventory), problems: [], journey_counts: counts, subcase_counts: counts, cases, artifacts: [{ name: "rightkit-launcher-archive", sha256: units[0].sha256 }, { name: "gate", sha256: hash(gate) }, { name: "probe", sha256: probeHash }, { name: "rightkit-launcher-entry", sha256: "4".repeat(64) }, { name: "node-runtime", sha256: "5".repeat(64) }] });
    files[`receipts/${host}/receipt.json`] = json({ schema: 1, kind: "verify", host, registry: "npm", commit: sourceSha, manifestSha256: qualification.manifest_sha256, manifestRunId: "123", manifestRunAttempt: "1", ...run, engine: { commit: engine, gate_sha256: hash(gate), standard_sha256: hash(standard) }, allowHostExclusion: [], allowNoTest: [], allowIgnored: [], allowMissingAssets: [], units: units.map((unit) => ({ ...unit, bytesVerified: true, status: "pass", executed: 1, ignored: 0, skipped: 0, consumer: { verified: true }, archiveScan: { schema: 1, scanner: "publish-cargo/scanCrateForSecrets", status: "pass", archiveSha256: unit.sha256, files: 1, violations: [], problems: [] } })) });
    const identity = { commit: sourceSha, tree, version: units[0].version, archiveSha256: units[0].sha256, unit: "@rightkit/release", workspace: "release-package", rel: "rightkit-release.tgz", engine, run: "123", attempt: "1" };
    const generated = { plan_sha256: "1".repeat(64), generator_sha256: "2".repeat(64), first_commit: "5".repeat(40), bad_commit: "6".repeat(40), repaired_commit: "7".repeat(40),
      stable: true, preflight: "pass", compile: "pass", refusal: "standard", repair: "pass", warm_reused: true, workspace: "root", workspaces: ["root", "frontend", "qa"],
      outcomes: { rust_build: "pass", rust_test: "pass", node_build: "pass", node_test: "pass", go_test: "pass" },
      counts: { jobs: 2, go_qa: 1, repair_go_qa: 1 }, products: { rust_sha256: "3".repeat(64), frontend_sha256: "4".repeat(64) },
      parser: { name: "smol-toml", version: "1.9.1", source_tree_sha256: "5".repeat(64), isolated_tree_sha256: "5".repeat(64), resolved_relative: "node_modules/smol-toml/dist/index.js" } };
    const platform = host === "windows" ? "win32" : "darwin", executable = "e".repeat(64);
    const { substituted, ...replay } = syntheticRegressionReplay({ platform, executable });
    files[`proofs/${host}/native.json`] = json({ schema: "rightkit.gate-native/1", ok: true, platform, identity, gate: hash(gate), checker: hash(standard), ...replay, journey: { initial: "a".repeat(40), stale: "b".repeat(40), valid: "c".repeat(40), failed: "d".repeat(40), executable, substituted, generated,
      ...syntheticNativeTransitions({ host, engine, generated, probeSha256: probeHash }) } });
    const live = syntheticLiveCIOnly({ host, repository, commit: sourceSha, tree, engine, engineSha256: hash(gate), archiveSha256: units[0].sha256, runId: "123", runAttempt: "1" });
    files[`proofs/${host}/dispatch-child.json`] = live.childBytes;
    files[`proofs/${host}/dispatch.json`] = json(live.report);
    qualification.hosts[host] = { dispatch_sha256: hash(files[`proofs/${host}/dispatch.json`]), native_sha256: hash(files[`proofs/${host}/native.json`]), summary_sha256: hash(files[`proofs/${host}/summary.json`]), receipt_sha256: hash(files[`receipts/${host}/receipt.json`]), gate_sha256: hash(gate), standard_sha256: hash(standard) };
  }
  files["qualification.json"] = json(qualification);
  const originals = {
    packed: Object.fromEntries(Object.entries(files).filter(([name]) => name.startsWith("packed/") || ["stored-outputs.json", "stored-admission.json", "testkit-manifest.json"].includes(name))),
    windows: { "summary.json": files["proofs/windows/summary.json"], "receipt.json": files["receipts/windows/receipt.json"], "native.json": files["proofs/windows/native.json"], "dispatch.json": files["proofs/windows/dispatch.json"], "dispatch-child.json": files["proofs/windows/dispatch-child.json"] },
    macos: { "summary.json": files["proofs/macos/summary.json"], "receipt.json": files["receipts/macos/receipt.json"], "native.json": files["proofs/macos/native.json"], "dispatch.json": files["proofs/macos/dispatch.json"], "dispatch-child.json": files["proofs/macos/dispatch-child.json"] },
  };
  const repo = { id: 99, full_name: repository, default_branch: "main" };
  const workflow = { id: 77, path: ".github/workflows/r22-qualification-proof.yml", state: "active" };
  const source = { id: 123, run_attempt: 1, workflow_id: 77, path: workflow.path, repository: repo, head_repository: repo, event: "workflow_dispatch", head_branch: "main", head_sha: sourceSha, status: "completed", conclusion: "success" };
  const jobs = ["candidate-admission", "packaged-launcher (windows-2025)", "packaged-launcher (macos-latest)", "qualified"].map((name, index) => ({ id: 200 + index, name, run_id: 123, run_attempt: 1, head_sha: sourceSha, status: "completed", conclusion: "success", started_at: "2026-12-14T00:00:00Z", completed_at: "2026-12-14T00:01:00Z" }));
  const artifacts = ["packed", "windows", "macos", "joined"].map((kind, index) => ({ id: 100 + index, kind, name: kind === "packed" ? `gate-package-${sourceSha}-1` : kind === "joined" ? `qualified-gate-${sourceSha}-1` : `native-${kind === "windows" ? "Windows" : "macOS"}-1`, expired: false, created_at: "2026-12-14T00:00:30Z", workflow_run: { id: 123, head_sha: sourceSha, head_branch: "main", repository_id: 99, head_repository_id: 99 } }));
  const env = { GITHUB_ACTIONS: "true", GITHUB_REPOSITORY: repository, GITHUB_REF: "refs/heads/main", GITHUB_SHA: sourceSha, GITHUB_TOKEN: "synthetic-read-token", RUNNER_TEMP: root, GITHUB_WORKFLOW_REF: `${repository}/.github/workflows/publish-direct.yml@refs/heads/main`, PUBLISH_QUALIFIED_RUN_ID: "123", PUBLISH_QUALIFIED_RUN_ATTEMPT: "1", PUBLISH_QUALIFIED_SHA: sourceSha, PUBLISH_QUALIFIED_PROFILE: "gate" };
  const state = { root, files, originals, qualification, repo, workflow, source, jobs, artifacts, env, inventory, comparison: { status: "identical" }, pin: Buffer.from(`export const GATE_COMMIT = "${engine}";\n`), substituteZip: false, deflate: false, flip: null, allowed: ["unzip", "tar"], commands: [] };
  const fetchImpl = async (url) => {
    const route = new URL(url).pathname + new URL(url).search;
    const prefix = `/repos/${repository}`; let data;
    if (route === prefix) data = repo;
    else if (route === `${prefix}/actions/runs/123/attempts/1`) data = source;
    else if (route.startsWith(`${prefix}/actions/workflows/`)) data = workflow;
    else if (route === `${prefix}/actions/runs/123/attempts/1/jobs?per_page=100`) data = { jobs, total_count: jobs.length };
    else if (route === `${prefix}/compare/${sourceSha}...${env.GITHUB_SHA}`) data = state.comparison;
    else if (route === `${prefix}/git/commits/${sourceSha}`) data = { sha: sourceSha, tree: { sha: tree } };
    else if (route === `${prefix}/contents/packages/release/gate/gate-pin.mjs?ref=${sourceSha}`) data = content("packages/release/gate/gate-pin.mjs", state.pin);
    else if (route.startsWith("/repos/bogusyogi/rustright/contents/testkit/manifest.json?ref=")) data = content("testkit/manifest.json", state.inventory);
    else if (route === `${prefix}/actions/runs/123/artifacts?per_page=100&page=1`) data = { total_count: artifacts.length, artifacts: artifacts.map((artifact) => ({ ...artifact, digest: `sha256:${hash(zip(artifact.kind === "joined" ? files : originals[artifact.kind], state.deflate, state.flip))}` })) };
    else {
      const id = Number(route.match(/\/actions\/artifacts\/(\d+)\/zip$/)?.[1]), artifact = artifacts.find((row) => row.id === id);
      if (!artifact) throw new Error(`unexpected fixture request ${route}`);
      const bytes = zip(artifact.kind === "joined" ? files : originals[artifact.kind], state.deflate, state.flip);
      return new Response(state.substituteZip ? Buffer.concat([bytes, Buffer.from("changed")]) : bytes);
    }
    return new Response(JSON.stringify(data));
  };
  const spawn = (command, args, options) => { state.commands.push([command, ...args]); assert.ok(state.allowed.includes(command), `unexpected candidate execution: ${command}`); return spawnSync(command, args, options); };
  state.prepare = () => prepareQualified({ env, fetchImpl, spawn });
  return state;
}

test("a complete authenticated gate source admits the original pair without a waiver or candidate execution", async (t) => {
  const f = fixture(t);
  f.env.RK_GATE_ADMISSION_RECORD = "caller-controlled.json"; f.env.RK_GATE_ADMISSION_WAIVER = "caller-controlled waiver";
  const prepared = await f.prepare();
  assert.equal(prepared.context.candidate.qualificationProfile, "gate");
  assert.deepEqual(prepared.context.candidate.units, ["@rightkit/release", "@rightkit/ci"]);
  for (const name of ["rightkit-release.tgz", "rightkit-ci.tgz"]) assert.deepEqual(fs.readFileSync(path.join(prepared.packDir, name)), f.files[`packed/${name}`]);
  const uploadEnv = { ...f.env, PUBLISH_REGISTRY: "npm", PUBLISH_UNITS: "@rightkit/release @rightkit/ci", RK_GATE_ADMISSION_RECORD: path.join(path.dirname(prepared.packDir), "stored-admission.json"), RK_GATE_ADMISSION_WAIVER: "" };
  assertAuthenticatedContext(prepared.context, { ...prepared, env: uploadEnv });
  assert.throws(() => assertAuthenticatedContext(prepared.context, { ...prepared, env: { ...uploadEnv, RK_GATE_ADMISSION_RECORD: "caller-controlled.json" } }), /admission changed/);
  fs.appendFileSync(uploadEnv.RK_GATE_ADMISSION_RECORD, " ");
  assert.throws(() => assertAuthenticatedContext(prepared.context, { ...prepared, env: uploadEnv }), /admission changed/);
});

test("the gate bundle and its proofs are read without an unzip on PATH, stored or deflated, and a changed member is refused", async (t) => {
  // Run 49441983529: on windows-2025 the packaged gate's preflight could not read "qualification.json" through unzip.
  for (const deflate of [false, true]) {
    const f = fixture(t);
    f.deflate = deflate; f.allowed = ["tar"];
    const prepared = await f.prepare();
    assert.equal(prepared.context.candidate.qualificationProfile, "gate");
    assert.ok(!f.commands.some(([command]) => command === "unzip"), "no member is read through unzip");
  }
  const f = fixture(t);
  f.allowed = ["tar"]; f.flip = "stored-outputs.json";
  await assert.rejects(f.prepare, /cannot read joined member stored-outputs\.json/);
});

test("an unchanged qualified candidate branch is reusable only after its exact commit is an ancestor of trusted main", async (t) => {
  const f = fixture(t);
  f.source.head_branch = "codex/gate-candidate";
  for (const artifact of f.artifacts) artifact.workflow_run.head_branch = f.source.head_branch;
  f.env.GITHUB_SHA = "6".repeat(40);
  f.comparison = { status: "ahead", merge_base_commit: { sha: sourceSha } };
  const prepared = await f.prepare();
  assert.equal(prepared.context.candidate.sourceBranch, "codex/gate-candidate");
  assert.equal(prepared.context.candidate.sourceSha, sourceSha);
});

test("gate source rejects stale, substituted, missing, failed and skipped qualification evidence", async (t) => {
  const mutateNative = (f, mutate) => {
    const name = "proofs/windows/native.json", native = JSON.parse(f.files[name]);
    mutate(native.journey); f.files[name] = json(native);
    f.qualification.hosts.windows.native_sha256 = hash(f.files[name]);
    f.files["qualification.json"] = json(f.qualification);
  };
  for (const [name, change, why] of [
    ["missing parser compatibility proof", (f) => mutateNative(f, (j) => { delete j.upgrade; }), /previous parser proof is missing/],
    ["changed retained old installation", (f) => mutateNative(f, (j) => { j.upgrade.old_state_after.floor_sha256 = "0".repeat(64); }), /previous installation.*changed/],
    ["missing real toolchain proof", (f) => mutateNative(f, (j) => { delete j.toolchain; }), /toolchain recovery proof is missing/],
    ["preflight installation hidden in rebound native proof", (f) => mutateNative(f, (j) => { j.toolchain.preflight.installers = 1; }), /preflight installed/],
    ["reinstallation hidden in rebound native proof", (f) => mutateNative(f, (j) => { j.toolchain.installer_attempts = 3; }), /recovery\/reuse counts differ/],
    ["failed native job", (f) => { f.jobs[1].conclusion = "failure"; }, /did not succeed/],
    ["skipped native job", (f) => { f.jobs[2].conclusion = "skipped"; }, /did not succeed/],
    ["mixed attempt", (f) => { f.jobs[1].run_attempt = 2; }, /job provenance/],
    ["foreign repository", (f) => { f.source.head_repository = { id: 42, full_name: "fork/rightkit" }; }, /foreign source/],
    ["wrong source SHA", (f) => { f.source.head_sha = "a".repeat(40); }, /event\/ref\/SHA/],
    ["product source called gate", (f) => { f.source.path = ".github/workflows/publish.yml"; }, /profile does not match/],
    ["gate source called product", (f) => { f.env.PUBLISH_QUALIFIED_PROFILE = "product"; }, /profile does not match/],
    ["unmerged or rebased candidate", (f) => { f.env.GITHUB_SHA = "6".repeat(40); f.comparison = { status: "diverged", merge_base_commit: { sha: "7".repeat(40) } }; }, /descendant/],
    ["branch artifact substitution", (f) => { f.source.head_branch = "codex/gate-candidate"; }, /missing or foreign provenance/],
    ["product candidate branch", (f) => { f.env.PUBLISH_QUALIFIED_PROFILE = "product"; f.source.path = ".github/workflows/publish.yml"; f.workflow.path = f.source.path; f.source.head_branch = "codex/product-candidate"; }, /event\/ref\/SHA/],
    ["stale producer artifact", (f) => { f.artifacts[0].created_at = "2026-12-13T00:00:30Z"; }, /successful job/],
    ["artifact from an older named attempt", (f) => { f.artifacts[1].name = "native-Windows-2"; }, /missing or foreign provenance/],
    ["missing native artifact", (f) => { f.artifacts.splice(1, 1); }, /missing or foreign provenance/],
    ["substituted ZIP", (f) => { f.substituteZip = true; }, /ZIP digest mismatch/],
    ["wrong engine pin", (f) => { f.pin = Buffer.from(`export const GATE_COMMIT = "${"a".repeat(40)}";\n`); }, /source identity differs/],
    ["missing archive", (f) => { delete f.files["packed/rightkit-ci.tgz"]; }, /missing or unexpected files/],
    ["missing retained native witness", (f) => { delete f.files["proofs/windows/native.json"]; }, /missing or unexpected files/],
    ["missing live child proof", (f) => { delete f.files["proofs/windows/dispatch-child.json"]; }, /missing or unexpected files/],
    ["unrelated archive member", (f) => { f.files["packed/unrelated.tgz"] = Buffer.from("not the gate distribution"); }, /missing or unexpected files/],
    ["an unrelated product hidden in the sealed plan", (f) => { const name = "packed/manifest.json", manifest = JSON.parse(f.files[name]); manifest.units.push({ ...manifest.units[1], name: "@rightkit/theme" }); f.files[name] = json(manifest); f.qualification.manifest_sha256 = hash(f.files[name]); f.files["qualification.json"] = json(f.qualification); }, /launcher and generator must qualify together/],
    ["historical schema is not a complete paired qualification", (f) => { f.qualification.schema = "rightkit.gate-qualification/1"; f.files["qualification.json"] = json(f.qualification); }, /passing joined qualification/],
    ["joined proof differs from native producer", (f) => { const name = "proofs/windows/summary.json", summary = JSON.parse(f.files[name]); summary.note = "substituted"; f.files[name] = json(summary); f.qualification.hosts.windows.summary_sha256 = hash(f.files[name]); f.files["qualification.json"] = json(f.qualification); }, /differs from the successful producer/],
    ["joined native witness differs from its producer", (f) => { const name = "proofs/windows/native.json", native = JSON.parse(f.files[name]); native.note = "substituted"; f.files[name] = json(native); f.qualification.hosts.windows.native_sha256 = hash(f.files[name]); f.files["qualification.json"] = json(f.qualification); }, /differs from the successful producer/],
    ["joined live witness differs from its producer", (f) => { const name = "proofs/windows/dispatch.json", live = JSON.parse(f.files[name]); live.note = "substituted"; f.files[name] = json(live); f.qualification.hosts.windows.dispatch_sha256 = hash(f.files[name]); f.files["qualification.json"] = json(f.qualification); }, /differs from the successful producer/],
    ["partial native proof", (f) => { const name = "proofs/windows/summary.json", summary = JSON.parse(f.files[name]); summary.full_qualification = false; f.files[name] = json(summary); f.qualification.hosts.windows.summary_sha256 = hash(f.files[name]); f.files["qualification.json"] = json(f.qualification); }, /complete journey qualification/],
    ["smaller uncommitted inventory", (f) => { const inventory = JSON.parse(f.files["testkit-manifest.json"]); inventory.journeys.pop(); f.files["testkit-manifest.json"] = json(inventory); f.qualification.testkit_manifest_sha256 = hash(f.files["testkit-manifest.json"]); for (const host of ["windows", "macos"]) { const name = `proofs/${host}/summary.json`, summary = JSON.parse(f.files[name]); summary.manifest_sha256 = f.qualification.testkit_manifest_sha256; f.files[name] = json(summary); f.qualification.hosts[host].summary_sha256 = hash(f.files[name]); } f.files["qualification.json"] = json(f.qualification); }, /exact pinned RustRight inventory/],
  ]) await t.test(name, async (sub) => { const f = fixture(sub); change(f); await assert.rejects(f.prepare, why); });
});

// Publication guard (prepareQualified): each refusal below is judged before any archive is unpacked, so no archive tool runs.
// reviewed-candidate.mjs refuses through an untyped Error (requireThat), so these assert the rejection and its fixed reason text.
test("prepareQualified refuses a qualified candidate built from another commit than the one being published", async (t) => {
  const f = fixture(t);
  f.artifacts[0].workflow_run.head_sha = "9".repeat(40);
  await assert.rejects(f.prepare(), /packed artifact must exist exactly once in run 123 at 1{40}/);
  assert.deepEqual(f.commands, []);
});

test("prepareQualified refuses a qualified candidate from a foreign repository", async (t) => {
  const f = fixture(t);
  f.artifacts[0].workflow_run.repository_id = 424242;
  f.artifacts[0].workflow_run.head_repository_id = 424242;
  await assert.rejects(f.prepare(), /packed artifact must exist exactly once in run 123 at 1{40}/);
  assert.deepEqual(f.commands, []);
});

test("prepareQualified refuses a ZIP substituted after qualification (its content hash differs from the run's digest)", async (t) => {
  const f = fixture(t);
  f.substituteZip = true;
  await assert.rejects(f.prepare(), /packed downloaded ZIP digest mismatch/);
  assert.deepEqual(f.commands, []);
});
