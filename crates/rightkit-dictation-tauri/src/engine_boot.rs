//! The engine boot of an application launch.

use rightkit_tauri_shell::run_support::{self, GateLines};

use crate::engine_events::ensure_engine_runtime_booted;
use crate::shell::Shell;
use crate::telemetry;

/// Boot the engine at launch, once onboarding is complete and the runtime models are present;
/// otherwise log which of `lines` applies. The boot runs on its own thread: `wait` holds it back,
/// the retired model store is reclaimed, then the engine starts. When the thread cannot be
/// spawned the engine boots inline, without the wait and the reclaim.
pub fn boot_engine_at_startup(
    shell: Shell,
    onboarding_complete: bool,
    runtime_ready: bool,
    lines: GateLines,
    wait: impl FnOnce() + Send + 'static,
) {
    run_support::run_gated(
        onboarding_complete,
        runtime_ready,
        lines,
        telemetry::log_message,
        || {
            let boot = shell.clone();
            rightkit_tauri_shell::startup::spawn_or_inline(
                "startup-gate",
                move || {
                    wait();
                    rightkit_dictation_models::install_flow::reclaim_retired_store_logged(
                        telemetry::log_message,
                    );
                    ensure_engine_runtime_booted(&boot, "setup");
                },
                |err| telemetry::log_message("startup_gate_spawn_failed", &err.to_string()),
                || ensure_engine_runtime_booted(&shell, "setup-spawn-fallback"),
            );
        },
    );
}
