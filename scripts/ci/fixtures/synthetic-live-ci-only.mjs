// Synthetic records for verifier attack tests only. No field here is runtime evidence.
import { createHash } from "node:crypto";

export function syntheticLiveCIOnly({ host, repository, commit, tree, engine, engineSha256, archiveSha256, runId, runAttempt }) {
  const workflow = ".github/workflows/r22-qualification-proof.yml";
  const fixture = { commit: "8".repeat(40), tree: "9".repeat(40), ref: "gate-ci-only-fixture" };
  const parent = { repository, workflow, run: String(runId), attempt: String(runAttempt), commit, tree };
  const request = `request-${host}`, childRun = host === "windows" ? "700" : "701";
  const childReport = {
    schema: "rightkit.gate-live-ci-only-child/1", ok: true,
    parent: { ...parent, archive_sha256: archiveSha256 }, request_id: request,
    commit: fixture.commit, tree: fixture.tree,
    engine: { commit: engine, sha256: "c".repeat(64), checker_sha256: "d".repeat(64) },
    run: { id: childRun, attempt: "1", workflow, event: "workflow_dispatch" },
    archive_sha256: archiveSha256,
    outcomes: { preflight: "pass", rust_build: "pass", rust_test: "pass", node_build: "pass", node_test: "pass", go_test: "pass" },
    counts: { jobs: 2, go_qa: 1, rust_test_observations: 1, frontend_test_observations: 1, go_test_observations: 1, skipped: 0 },
    products: { rust_sha256: "e".repeat(64), frontend_sha256: "f".repeat(64) },
  };
  const paths = { cache_dir: "/synthetic/home/cache", artifacts_dir: "/synthetic/home/artifacts", builds_dir: "/synthetic/home/builds",
    build_dir: "/synthetic/account/cargo-build", local_identities_file: "/synthetic/account/identities.json", unit_use_dir: "/synthetic/account/unit-use" };
  childReport.cache = { schema: "rightkit.gate-hosted-cache/1", status: "pass", scope: "rust", path_source: "packed-generator/engine-paths",
    go_benefit_measured: false, engine_sha256: childReport.engine.sha256, checker_sha256: childReport.engine.checker_sha256,
    probe_sha256: "a".repeat(64), phases: ["A", "B", "C"].map((phase, index) => ({
      phase, job: "cache-" + phase.toLowerCase(), job_id: String(1000 + index), runner_boot_id: `${index + 1}`.repeat(8) + "-aaaa-bbbb-cccc-dddddddddddd",
      source_commit: [fixture.commit, "a".repeat(40), "b".repeat(40)][index], source_tree: [fixture.tree, "c".repeat(40), "d".repeat(40)][index],
      rust_input_sha256: (index === 0 ? "a" : "b").repeat(64), engine_paths: paths,
      restored_key: index === 0 ? null : `rightkit-live-rust-${childRun}-1-${index === 1 ? "A" : "B"}`,
      restored_bytes: index === 0 ? 0 : 4096, restored_content_sha256: index === 0 ? null : (index === 1 ? "0" : "1").repeat(64),
      saved_key: index === 2 ? null : `rightkit-live-rust-${childRun}-1-${phase}`,
      saved_cache_id: index === 2 ? null : String(2000 + index), saved_archive_bytes: index === 2 ? null : 1024,
      saved_content_sha256: index === 2 ? null : String(index).repeat(64), gate_jobs: index === 0 ? 2 : 1,
      cargo_calls: 2, compiled_units: index === 2 ? 0 : 2, fresh_units: index === 2 ? 2 : 0,
      compiler_starts: index === 2 ? 0 : 2, output_sha256: index === 0 ? childReport.products.rust_sha256 : "f".repeat(64),
      output: index === 0 ? "rust:live" : "rust:cache-b",
    })) };
  const childBytes = Buffer.from(JSON.stringify(childReport, null, 2) + "\n");
  const report = {
    schema: "rightkit.gate-live-ci-only/1", ok: true, platform: host === "windows" ? "win32" : "darwin",
    parent, fixture, archive_sha256: archiveSha256, engine: { commit: engine, sha256: engineSha256 },
    requests: [false, true].map((reused) => ({ request_id: request, workflow_run_id: childRun, workflow_attempt: 1,
      stage: "ci-only", class_a: "pass", checks_total: 2, checks_skipped: 0, local_jobs: 0, go_qa: 0, reused })),
    child: { run_id: childRun, attempt: 1, workflow, head_sha: fixture.commit, tree: fixture.tree, event: "workflow_dispatch",
      conclusion: "success", artifact_id: "900", artifact_name: `ci-only-child-${request}`,
      report_sha256: createHash("sha256").update(childBytes).digest("hex"), report: childReport },
    observations: { held_other_home: true, holder_job: "fixture-holder", local_job_count: 0, local_work_events: 0,
      go_compile_calls: 0, token_exposure: false },
  };
  return { report, childBytes };
}
