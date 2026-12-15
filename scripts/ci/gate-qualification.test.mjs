// Critical verifier tests use synthetic records to attack binding rules. They are not native qualification evidence.
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { GENERATOR_FIXTURES, assertGeneratedLane, fileSha256, validateGateQualification } from "./gate-qualification.mjs";
import { syntheticLiveCIOnly } from "./fixtures/synthetic-live-ci-only.mjs";
import { syntheticNativeTransitions } from "./fixtures/synthetic-native-transitions.mjs";
import { syntheticRegressionReplay } from "./fixtures/synthetic-regression-replay.mjs";
import { parseYaml } from "./workflow-yaml.mjs";
import { rustupProxies } from "./gate-toolchain-journey.mjs";

const commit = "1".repeat(40), engine = "2".repeat(40), tree = "3".repeat(40);
const repository = "bogusyogi/rightkit";
const run = { runId: "123", runAttempt: "1" };
const put = (file, value) => { fs.mkdirSync(path.dirname(file), { recursive: true }); fs.writeFileSync(file, JSON.stringify(value, null, 2) + "\n"); };
const read = (file) => JSON.parse(fs.readFileSync(file));
const routePhases = ["preflight_admits_without_local_compilation", "ci_only_dispatches_without_local_build_or_go_qa", "ci_only_reuses_its_bound_dispatch", "compile_runs_local_work_without_dispatch", "ci_runs_local_work_before_dispatch", "declared_go_compilation_has_a_real_authorized_positive", "preflight_refuses_hidden_go_compilation_even_if_the_child_error_is_swallowed"];
function fixture(dir) {
  const units = ["release", "ci"].map((name) => {
    const file = `rightkit-${name}.tgz`, full = path.join(dir, "packed", file);
    fs.mkdirSync(path.dirname(full), { recursive: true });
    fs.writeFileSync(full, `synthetic verifier data for ${name}`);
    return { name: `@rightkit/${name}`, version: "1.2.3", file, sha256: fileSha256(full), size: fs.statSync(full).size };
  });
  const manifest = { schema: 1, registry: "npm", commit, ...run, units };
  put(path.join(dir, "packed/manifest.json"), manifest);
  put(path.join(dir, "stored-admission.json"), { schema: "rightkit.gate-release-admission/1", ok: true, unit: units[0].name, workspace: "release-package", rel: "rightkit-release.tgz", tree, version: units[0].version, commit, archiveSha256: units[0].sha256 });
  put(path.join(dir, "stored-outputs.json"), { commit, to: "package", entries: units.map((unit) => ({ workspace: "release-package", step: "package:1", rel: unit.file, sha256: unit.sha256 })) });
  const journeys = ["TestCommittedSourceAndClassA", "TestEnforcementLeaseAuthority", "TestRecoveryCancellationQueueProgressAndRestart", "TestGoQAIndependentAfterClassA", "TestRecoveryFailureRepairAndStatusContract", "TestNativeCargo"].map((name) => ({ name, lane: name === "TestNativeCargo" ? "native" : "process", phases: name === "TestNativeCargo" ? ["frontend", "reuse", "rustup-progress"] : name === "TestRecoveryFailureRepairAndStatusContract" ? routePhases : [] }));
  put(path.join(dir, "testkit-manifest.json"), { schema: "rustright.testkit.manifest/1", journeys });
  const qualification = { schema: "rightkit.gate-qualification/2", status: "pass", repository, rightkit_commit: commit, rightkit_tree: tree, rustright_commit: engine, run_id: run.runId, run_attempt: run.runAttempt, manifest_sha256: fileSha256(path.join(dir, "packed/manifest.json")), testkit_manifest_sha256: fileSha256(path.join(dir, "testkit-manifest.json")), stored_outputs_sha256: fileSha256(path.join(dir, "stored-outputs.json")), stored_admission_sha256: fileSha256(path.join(dir, "stored-admission.json")), required_hosts: ["windows", "macos"], hosts: {} };
  for (const host of qualification.required_hosts) {
    const suffix = host === "windows" ? ".exe" : "", binaries = path.join(dir, "engines", host);
    fs.mkdirSync(binaries, { recursive: true });
    fs.writeFileSync(path.join(binaries, `gate${suffix}`), `synthetic ${host} engine`);
    fs.writeFileSync(path.join(binaries, `gate-standard${suffix}`), `synthetic ${host} standard`);
    const gateHash = fileSha256(path.join(binaries, `gate${suffix}`)), standardHash = fileSha256(path.join(binaries, `gate-standard${suffix}`)), probeHash = "6".repeat(64);
    const cases = journeys.flatMap((journey) => [journey.name, ...journey.phases.map((phase) => `${journey.name}/${phase}`)]).map((name) => ({ name, outcome: "pass", excluded: false }));
    const count = { passed: cases.length, failed: 0, skipped: 0, excluded: 0 };
    const summary = { schema: "rustright.testkit.result/1", status: "passed", full_qualification: true, exit_code: 0, candidate_sha: engine, candidate_dirty: false, os: host === "macos" ? "darwin" : "windows", selected_lanes: ["process", "native"], excluded_lanes: [], manifest_sha256: qualification.testkit_manifest_sha256, problems: [], journey_counts: count, subcase_counts: count, cases, artifacts: [{ name: "gate", sha256: gateHash }, { name: "probe", sha256: probeHash }, { name: "rightkit-launcher-archive", sha256: units[0].sha256 }, { name: "rightkit-launcher-entry", sha256: "a".repeat(64) }, { name: "node-runtime", sha256: "b".repeat(64) }] };
    const receipt = { schema: 1, kind: "verify", host, registry: "npm", commit, ...run, manifestSha256: qualification.manifest_sha256, engine: { commit: engine, gate_sha256: gateHash, standard_sha256: standardHash }, units: units.map((unit) => ({ ...unit, status: "pass", executed: 1, ignored: 0, skipped: 0, consumer: { verified: true }, bytesVerified: true })) };
    put(path.join(dir, "proofs", host, "summary.json"), summary);
    put(path.join(dir, "receipts", host, "receipt.json"), receipt);
    put(path.join(dir, "proofs", host, "native.json"), { schema: "rightkit.gate-native/1", ok: true,
      platform: host === "windows" ? "win32" : "darwin", gate: gateHash, checker: standardHash,
      identity: { commit, tree, version: units[0].version, archiveSha256: units[0].sha256, unit: units[0].name,
        workspace: "release-package", rel: "rightkit-release.tgz", engine, run: run.runId, attempt: run.runAttempt },
      journey: { initial: "4".repeat(40), stale: "5".repeat(40), valid: "6".repeat(40), failed: "7".repeat(40), executable: "d".repeat(64),
        generated: { plan_sha256: "e".repeat(64), generator_sha256: "f".repeat(64),
          first_commit: "8".repeat(40), bad_commit: "9".repeat(40), repaired_commit: "a".repeat(40),
          stable: true, preflight: "pass", compile: "pass", refusal: "standard", repair: "pass", warm_reused: true,
          workspace: "root", workspaces: ["root", "frontend", "qa"],
          outcomes: { rust_build: "pass", rust_test: "pass", node_build: "pass", node_test: "pass", go_test: "pass" },
          counts: { jobs: 2, go_qa: 1, repair_go_qa: 1 }, products: { rust_sha256: "b".repeat(64), frontend_sha256: "c".repeat(64) },
          parser: { name: "smol-toml", version: "1.9.1", source_tree_sha256: "d".repeat(64), isolated_tree_sha256: "d".repeat(64), resolved_relative: "node_modules/smol-toml/dist/index.js" } } } });
    const nativeFile = path.join(dir, "proofs", host, "native.json"), native = read(nativeFile);
    Object.assign(native.journey, syntheticNativeTransitions({ host, engine, generated: native.journey.generated, probeSha256: probeHash }));
    const { substituted, ...replay } = syntheticRegressionReplay({ platform: native.platform, executable: native.journey.executable });
    Object.assign(native, replay);
    native.journey.substituted = substituted;
    put(nativeFile, native);
    const live = syntheticLiveCIOnly({ host, repository, commit, tree, engine, engineSha256: gateHash, archiveSha256: units[0].sha256, ...run });
    put(path.join(dir, "proofs", host, "dispatch.json"), live.report);
    fs.writeFileSync(path.join(dir, "proofs", host, "dispatch-child.json"), live.childBytes);
    qualification.hosts[host] = { dispatch_sha256: fileSha256(path.join(dir, "proofs", host, "dispatch.json")), native_sha256: fileSha256(path.join(dir, "proofs", host, "native.json")), summary_sha256: fileSha256(path.join(dir, "proofs", host, "summary.json")), receipt_sha256: fileSha256(path.join(dir, "receipts", host, "receipt.json")), gate_sha256: gateHash, standard_sha256: standardHash };
  }
  put(path.join(dir, "qualification.json"), qualification);
}

test("matched distribution proof accepts a complete pair and refuses stale, partial, skipped and substituted evidence", async (t) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "gate-proof-contract-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const verify = () => validateGateQualification({ dir, commit, engine, tree, repository, ...run });
  fixture(dir);
  assert.equal(verify().manifest.units.length, 2);
  const mutateJson = (file, mutate, rebind = false) => {
    const full = path.join(dir, file), value = read(full); mutate(value); put(full, value);
    if (rebind && ["proofs/windows/summary.json", "proofs/windows/dispatch.json", "proofs/windows/native.json"].includes(file)) {
      const qfile = path.join(dir, "qualification.json"), q = read(qfile);
      q.hosts.windows[path.basename(file, ".json") + "_sha256"] = fileSha256(full); put(qfile, q);
    }
  };
  const mutateChild = (mutate) => {
    const file = path.join(dir, "proofs/windows/dispatch-child.json"), child = read(file);
    mutate(child); put(file, child);
    mutateJson("proofs/windows/dispatch.json", (report) => {
      report.child.report = child; report.child.report_sha256 = fileSha256(file);
    }, true);
  };
  const mutateNative = (mutate) => mutateJson("proofs/windows/native.json", (native) => mutate(native.journey), true);
  const attacks = [
    ["missing previous-parser witness", () => mutateNative((j) => { delete j.upgrade; }), /previous parser proof is missing/],
    ["reconstruction relabelled as a published installation", () => mutateNative((j) => { j.upgrade.previous_source = "published-installation"; }), /claims an unperformed promotion/],
    ["unperformed promotion claimed", () => mutateNative((j) => { j.upgrade.promotion_executed = true; }), /claims an unperformed promotion/],
    ["upgrade uses another candidate", () => mutateNative((j) => { j.upgrade.candidate_engine = "0".repeat(40); }), /parser identity differs/],
    ["old installation was altered", () => mutateNative((j) => { j.upgrade.old_state_after.gate_sha256 = "0".repeat(64); }), /previous installation.*changed/],
    ["old parser received a substituted generated plan", () => mutateNative((j) => { j.upgrade.old_state_before.config_sha256 = j.upgrade.old_state_after.config_sha256 = "0".repeat(64); }), /generated configuration changed/],
    ["missing toolchain witness", () => mutateNative((j) => { delete j.toolchain; }), /toolchain recovery proof is missing/],
    ["toolchain uses another candidate", () => mutateNative((j) => { j.toolchain.engine = "0".repeat(40); }), /another candidate/],
    ["preflight starts an installer", () => mutateNative((j) => { j.toolchain.preflight.installers = 1; }), /preflight installed/],
    ["preflight admits a local job", () => mutateNative((j) => { j.toolchain.preflight.local_jobs = 1; }), /preflight installed or admitted/],
    ["installer uses one private home's lock", () => mutateNative((j) => { j.toolchain.shared_install_lock = path.win32.join(j.toolchain.homes[0], ".rustright-install.lock"); }), /shared Rustup lock/],
    ["two consumers use one gate home", () => mutateNative((j) => { j.toolchain.homes[1] = j.toolchain.homes[0]; }), /distinct gate homes/],
    ["two installers overlap", () => mutateNative((j) => { j.toolchain.max_active_installers = 2; }), /recovery\/reuse counts differ/],
    ["reuse starts a third installer", () => mutateNative((j) => { j.toolchain.installer_attempts = 3; }), /recovery\/reuse counts differ/],
    ["interrupted attempt is reported as another success", () => mutateNative((j) => { j.toolchain.completed_installations = 2; }), /recovery\/reuse counts differ/],
    ["interruption has no actual download progress", () => mutateNative((j) => { j.toolchain.interruption.after_progress = "requested installation"; }), /actual progress/],
    ["interruption came after only the channel sync", () => mutateNative((j) => { j.toolchain.interruption.after_progress = "info: syncing channel updates for 1.100.1-x86_64-pc-windows-msvc"; }), /actual progress/],
    ["toolchain state was already installed", () => mutateNative((j) => { j.toolchain.initially_empty = false; }), /required empty installation/],
    ["toolchain observer was substituted", () => mutateNative((j) => { j.toolchain.probe_sha256 = "0".repeat(64); }), /qualified probe/],
    ["toolchain floor was substituted", () => mutateNative((j) => { j.toolchain.floor_sha256 = "0".repeat(64); }), /floor or ledger identity/],
    ["installed marker is in a private gate home", () => mutateNative((j) => { j.toolchain.installed_marker.file = path.win32.join(j.toolchain.homes[0], "f".repeat(32), ".installed"); }), /outside the shared request state/],
    ["installed marker hash missing", () => mutateNative((j) => { delete j.toolchain.installed_marker.sha256; }), /marker identity is missing/],
    ["installer ledger hash missing", () => mutateNative((j) => { delete j.toolchain.ledger_sha256; }), /ledger identity is missing/],
    ["missing Cargo archive journey", () => mutateJson("proofs/windows/native.json", (q) => { delete q.cargo; }, true)],
    ["Cargo feature change reused the cold job", () => mutateJson("proofs/windows/native.json", (q) => { q.cargo.changed.job = q.cargo.cold.job; }, true), /unchanged job/],
    ["Cargo journey ran in another owner", () => mutateJson("proofs/windows/native.json", (q) => { q.cargo.changed.owner = "foreign/rk_archive_probe/b:1"; }, true)],
    ["missing regression replay", () => mutateJson("proofs/windows/native.json", (q) => { delete q.regressions; }, true), /missing regression results/],
    ["empty regression replay", () => mutateJson("proofs/windows/native.json", (q) => { q.regressions = []; }, true), /missing, duplicated or substituted regression result/],
    ["one regression case dropped", () => mutateJson("proofs/windows/native.json", (q) => { q.regressions.pop(); }, true), /missing, duplicated or substituted regression result/],
    ["one regression case replaced by a repeat of another", () => mutateJson("proofs/windows/native.json", (q) => { q.regressions[0] = q.regressions[1]; }, true), /missing, duplicated or substituted regression result/],
    ["macOS regression list presented for Windows", () => mutateJson("proofs/windows/native.json", (q) => { q.regressions = read(path.join(dir, "proofs/macos/native.json")).regressions; }, true), /missing, duplicated or substituted regression result/],
    ["substituted executable was never observed", () => mutateNative((j) => { delete j.substituted; })],
    ["substitution control ran the qualified executable", () => mutateNative((j) => { j.substituted = j.executable; }), /no substitution/],
    ["missing actual live dispatch", () => fs.rmSync(path.join(dir, "proofs/windows/dispatch.json"))],
    ["different child report bytes", () => fs.appendFileSync(path.join(dir, "proofs/windows/dispatch-child.json"), "changed")],
    ["unexpected local Go compilation", () => mutateJson("proofs/windows/dispatch.json", (q) => { q.observations.go_compile_calls = 1; }, true)],
    ["repeat starts another live run", () => mutateJson("proofs/windows/dispatch.json", (q) => { q.requests[1].workflow_run_id = "999"; }, true)],
    ["missing real hosted cache proof", () => mutateChild((child) => { delete child.cache; })],
    ["third runner restores stale A", () => mutateChild((child) => { child.cache.phases[2].restored_key = child.cache.phases[0].saved_key; })],
    ["cache phases share the same runner", () => mutateChild((child) => { child.cache.phases[2].runner_boot_id = child.cache.phases[1].runner_boot_id; })],
    ["reported fresh restore still compiles", () => mutateChild((child) => { child.cache.phases[2].compiler_starts = 1; })],
    ["gate job hit substitutes for Cargo reuse", () => mutateChild((child) => { child.cache.phases[2].cargo_calls = 0; })],
    ["generated YAML without execution", () => mutateJson("proofs/windows/native.json", (q) => { delete q.journey.generated; }, true)],
    ["generated plan drops Go consumer", () => mutateJson("proofs/windows/native.json", (q) => { q.journey.generated.counts.go_qa = 0; }, true)],
    ["generated frontend tests skipped", () => mutateJson("proofs/windows/native.json", (q) => { q.journey.generated.outcomes.node_test = "skip"; }, true)],
    ["generated parser escapes package", () => mutateJson("proofs/windows/native.json", (q) => { q.journey.generated.parser.resolved_relative = "../source/node_modules/smol-toml/index.js"; }, true)],
    ["generated parser differs from lock", () => mutateJson("proofs/windows/native.json", (q) => { q.journey.generated.parser.isolated_tree_sha256 = "0".repeat(64); }, true)],
    ["missing actual standard native journey", () => fs.rmSync(path.join(dir, "proofs/windows/native.json"))],
    ["missing native consumer", () => fs.rmSync(path.join(dir, "proofs/windows/summary.json"))],
    ["altered archive", () => fs.appendFileSync(path.join(dir, "packed/rightkit-release.tgz"), "changed")],
    ["altered downloadable engine", () => fs.appendFileSync(path.join(dir, "engines/windows/gate.exe"), "changed")],
    ["stale source", () => mutateJson("qualification.json", (q) => { q.rightkit_commit = "4".repeat(40); })],
    ["different attempt", () => mutateJson("qualification.json", (q) => { q.run_attempt = "2"; })],
    ["producer-only proof", () => mutateJson("qualification.json", (q) => { q.required_hosts = []; q.hosts = {}; })],
    ["reported partial qualification", () => mutateJson("proofs/windows/summary.json", (q) => { q.full_qualification = false; }, true)],
    ["skipped required phase with recomputed digest", () => mutateJson("proofs/windows/summary.json", (q) => { q.cases[0].outcome = "skip"; }, true)],
    ["missing Rustup progress witness with recomputed digest", () => mutateJson("proofs/windows/summary.json", (q) => { q.cases = q.cases.filter((row) => row.name !== "TestNativeCargo/rustup-progress"); }, true), /TestNativeCargo\/rustup-progress/],
    ["missing route assertion with recomputed digest", () => mutateJson("proofs/windows/summary.json", (q) => { q.cases = q.cases.filter((row) => !row.name.endsWith("ci_only_dispatches_without_local_build_or_go_qa")); }, true)],
    ["wrong native archive with recomputed digest", () => mutateJson("proofs/windows/summary.json", (q) => { q.artifacts.find((row) => row.name === "rightkit-launcher-archive").sha256 = "f".repeat(64); }, true)],
  ];
  for (const progress of ["info: downloading component 'rustc'", "info: installing component 'rustc'", "info: downloading 3 components"]) {
    await t.test(`Rustup's own progress line is accepted: ${progress}`, () => { fs.rmSync(dir, { recursive: true, force: true }); fixture(dir); mutateNative((j) => { j.toolchain.interruption.after_progress = progress; }); verify(); });
  }
  for (const [name, mutate, why] of attacks) await t.test(name, () => { fs.rmSync(dir, { recursive: true, force: true }); fixture(dir); mutate(); assert.throws(verify, why); });
});

test("the Cargo archive journey's plans meet the machine's standard: lint and compile the tests in 'b', run them in 'tests', release profile only", async () => {
  const { producerPlan, consumerPlan } = await import("./hosted/gate-cargo-e2e.mjs");
  for (const [label, config] of [["producer", producerPlan("cargo package --no-verify --release")], ["consumer", consumerPlan(false)], ["consumer with alternate", consumerPlan(true)]]) {
    assert.equal(config.workspaces.length, 1, label);
    const [ws] = config.workspaces;
    const b = ws.b.join("\n");
    assert.match(b, /\bcargo\s+clippy\b/, label + ": 'b' lints");
    assert.match(b, /--no-run/, label + ": 'b' compiles the tests");
    assert.ok(Array.isArray(ws.tests) && ws.tests.length > 0, label + ": 'tests' runs them");
    const compiling = [...ws.b, ...ws.build.map((step) => step.cmd ?? step), ...ws.tests].filter((cmd) => /\bcargo\s+(build|test|clippy)\b/.test(cmd));
    for (const cmd of compiling) assert.match(cmd, /--release\b/, label + ": only the release profile is built: " + cmd);
    for (const cmd of ws.tests) assert.doesNotMatch(cmd, /--no-run/, label);
    for (const cmd of ws.tests.filter((c) => /\bcargo\s+test\b/.test(c))) assert.match(cmd, /--tests?\b/, label + ": a tests step compiles no doctest: " + cmd);
  }
});

test("the live child finds its parent and the parent its child by the run-name GitHub reports as the run's name", async () => {
  const { renderedRunName, isLiveParentRun, LIVE_CHILD_NAME, LIVE_WORKFLOW } = await import("./gate-live-ci-only.mjs");
  const read = (rel) => fs.readFileSync(fileURLToPath(new URL("../../" + rel, import.meta.url)), "utf8");
  const parentWorkflow = read(LIVE_WORKFLOW), childWorkflow = read("docs/gate-acceptance/live-fixture/workflow.yml");
  const commit = "cd81d3b0ecb6b62c4ea03e90a6199dc3df2d0dab";
  // The parent run as GitHub's API returned it (run 49448686748): "name" is the rendered run-name.
  const parent = { name: "Gate qualification " + commit, display_title: "Gate qualification " + commit, path: LIVE_WORKFLOW,
    head_sha: commit, event: "workflow_dispatch", status: "in_progress", run_attempt: 1 };
  assert.equal(isLiveParentRun(parent, parentWorkflow, commit), true);
  assert.equal(isLiveParentRun({ ...parent, name: /^name:\s*(.+)$/m.exec(parentWorkflow)[1] }, parentWorkflow, commit), false, "the workflow's own name is not what GitHub reports");
  assert.equal(isLiveParentRun({ ...parent, name: "Gate qualification " + "a".repeat(40) }, parentWorkflow, commit), false, "a run for another commit");
  assert.equal(isLiveParentRun({ ...parent, head_sha: "a".repeat(40) }, parentWorkflow, commit), false);
  assert.equal(isLiveParentRun({ ...parent, path: LIVE_WORKFLOW + "@refs/heads/main" }, parentWorkflow, commit), true);
  assert.equal(isLiveParentRun({ ...parent, status: "completed" }, parentWorkflow, commit), false);
  assert.equal(isLiveParentRun({ ...parent, event: "push" }, parentWorkflow, commit), false);
  // The child run as GitHub's API returned it (run 49449660559).
  assert.equal(renderedRunName(childWorkflow, { request_id: "01797302837500236000-fa3f0b" }), LIVE_CHILD_NAME + " 01797302837500236000-fa3f0b");
  assert.throws(() => renderedRunName(childWorkflow, {}), /not a given input/);
  assert.throws(() => renderedRunName("run-name: x ${{ github.sha }}\n", { sha: "x" }), /not a given input/);
});

test("macOS gets Rustup's own proxies, pinned and checked, before the toolchain journey runs", () => {
  const file = fileURLToPath(new URL("../../.github/workflows/r22-qualification-proof.yml", import.meta.url));
  const steps = parseYaml(fs.readFileSync(file, "utf8")).jobs["packaged-launcher"].steps;
  const at = steps.findIndex((step) => step.env?.RUSTUP_INIT_SHA256);
  const consume = steps.findIndex((step) => step.run?.includes("qualify-gate-package.mjs consume"));
  const prepare = steps.findIndex((step) => step.run?.includes("rustup toolchain install"));
  assert.ok(at >= 0 && at < prepare && prepare < consume, "the official Rustup is installed before the toolchain and the journeys");
  const step = steps[at];
  assert.equal(step.if, "runner.os == 'macOS'");
  assert.match(step.env.RUSTUP_INIT_URL, /^https:\/\/static\.rust-lang\.org\/rustup\/archive\/\d+\.\d+\.\d+\/aarch64-apple-darwin\/rustup-init$/);
  assert.match(step.env.RUSTUP_INIT_SHA256, /^[0-9a-f]{64}$/);
  assert.match(step.run, /shasum -a 256 "\$RUNNER_TEMP\/rustup-init".*= "\$RUSTUP_INIT_SHA256"/);
  assert.match(step.run, /--default-toolchain none/);
  assert.match(step.run, /\$HOME\/\.cargo\/bin" >> "\$GITHUB_PATH"/);
});

test("one candidate workflow joins both native consumers before exposing a qualified archive", () => {
  const file = fileURLToPath(new URL("../../.github/workflows/r22-qualification-proof.yml", import.meta.url));
  const doc = parseYaml(fs.readFileSync(file, "utf8"));
  assert.equal(doc.name, "Qualify the gate package on Windows and macOS");
  assert.deepEqual(Object.keys(doc.jobs).sort(), ["candidate-admission", "packaged-launcher", "qualified"]);
  assert.deepEqual(doc.jobs["packaged-launcher"].strategy.matrix.host, ["windows-2025", "macos-latest"]);
  assert.equal(String(doc.jobs["packaged-launcher"].strategy["fail-fast"]), "false");
  assert.equal(String(doc.on.workflow_dispatch.inputs.ci_only_fixture.required), "true");
  const native = doc.jobs["packaged-launcher"];
  const live = native.steps.filter((step) => step.run?.includes("qualify-gate-package.mjs live"));
  assert.equal(live.length, 1);
  assert.equal(live[0].env.GH_TOKEN, "${{ github.token }}");
  assert.deepEqual(native.permissions, { contents: "write", actions: "write" });
  assert.equal(native.env.GH_TOKEN, undefined);
  assert.ok(native.steps.filter((step) => step.env?.GH_TOKEN || step.env?.GITHUB_TOKEN).every((step) => step === live[0]));
  assert.deepEqual(doc.jobs.qualified.needs, ["candidate-admission", "packaged-launcher"]);
  assert.match(doc.jobs.qualified.steps[0].run, /test "\$NATIVE" = success/);
  assert.match(JSON.stringify(doc.jobs.qualified.steps), /qualify-gate-package\.mjs join/);
  assert.match(JSON.stringify(doc.jobs.qualified.steps), /qualified-gate-/);
});

test("the package qualification unpacks with the system tar, which reads a Windows drive as a drive", () => {
  // Run 49437516770 (15 December 2026): on windows-2025 Git's GNU tar came first on PATH and read
  // D:\a\_temp\...\rightkit-release.tgz as a file on a remote host "D". registry-consumer.mjs already named System32's tar.
  // Run 49440483849: the packaged gate's own preflight ran gate-qualified-source.test.mjs on windows-2025, whose
  // bare tar read C:\Users\... as a remote host. Every script of the gate qualification and its tests runs there.
  const dir = path.dirname(fileURLToPath(import.meta.url));
  const files = [
    "qualify-gate-package.mjs",
    ...fs.readdirSync(dir).filter((file) => file.startsWith("gate-") && file.endsWith(".mjs")),
    ...fs.readdirSync(path.join(dir, "hosted")).filter((file) => file.endsWith(".mjs")).map((file) => `hosted/${file}`),
  ];
  assert.ok(files.includes("gate-qualified-source.test.mjs") && files.includes("gate-live-ci-only.mjs") && files.includes("hosted/gate-cargo-e2e.mjs"));
  for (const file of files) {
    const text = fs.readFileSync(path.join(dir, file), "utf8");
    assert.doesNotMatch(text, /\b\w+\(\s*["'`]tar["'`]\s*,/, `${file} runs whatever tar is first on PATH`);
  }
});

test("every lane the package qualification renders holds what the qualification asks of it", async () => {
  // Run 49439267733 (15 December 2026): the qualification asked expected_sha of the rust-hybrid release-candidate
  // lane, which the release dispatches with version and source_revision, on both hosts.
  const ci = path.join(path.dirname(fileURLToPath(import.meta.url)), "../../packages/ci");
  const { RUSTRIGHT_GATE, validateManifest } = await import(pathToFileURL(path.join(ci, "manifest.mjs")));
  const { renderLanes } = await import(pathToFileURL(path.join(ci, "sync.mjs")));
  const fixture = fs.mkdtempSync(path.join(os.tmpdir(), "rk-generated-"));
  try {
    fs.writeFileSync(path.join(fixture, "package.json"), "{}\n");
    const lanes = [];
    for (const [name, manifest] of GENERATOR_FIXTURES) {
      assert.deepEqual(validateManifest(manifest).errors, [], name);
      for (const rendered of renderLanes(manifest, fixture)) {
        assertGeneratedLane(rendered, manifest, RUSTRIGHT_GATE.commit);
        lanes.push(`${name}:${path.basename(rendered.filename)}`);
      }
    }
    assert.deepEqual(lanes, ["node:ci.yml", "hybrid:ci.yml", "hybrid:release-candidate.yml"]);
  } finally { fs.rmSync(fixture, { recursive: true, force: true }); }
});

test("the toolchain journey witnesses Rustup's own proxies, not another rustup and compiler earlier on PATH", () => {
  // r22 run 49444125856 (macOS): the first rustup on PATH stood beside a rustc that was another program.
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-proxies-"));
  try {
    const other = path.join(root, "other"), cargo = path.join(root, "cargo-bin"), empty = path.join(root, "empty");
    for (const dir of [other, cargo, empty]) fs.mkdirSync(dir);
    fs.writeFileSync(path.join(other, "rustup"), "a packaged rustup");
    fs.writeFileSync(path.join(other, "rustc"), "a compiler of its own");
    fs.writeFileSync(path.join(cargo, "rustup"), "rustup itself");
    fs.copyFileSync(path.join(cargo, "rustup"), path.join(cargo, "rustc"));
    const found = rustupProxies({ PATH: [empty, other, cargo].join(path.delimiter) }, { platform: "linux" });
    assert.equal(found.dir, cargo);
    assert.equal(found.rustc, path.join(cargo, "rustc"));
    assert.deepEqual(found.seen.map((row) => row.dir), [other, cargo], "every rustup seen is evidence");
    assert.throws(() => rustupProxies({ PATH: [empty, other].join(path.delimiter) }, { platform: "linux" }), /no folder holds a rustc that is rustup itself.*other/);
  } finally { fs.rmSync(root, { recursive: true, force: true }); }
});
