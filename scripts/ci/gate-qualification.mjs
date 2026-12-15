// Data validation shared by qualification and promotion. It executes no candidate code.
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { createHash } from "node:crypto";
import { candidateIdentity, qualification as validateNativeReports } from "./gate-native-result.mjs";
import { RUSTUP_PROGRESS } from "./gate-toolchain-journey.mjs";

export const GATE_QUALIFICATION_SCHEMA = "rightkit.gate-qualification/2";
export const GATE_QUALIFICATION_HOSTS = Object.freeze(["windows", "macos"]);
export const GATE_DISTRIBUTION_UNITS = Object.freeze(["@rightkit/release", "@rightkit/ci"]);
const SHA = /^[a-f0-9]{40}$/;
const HASH = /^[a-f0-9]{64}$/;
const POS = /^[1-9][0-9]*$/;
const CACHE_FIELDS = Object.freeze(["cache_dir", "artifacts_dir", "builds_dir", "build_dir", "local_identities_file", "unit_use_dir"]);
// The manifests the package qualification renders with the packed @rightkit/ci, and what each rendered lane must hold.
const GENERATOR_COMMON = Object.freeze({ schemaVersion: 1, compile: "github-actions-only", matrix: { os: ["macos-latest", "windows-2025"], node: ["26"] }, packageManager: "pnpm@12.29.0", templateVersion: "1.0.0" });
export const GENERATOR_FIXTURES = Object.freeze([
  ["node", { ...GENERATOR_COMMON, lanes: ["ci"] }],
  ["hybrid", { ...GENERATOR_COMMON, profile: "rust-hybrid", gate: { path: "tools/gate" }, lanes: ["ci", "release-candidate"], candidate: { os: ["macos-latest"], buildScript: "build", checkScript: "check", artifactRoot: "dist", admissionScript: "admit", stageSummaryScript: "summary" } }],
]);

// A gate-dispatched lane takes the gate's expected_sha and expected_tree. The rust-hybrid release-candidate lane is
// dispatched by the release with version and source_revision instead (packages/ci/gate-dispatch.test.mjs).
export function assertGeneratedLane(rendered, manifest, engine) {
  assert.match(rendered.content, /workflow_dispatch:/);
  assert.doesNotMatch(rendered.content, /^  (?:push|pull_request|schedule):/m);
  assert.ok(rendered.content.includes(engine), "generated workflow lost the exact engine pin");
  if (manifest.profile === "rust-hybrid" && path.basename(rendered.filename) === "release-candidate.yml") {
    assert.match(rendered.content, /inputs\.source_revision/);
  } else {
    assert.match(rendered.content, /expected_sha/);
    assert.match(rendered.content, /expected_tree/);
  }
  assert.match(rendered.content, /floor\.json/);
  assert.match(rendered.content, /rightkit-gate/);
}

export const fileSha256 = (file) => createHash("sha256").update(fs.readFileSync(file)).digest("hex");
const read = (file) => JSON.parse(fs.readFileSync(file, "utf8"));
const requireThat = (ok, why) => { if (!ok) throw new Error(`gate qualification refused: ${why}`); };
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);

function validateGeneratedPlan(proof, host) {
  requireThat(proof?.stable === true && proof.preflight === "pass" && proof.compile === "pass"
    && proof.refusal === "standard" && proof.repair === "pass" && proof.warm_reused === true,
  `${host}: actual generated-plan execution/refusal/recovery is missing`);
  requireThat(HASH.test(proof.plan_sha256) && HASH.test(proof.generator_sha256)
    && [proof.first_commit, proof.bad_commit, proof.repaired_commit].every((value) => SHA.test(value))
    && new Set([proof.first_commit, proof.bad_commit, proof.repaired_commit]).size === 3,
  `${host}: generated plan or transition identity is missing`);
  requireThat(proof.workspace === "root" && same(proof.workspaces, ["root", "frontend", "qa"]),
    `${host}: generated plan lost a required capability`);
  for (const key of ["rust_build", "rust_test", "node_build", "node_test", "go_test"])
    requireThat(proof.outcomes?.[key] === "pass", `${host}: generated ${key} did not pass`);
  requireThat(proof.counts?.jobs === 2 && proof.counts.go_qa === 1 && proof.counts.repair_go_qa === 1
    && HASH.test(proof.products?.rust_sha256) && HASH.test(proof.products.frontend_sha256),
  `${host}: generated mixed product consumption is not proven`);
  const parser = proof.parser;
  requireThat(parser?.name === "smol-toml" && /^\d+\.\d+\.\d+$/.test(parser.version ?? "")
    && HASH.test(parser.source_tree_sha256) && parser.source_tree_sha256 === parser.isolated_tree_sha256
    && typeof parser.resolved_relative === "string" && parser.resolved_relative.startsWith("node_modules/smol-toml/")
    && !parser.resolved_relative.split("/").includes("..") && !parser.resolved_relative.includes("\\"),
  `${host}: generated plan did not use the isolated locked parser`);
}

function validateNativeTransitions(journey, { host, engine, gateSha256, summary }) {
  const upgrade = journey?.upgrade, generated = journey?.generated;
  const refused = (ok, why) => requireThat(ok, `${host}: ${why}`);
  refused(upgrade?.previous_source === "reconstructed-qualified-source" && upgrade.promotion_executed === false,
    "previous parser proof is missing or claims an unperformed promotion");
  refused(upgrade.previous_engine === "2b4e86a265c54dad2fd7fe819e507c246917efff"
    && upgrade.qualified_run === "49186389374" && upgrade.previous_engine !== engine
    && upgrade.candidate_engine === engine && HASH.test(upgrade.previous_gate_sha256)
    && upgrade.previous_gate_sha256 !== gateSha256, "previous/candidate parser identity differs");
  refused(upgrade.valid_commit === generated.first_commit
    && [upgrade.valid_commit, upgrade.bad_commit, upgrade.repaired_commit].every((rev) => SHA.test(rev))
    && new Set([upgrade.valid_commit, upgrade.bad_commit, upgrade.repaired_commit]).size === 3,
  "parser compatibility transitions do not bind the generated plan");
  refused(upgrade.old_exit === 2 && upgrade.old_refusal === "unsupported-node-kind"
    && upgrade.candidate_valid === "pass" && upgrade.bad_exit === 2 && upgrade.bad_refusal === "bad-config"
    && upgrade.candidate_repair === "pass", "parser refusal or candidate repair is missing");
  const stateFields = ["config_sha256", "floor_sha256", "gate_sha256"];
  for (const state of [upgrade.old_state_before, upgrade.old_state_after])
    refused(state && same(Object.keys(state).sort(), stateFields) && stateFields.every((key) => HASH.test(state[key])),
      "retained previous installation has incomplete state hashes");
  refused(stateFields.every((key) => upgrade.old_state_before[key] === upgrade.old_state_after[key])
    && upgrade.old_state_before.gate_sha256 === upgrade.previous_gate_sha256
    && upgrade.old_state_before.config_sha256 === generated.plan_sha256,
  "retained previous installation or generated configuration changed");

  const proof = journey?.toolchain;
  refused(proof?.schema === "rightkit.gate-toolchain-journey/1" && proof.engine === engine
    && SHA.test(proof.commit) && ![upgrade.valid_commit, upgrade.bad_commit, upgrade.repaired_commit].includes(proof.commit),
  "toolchain recovery proof is missing or belongs to another candidate");
  refused(proof.pin === "1.100.1" && proof.profile === "minimal" && same(proof.components, ["rustfmt", "clippy"])
    && proof.initially_empty === true, "toolchain proof did not start from the required empty installation");
  const pathApi = host === "windows" ? path.win32 : path.posix;
  const nativePath = (value, label) => {
    refused(typeof value === "string" && value.length > 0 && !value.includes("\0") && pathApi.isAbsolute(value),
      `invalid ${label} path`);
    const normalized = pathApi.normalize(value);
    return host === "windows" ? normalized.toLowerCase() : normalized;
  };
  const within = (parent, value) => {
    const relative = pathApi.relative(parent, value);
    return relative !== "" && !pathApi.isAbsolute(relative) && relative.split(pathApi.sep).every((part) => part !== "..");
  };
  const rustupHome = nativePath(proof.rustup_home, "Rustup home");
  refused(Array.isArray(proof.homes) && proof.homes.length === 2, "toolchain proof requires two gate homes");
  const homes = proof.homes.map((home) => nativePath(home, "gate home"));
  const requests = nativePath(proof.shared_requests_dir, "shared toolchain requests");
  refused(homes[0] !== homes[1] && homes.every((home) => home !== rustupHome && !within(home, rustupHome)
    && !within(rustupHome, home) && home !== requests && !within(home, requests) && !within(requests, home)),
  "toolchain installation and requests are not shared outside distinct gate homes");
  refused(nativePath(proof.shared_install_lock, "shared installation lock") === pathApi.join(rustupHome, ".rustright-install.lock"),
    "toolchain installer did not use the shared Rustup lock");
  refused(HASH.test(proof.proxy_sha256) && HASH.test(proof.probe_sha256) && HASH.test(proof.floor_sha256)
    && HASH.test(proof.ledger_sha256) && proof.floor_sha256 === upgrade.old_state_before.floor_sha256,
  "toolchain proxy, floor or ledger identity is missing or substituted");
  const probes = summary.artifacts.filter((artifact) => artifact.name === "probe");
  refused(probes.length === 1 && probes[0].sha256 === proof.probe_sha256, "toolchain observer differs from the qualified probe");
  refused(proof.preflight?.status === "refused" && proof.preflight.check === "pinned-rustc-version"
    && proof.preflight.installers === 0 && proof.preflight.local_jobs === 0 && proof.preflight.go_qa === 0,
  "toolchain preflight installed or admitted local work");
  const interruption = proof.interruption, delegate = interruption?.delegate;
  refused(interruption?.method === "owned-delegate-tree" && typeof interruption.after_progress === "string"
    && RUSTUP_PROGRESS.test(interruption.after_progress)
    && Number.isSafeInteger(interruption.at_ms) && interruption.at_ms > 0
    && Number.isSafeInteger(delegate?.pid) && delegate.pid > 0
    && Number.isSafeInteger(delegate?.parent_pid) && delegate.parent_pid > 0 && delegate.pid !== delegate.parent_pid
    && typeof delegate.started === "string" && delegate.started.length > 0,
  "toolchain interruption lacks actual progress and owned process identity");
  // The authenticated native witness checks the event order and unchanged
  // post-reuse counts before emitting this aggregate. A ledger digest is not
  // a replay of the events; this validator does not invent that evidence.
  refused(proof.recovery === "pass" && proof.cross_home_reuse === "pass" && proof.max_active_installers === 1
    && proof.installer_attempts === 2 && proof.completed_installations === 1
    && proof.local_jobs === 0 && proof.go_qa === 0, "toolchain interruption/recovery/reuse counts differ");
  const marker = proof.installed_marker;
  refused(marker && HASH.test(marker.sha256) && HASH.test(marker.pin), "installed toolchain marker identity is missing");
  const markerFile = nativePath(marker.file, "installed marker");
  const markerParts = pathApi.relative(requests, markerFile).split(pathApi.sep);
  refused(within(requests, markerFile) && markerParts.length === 2 && /^[a-f0-9]{32}$/.test(markerParts[0]) && markerParts[1] === ".installed",
    "installed marker is outside the shared request state");
  refused(Number.isFinite(proof.seconds) && proof.seconds >= 0, "toolchain duration is missing");
}

export function validateJourneySummary(summary, { engine, host, archiveSha256, manifest, manifestSha256 }) {
  requireThat(summary?.schema === "rustright.testkit.result/1" && summary.status === "passed" && summary.full_qualification === true && summary.exit_code === 0, `${host}: complete journey qualification did not pass`);
  requireThat(summary.candidate_sha === engine && summary.candidate_dirty === false, `${host}: wrong or dirty engine candidate`);
  requireThat(summary.os === (host === "macos" ? "darwin" : "windows"), `${host}: wrong native platform`);
  requireThat(same(summary.selected_lanes, ["process", "native"]) && (summary.excluded_lanes ?? []).length === 0, `${host}: a required journey lane was excluded`);
  requireThat(summary.manifest_sha256 === manifestSha256, `${host}: journey inventory differs`);
  requireThat(Array.isArray(summary.problems) && summary.problems.length === 0, `${host}: journey problems remain`);
  for (const key of ["journey_counts", "subcase_counts"]) {
    const counts = summary[key];
    requireThat(counts && counts.passed > 0 && counts.failed === 0 && counts.skipped === 0 && counts.excluded === 0, `${host}: ${key} includes missing or nonpassing work`);
  }
  requireThat(Array.isArray(manifest?.journeys) && manifest.journeys.length > 0 && manifest.schema === "rustright.testkit.manifest/1", "invalid journey inventory");
  const cases = summary.cases;
  requireThat(Array.isArray(cases) && cases.length > 0 && cases.every((row) => row.outcome === "pass" && row.excluded === false), `${host}: failed or skipped assertion`);
  const names = new Set(cases.map((row) => row.name));
  requireThat(names.size === cases.length, `${host}: duplicate assertion outcome`);
  for (const journey of manifest.journeys) {
    requireThat(names.has(journey.name), `${host}: missing journey ${journey.name}`);
    for (const phase of journey.phases) requireThat(names.has(`${journey.name}/${phase}`), `${host}: missing phase ${journey.name}/${phase}`);
  }
  // These are fixed contract witnesses, not inferred from whichever tests happened to run.
  for (const name of ["TestCommittedSourceAndClassA", "TestEnforcementLeaseAuthority", "TestRecoveryCancellationQueueProgressAndRestart", "TestGoQAIndependentAfterClassA", "TestNativeCargo/frontend", "TestNativeCargo/reuse", "TestNativeCargo/rustup-progress"]) requireThat(names.has(name), `${host}: missing mandatory behavior ${name}`);
  for (const phase of ["preflight_admits_without_local_compilation", "ci_only_dispatches_without_local_build_or_go_qa", "ci_only_reuses_its_bound_dispatch", "compile_runs_local_work_without_dispatch", "ci_runs_local_work_before_dispatch", "declared_go_compilation_has_a_real_authorized_positive", "preflight_refuses_hidden_go_compilation_even_if_the_child_error_is_swallowed"]) requireThat(names.has(`TestRecoveryFailureRepairAndStatusContract/${phase}`), `${host}: missing route behavior ${phase}`);
  const artifacts = summary.artifacts ?? [];
  const archives = artifacts.filter((row) => row.name === "rightkit-launcher-archive");
  requireThat(archives.length === 1 && archives[0].sha256 === archiveSha256, `${host}: did not test this launcher archive`);
  for (const name of ["gate", "probe", "rightkit-launcher-entry", "node-runtime"]) {
    const rows = artifacts.filter((row) => row.name === name);
    requireThat(rows.length === 1 && HASH.test(rows[0].sha256), `${host}: missing actual ${name} identity`);
  }
  return summary;
}

export function validateHostedCacheProof(proof, child) {
  assert.equal(proof?.schema, "rightkit.gate-hosted-cache/1"); assert.equal(proof.status, "pass");
  assert.equal(proof.scope, "rust"); assert.equal(proof.path_source, "packed-generator/engine-paths");
  assert.equal(proof.go_benefit_measured, false);
  assert.equal(proof.engine_sha256, child.engine.sha256); assert.equal(proof.checker_sha256, child.engine.checker_sha256);
  assert.match(proof.probe_sha256, HASH);
  assert.deepEqual(proof.phases.map((row) => row.phase), ["A", "B", "C"]);
  const [a, b, c] = proof.phases;
  assert.equal(new Set(proof.phases.map((row) => row.job_id)).size, 3);
  assert.equal(new Set(proof.phases.map((row) => row.runner_boot_id)).size, 3);
  for (const [i, row] of proof.phases.entries()) {
    assert.equal(row.job, "cache-" + row.phase.toLowerCase()); assert.match(row.job_id, POS);
    assert.match(row.runner_boot_id, /^[0-9a-f-]{36}$/);
    for (const field of ["source_commit", "source_tree"]) assert.match(row[field], SHA);
    for (const field of ["rust_input_sha256", "output_sha256"]) assert.match(row[field], HASH);
    assert.deepEqual(Object.keys(row.engine_paths).sort(), [...CACHE_FIELDS].sort());
    for (const value of Object.values(row.engine_paths)) assert.ok(path.posix.isAbsolute(value));
    assert.deepEqual(row.engine_paths, a.engine_paths);
    assert.equal(row.gate_jobs, i === 0 ? 2 : 1); assert.equal(row.cargo_calls, 2);
    assert.equal(row.compiled_units, i === 2 ? 0 : 2); assert.equal(row.fresh_units, i === 2 ? 2 : 0);
    assert.ok(Number.isSafeInteger(row.compiler_starts) && (i === 2 ? row.compiler_starts === 0 : row.compiler_starts > 0));
    assert.equal(row.output, i === 0 ? "rust:live" : "rust:cache-b");
    assert.ok(Number.isSafeInteger(row.restored_bytes) && (i === 0 ? row.restored_bytes === 0 : row.restored_bytes > 0));
    if (i < 2) {
      assert.equal(row.saved_key, `rightkit-live-rust-${child.run.id}-${child.run.attempt}-${row.phase}`);
      assert.match(row.saved_cache_id, POS); assert.match(row.saved_content_sha256, HASH);
      assert.ok(Number.isSafeInteger(row.saved_archive_bytes) && row.saved_archive_bytes > 0);
    } else for (const field of ["saved_key", "saved_cache_id", "saved_archive_bytes", "saved_content_sha256"]) assert.equal(row[field], null);
  }
  assert.equal(a.source_commit, child.commit); assert.equal(a.source_tree, child.tree);
  assert.equal(a.output_sha256, child.products.rust_sha256);
  assert.equal(a.restored_key, null); assert.equal(a.restored_content_sha256, null);
  assert.equal(b.restored_key, a.saved_key); assert.equal(b.restored_content_sha256, a.saved_content_sha256);
  assert.equal(c.restored_key, b.saved_key); assert.equal(c.restored_content_sha256, b.saved_content_sha256);
  assert.notEqual(a.saved_key, b.saved_key); assert.notEqual(a.saved_cache_id, b.saved_cache_id);
  assert.notEqual(a.saved_content_sha256, b.saved_content_sha256);
  assert.notEqual(a.source_commit, b.source_commit); assert.notEqual(b.source_commit, c.source_commit);
  assert.notEqual(a.source_tree, b.source_tree); assert.notEqual(b.source_tree, c.source_tree);
  assert.notEqual(a.rust_input_sha256, b.rust_input_sha256); assert.equal(b.rust_input_sha256, c.rust_input_sha256);
  assert.notEqual(a.output_sha256, b.output_sha256); assert.equal(b.output_sha256, c.output_sha256);
  return proof;
}


/** These records are produced only after the actual bound GitHub child finishes and its archive is read. */
export function validateLiveCIOnly(report, { host, commit, tree, engine, engineSha256, archiveSha256, runId, runAttempt, repository, childReportFile }) {
  requireThat(report?.schema === "rightkit.gate-live-ci-only/1" && report.ok === true, `${host}: live CI-only proof is missing`);
  requireThat(report.platform === (host === "windows" ? "win32" : "darwin"), `${host}: live route used another host`);
  const parent = report.parent, workflow = ".github/workflows/r22-qualification-proof.yml";
  requireThat(parent?.repository === repository && parent.workflow === workflow && parent.commit === commit && parent.tree === tree
    && String(parent.run) === String(runId) && String(parent.attempt) === String(runAttempt), `${host}: live route belongs to another parent`);
  requireThat(report.archive_sha256 === archiveSha256 && report.engine?.commit === engine && report.engine.sha256 === engineSha256, `${host}: live route used another package or engine`);
  const fixture = report.fixture, child = report.child;
  requireThat(SHA.test(fixture?.commit ?? "") && SHA.test(fixture.tree ?? "") && typeof fixture.ref === "string" && fixture.ref.length > 0, `${host}: fixture identity missing`);
  requireThat(child?.event === "workflow_dispatch" && child.workflow === workflow && child.conclusion === "success" && String(child.attempt) === "1"
    && POS.test(String(child.run_id)) && child.head_sha === fixture.commit && child.tree === fixture.tree
    && POS.test(String(child.artifact_id)) && typeof child.artifact_name === "string" && child.artifact_name.length > 0, `${host}: live child did not finish for this fixture`);
  const requests = report.requests;
  requireThat(Array.isArray(requests) && requests.length === 2 && requests[0].reused === false && requests[1].reused === true, `${host}: live repeat is not proven`);
  for (const request of requests) requireThat(request.stage === "ci-only" && request.class_a === "pass" && Number.isInteger(request.checks_total) && request.checks_total > 0
    && request.checks_skipped === 0 && request.local_jobs === 0 && request.go_qa === 0
    && typeof request.request_id === "string" && request.request_id.length > 0 && request.request_id === requests[0].request_id
    && String(request.workflow_run_id) === String(child.run_id) && String(request.workflow_attempt) === "1", `${host}: live local-work/dispatch identity differs`);
  const observed = report.observations;
  requireThat(observed?.held_other_home === true && typeof observed.holder_job === "string" && observed.holder_job.length > 0
    && observed.local_job_count === 0 && observed.local_work_events === 0 && observed.go_compile_calls === 0 && observed.token_exposure === false, `${host}: local compile-free observations incomplete`);
  const actual = read(childReportFile);
  requireThat(fileSha256(childReportFile) === child.report_sha256 && same(actual, child.report), `${host}: child report bytes differ`);
  requireThat(actual.schema === "rightkit.gate-live-ci-only-child/1" && actual.ok === true && actual.request_id === requests[0].request_id
    && actual.commit === fixture.commit && actual.tree === fixture.tree && actual.archive_sha256 === archiveSha256, `${host}: child source/package result differs`);
  requireThat(actual.parent?.repository === repository && actual.parent.workflow === workflow && actual.parent.commit === commit && actual.parent.tree === tree
    && String(actual.parent.run) === String(runId) && String(actual.parent.attempt) === String(runAttempt) && actual.parent.archive_sha256 === archiveSha256, `${host}: child consumed another producer`);
  requireThat(actual.engine?.commit === engine && HASH.test(actual.engine.sha256) && HASH.test(actual.engine.checker_sha256)
    && String(actual.run?.id) === String(child.run_id) && String(actual.run.attempt) === "1" && actual.run.workflow === workflow && actual.run.event === "workflow_dispatch", `${host}: child engine/run identity differs`);
  for (const name of ["preflight", "rust_build", "rust_test", "node_build", "node_test", "go_test"]) requireThat(actual.outcomes?.[name] === "pass", `${host}: child ${name} did not pass`);
  requireThat(actual.counts?.jobs === 2 && actual.counts.go_qa === 1 && actual.counts.rust_test_observations > 0
    && actual.counts.frontend_test_observations > 0 && actual.counts.go_test_observations > 0 && actual.counts.skipped === 0
    && HASH.test(actual.products?.rust_sha256) && HASH.test(actual.products.frontend_sha256), `${host}: child did not execute the mixed workload`);
  validateHostedCacheProof(actual.cache, actual);
  return report;
}

/** Authenticate GitHub run/job/artifact provenance before calling this at promotion. */
export function validateGateQualification({ dir, commit, engine, tree, runId, runAttempt, repository }) {
  requireThat(SHA.test(commit ?? "") && SHA.test(engine ?? "") && POS.test(String(runId)) && POS.test(String(runAttempt)), "invalid expected source/run identity");
  requireThat(typeof repository === "string" && /^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(repository), "invalid expected repository");
  const qualification = read(path.join(dir, "qualification.json"));
  requireThat(qualification.repository === repository, "joined repository differs");
  requireThat(qualification.schema === GATE_QUALIFICATION_SCHEMA && qualification.status === "pass", "no passing joined qualification");
  requireThat(qualification.rightkit_commit === commit && qualification.rustright_commit === engine && SHA.test(qualification.rightkit_tree) && (!tree || qualification.rightkit_tree === tree), "joined source identity differs");
  requireThat(String(qualification.run_id) === String(runId) && String(qualification.run_attempt) === String(runAttempt), "joined run/attempt differs");
  requireThat(same(qualification.required_hosts, GATE_QUALIFICATION_HOSTS) && same(Object.keys(qualification.hosts ?? {}).sort(), [...GATE_QUALIFICATION_HOSTS].sort()), "native host set differs");
  const packDir = path.join(dir, "packed"), receiptsDir = path.join(dir, "receipts");
  const manifestFile = path.join(packDir, "manifest.json"), manifest = read(manifestFile);
  requireThat(fileSha256(manifestFile) === qualification.manifest_sha256 && manifest.schema === 1 && manifest.registry === "npm" && manifest.commit === commit && String(manifest.runId) === String(runId) && String(manifest.runAttempt) === String(runAttempt), "sealed manifest identity differs");
  requireThat(same(manifest.units?.map((unit) => unit.name), GATE_DISTRIBUTION_UNITS), "the launcher and generator must qualify together");
  const storedFile = path.join(dir, "stored-outputs.json"), stored = read(storedFile);
  requireThat(fileSha256(storedFile) === qualification.stored_outputs_sha256 && stored.commit === commit && stored.to === "package" && Array.isArray(stored.entries), "stored output evidence differs");
  for (const unit of manifest.units) {
    requireThat(typeof unit.file === "string" && /^[a-z0-9][a-z0-9._-]*\.tgz$/.test(unit.file) && HASH.test(unit.sha256), "unsafe archive name or hash");
    requireThat(fileSha256(path.join(packDir, unit.file)) === unit.sha256 && fs.statSync(path.join(packDir, unit.file)).size === unit.size, `${unit.name}: archive bytes differ`);
    requireThat(stored.entries.filter((row) => row.rel === unit.file && row.sha256 === unit.sha256).length === 1, `${unit.name}: archive is not one exact gate-stored output`);
  }
  const admissionFile = path.join(dir, "stored-admission.json"), admission = read(admissionFile);
  const launcher = manifest.units[0];
  requireThat(fileSha256(admissionFile) === qualification.stored_admission_sha256 && admission.schema === "rightkit.gate-release-admission/1" && admission.ok === true && admission.unit === launcher.name && admission.version === launcher.version && admission.archiveSha256 === launcher.sha256 && admission.commit === commit, "stored launcher admission differs");
  const inventoryFile = path.join(dir, "testkit-manifest.json"), inventory = read(inventoryFile);
  requireThat(fileSha256(inventoryFile) === qualification.testkit_manifest_sha256, "journey inventory bytes differ");
  const nativeIdentity = candidateIdentity({ record: admission, commit, tree: qualification.rightkit_tree,
    version: launcher.version, engine, archiveSha256: launcher.sha256, run: String(runId), attempt: String(runAttempt) });
  const nativeReports = [];
  for (const host of GATE_QUALIFICATION_HOSTS) {
    const proof = qualification.hosts[host];
    const summaryFile = path.join(dir, "proofs", host, "summary.json");
    const receiptFile = path.join(receiptsDir, host, "receipt.json");
    const nativeFile = path.join(dir, "proofs", host, "native.json"), native = read(nativeFile);
    requireThat(proof?.native_sha256 === fileSha256(nativeFile), `${host}: native transition evidence differs`);
    requireThat(native.gate === proof.gate_sha256 && native.checker === proof.standard_sha256, `${host}: native transition used another executable`);
    validateGeneratedPlan(native.journey?.generated, host);
    validateNativeTransitions(native.journey, { host, engine, gateSha256: proof.gate_sha256, summary: read(summaryFile) });
    nativeReports.push(native);
    const dispatchFile = path.join(dir, "proofs", host, "dispatch.json");
    requireThat(proof.dispatch_sha256 === fileSha256(dispatchFile), `${host}: live dispatch evidence differs`);
    validateLiveCIOnly(read(dispatchFile), { host, commit, tree: qualification.rightkit_tree, engine, engineSha256: proof.gate_sha256,
      archiveSha256: launcher.sha256, runId, runAttempt, repository, childReportFile: path.join(dir, "proofs", host, "dispatch-child.json") });
    requireThat(proof?.summary_sha256 === fileSha256(summaryFile) && proof.receipt_sha256 === fileSha256(receiptFile), `${host}: proof bytes differ`);
    validateJourneySummary(read(summaryFile), { engine, host, archiveSha256: launcher.sha256, manifest: inventory, manifestSha256: qualification.testkit_manifest_sha256 });
    const receipt = read(receiptFile);
    requireThat(receipt.schema === 1 && receipt.kind === "verify" && receipt.host === host && receipt.commit === commit && receipt.manifestSha256 === qualification.manifest_sha256 && String(receipt.runId) === String(runId) && String(receipt.runAttempt) === String(runAttempt), `${host}: receipt identity differs`);
    const suffix = host === "windows" ? ".exe" : "";
    requireThat(proof.gate_sha256 === fileSha256(path.join(dir, "engines", host, "gate" + suffix)) && proof.standard_sha256 === fileSha256(path.join(dir, "engines", host, "gate-standard" + suffix)), `${host}: downloadable engine bytes differ`);
    requireThat(receipt.engine?.commit === engine && receipt.engine.gate_sha256 === proof.gate_sha256 && receipt.engine.standard_sha256 === proof.standard_sha256 && read(summaryFile).artifacts.find((row) => row.name === "gate").sha256 === proof.gate_sha256, `${host}: downloadable binaries were not the qualified candidate`);
    requireThat(same(receipt.units?.map((unit) => unit.name), GATE_DISTRIBUTION_UNITS) && receipt.units.every((unit, i) => unit.status === "pass" && unit.executed > 0 && unit.ignored === 0 && unit.skipped === 0 && unit.consumer?.verified === true && unit.bytesVerified === true && unit.sha256 === manifest.units[i].sha256), `${host}: unqualified distribution unit`);
  }
  validateNativeReports(nativeIdentity, nativeReports);
  return { qualification, manifest, packDir, receiptsDir, admissionFile };
}
