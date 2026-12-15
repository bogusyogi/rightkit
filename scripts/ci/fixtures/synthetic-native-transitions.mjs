// Synthetic verifier inputs only. These records never establish a native
// installation, parser transition, interruption, promotion or toolchain pass.
import path from "node:path";

export function syntheticNativeTransitions({ host, engine, generated, probeSha256 }) {
  const pathApi = host === "windows" ? path.win32 : path.posix;
  const root = host === "windows" ? "C:\\synthetic\\native-toolchain" : "/synthetic/native-toolchain";
  const account = host === "windows" ? "C:\\synthetic\\account" : "/synthetic/account";
  const rustup = pathApi.join(root, "rustup"), requests = pathApi.join(account, "toolchains");
  const oldState = { gate_sha256: "8".repeat(64), floor_sha256: "9".repeat(64), config_sha256: generated.plan_sha256 };
  const upgrade = {
    previous_engine: "2b4e86a265c54dad2fd7fe819e507c246917efff", previous_gate_sha256: oldState.gate_sha256,
    previous_source: "reconstructed-qualified-source", qualified_run: "49186389374", candidate_engine: engine,
    valid_commit: generated.first_commit, old_exit: 2, old_refusal: "unsupported-node-kind", candidate_valid: "pass",
    bad_commit: "b".repeat(40), bad_exit: 2, bad_refusal: "bad-config", repaired_commit: "c".repeat(40), candidate_repair: "pass",
    old_state_before: { ...oldState }, old_state_after: { ...oldState }, promotion_executed: false,
  };
  const toolchain = {
    schema: "rightkit.gate-toolchain-journey/1", commit: "d".repeat(40), engine,
    pin: "1.100.1", profile: "minimal", components: ["rustfmt", "clippy"], initially_empty: true, rustup_home: rustup,
    homes: [pathApi.join(root, "home-a"), pathApi.join(root, "home-b")],
    shared_install_lock: pathApi.join(rustup, ".rustright-install.lock"), shared_requests_dir: requests,
    proxy_sha256: "e".repeat(64), probe_sha256: probeSha256, floor_sha256: oldState.floor_sha256,
    preflight: { status: "refused", check: "pinned-rustc-version", installers: 0, local_jobs: 0, go_qa: 0 },
    interruption: { after_progress: "info: downloading component 'rustc'", delegate: { pid: 101, parent_pid: 100,
      started: "synthetic process identity" }, at_ms: 1_800_000_000_000, method: "owned-delegate-tree" },
    recovery: "pass", cross_home_reuse: "pass", max_active_installers: 1, installer_attempts: 2,
    completed_installations: 1, local_jobs: 0, go_qa: 0,
    installed_marker: { file: pathApi.join(requests, "f".repeat(32), ".installed"), sha256: "0".repeat(64), pin: "1".repeat(64) },
    ledger_sha256: "2".repeat(64), seconds: 1,
  };
  return { upgrade, toolchain };
}
