//! Speech-model activation, install and prewarm over the dictation runtime: the
//! [`install_flow`] hosts, backed by the runtime lock and the sidecar.
//!
//! The application supplies its settings, its model paths and its wording in [`ModelPolicy`].

use std::future::Future;
use std::time::{Duration, Instant};

use rightkit_dictation_models::install_flow::{
    self, ActivationHost, EngineGuard, EngineLock, InstallHost, InstallText, LockedEngine,
    ModelInstall,
};
use rightkit_dictation_models::local_model_status::{
    canonical_local_asr_backend, install_spec, AsrRelease, LocalAsrModelStatus,
};
use rightkit_dictation_models::model_flow::FlowText;
use serde::Serialize;

use crate::dictation_error::error_log_code;
use crate::runtime_lock::{runtime_lock_for_commands, with_backend_transition, RuntimeLockGuard};
use crate::state_decisions::session_busy;
use crate::telemetry::log_message;

/// What the application decides about its speech models.
#[derive(Clone, Copy)]
pub struct ModelPolicy {
    /// The backend the engine launches with for this entitlement.
    pub launch_backend: fn() -> String,
    /// The backend whose model lives in the shared store.
    pub shared_backend: &'static str,
    /// Persist the switch off the retired backend, called only after the replacement loaded.
    pub finalize_retired_switch: fn() -> Result<(), String>,
    /// Whether the model of a backend resolves on disk.
    pub model_present: fn(backend: &str) -> bool,
    /// Reclaim the superseded model directories.
    pub reclaim_superseded: fn(),
    /// Error while a dictation is in progress.
    pub busy: &'static str,
    /// Error when no model is installed.
    pub not_installed: &'static str,
}

/// The [`install_flow`] host of one application.
#[derive(Clone, Copy)]
pub struct ModelHost(pub ModelPolicy);

struct RuntimeEngine(RuntimeLockGuard);

impl EngineGuard for RuntimeEngine {
    fn shutdown_resident(&mut self) {
        self.0.shutdown_resident_backend();
    }

    fn prewarm(&mut self) -> Result<(), String> {
        self.0.prewarm()
    }
}

impl LockedEngine for RuntimeEngine {
    fn dictation_active(&self) -> bool {
        engine_in_use(&self.0)
    }
}

/// A dictation in progress, or a file job that runs without the runtime lock.
fn engine_in_use(runtime: &RuntimeLockGuard) -> bool {
    session_busy(&runtime.app_state()) || crate::runtime::file_job_running()
}

impl ActivationHost for ModelHost {
    fn launch_backend_is_shared(&self) -> bool {
        (self.0.launch_backend)() == self.0.shared_backend
    }

    fn acquire_idle_engine(&self) -> Result<Option<Box<dyn EngineGuard + '_>>, String> {
        let runtime = runtime_lock_for_commands()?;
        if runtime.engine_supervisor_handle().is_none() {
            return Ok(None);
        }
        if engine_in_use(&runtime) {
            return Err(self.0.busy.to_string());
        }
        Ok(Some(Box::new(RuntimeEngine(runtime))))
    }

    fn finalize_retired_switch(&self) -> Result<(), String> {
        (self.0.finalize_retired_switch)()
    }

    fn fallback_model_present(&self) -> bool {
        (self.0.model_present)(&(self.0.launch_backend)())
    }

    fn reclaim_superseded(&self) {
        (self.0.reclaim_superseded)();
    }
}

impl EngineLock for ModelHost {
    fn lock(&self) -> Result<Box<dyn LockedEngine + '_>, String> {
        Ok(Box::new(RuntimeEngine(runtime_lock_for_commands()?)))
    }
}

/// A file job ends without a state change, so the install wait looks for its end this often.
const FILE_JOB_POLL: Duration = Duration::from_millis(250);

impl InstallHost for ModelHost {
    fn dictation_idle(&self) -> bool {
        !crate::runtime::file_job_running() && crate::sidecar::dictation_idle()
    }

    fn wait_for_dictation_idle(&self, budget: Duration) -> bool {
        let started = Instant::now();
        loop {
            let left = budget.saturating_sub(started.elapsed());
            if !crate::runtime::file_job_running() {
                let idle = crate::sidecar::wait_for_dictation_idle(left);
                // A file job that started during that wait is waited for too.
                if !idle || !crate::runtime::file_job_running() {
                    return idle;
                }
            } else if left.is_zero() {
                return false;
            } else {
                std::thread::sleep(FILE_JOB_POLL.min(left));
            }
        }
    }
}

/// No speech model could be activated. Displays as `speech_model_unavailable: <cause>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelUnavailable(pub String);

impl ModelUnavailable {
    /// The stable code a caller matches on.
    pub const CODE: &'static str = "speech_model_unavailable";
}

impl std::fmt::Display for ModelUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", Self::CODE, self.0)
    }
}

/// Why [`ModelHost::restart_resident`] left no engine running.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestartFailure {
    /// The speech model is not available.
    Model(String),
    /// The engine did not start.
    Engine(String),
}

/// The renderer's model progress payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ModelProgress {
    pub backend: String,
    pub phase: String,
    pub received: u64,
    pub total: u64,
    pub message: String,
}

/// Messages of [`ModelHost::prewarm`].
#[derive(Clone, Copy, Debug)]
pub struct PrewarmText {
    pub preparing: &'static str,
    pub ready: &'static str,
}

/// The values of one application's model downloads.
#[derive(Clone, Copy, Debug)]
pub struct DownloadPolicy<'a> {
    /// Owner id recorded in the shared store's refs.
    pub app_id: &'a str,
    pub worker_base: &'a str,
    pub timeout: Duration,
    pub progress_step_bytes: u64,
    pub max_archive_bytes: u64,
    pub max_installed_bytes: u64,
    pub operation_gate_wait: Duration,
    pub idle_wait: Duration,
    /// `{label}` in `archive.downloading_named` is replaced by the release's label.
    pub text: InstallText<'a>,
}

/// Run one model download and log how it ended, as `model_download_result`.
pub async fn logged_download(
    backend: &str,
    attempt: impl Future<Output = Result<LocalAsrModelStatus, String>>,
) -> Result<LocalAsrModelStatus, String> {
    let started = Instant::now();
    let result = attempt.await;
    log_message(
        "model_download_result",
        &download_result_line(backend, &result, started.elapsed().as_millis()),
    );
    result
}

fn download_result_line(
    backend: &str,
    result: &Result<LocalAsrModelStatus, String>,
    elapsed_ms: u128,
) -> String {
    match result {
        Ok(status) => format!(
            "backend={backend} ok installed={} source={} elapsed_ms={elapsed_ms}",
            status.installed, status.source
        ),
        Err(error) => format!("backend={backend} error={error:?} elapsed_ms={elapsed_ms}"),
    }
}

impl ModelHost {
    /// Install the release of `backend` through [`install_flow::install_model`] and answer with
    /// the canonical backend that was installed. The release of
    /// [`ModelPolicy::shared_backend`] goes to the shared store. Blocking.
    pub fn install(
        &self,
        backend: &str,
        releases: &[AsrRelease<'_>],
        policy: &DownloadPolicy<'_>,
        device_id: &str,
        emit: impl Fn(ModelProgress),
    ) -> Result<&'static str, String> {
        let spec = install_spec(backend, releases)
            .ok_or_else(|| format!("no model release for backend {backend}"))?;
        let downloading_named = policy
            .text
            .archive
            .downloading_named
            .replace("{label}", spec.label);
        install_flow::install_model(
            self,
            &ModelInstall {
                backend: spec.backend,
                shared_store: spec.backend == self.0.shared_backend,
                route: spec.route,
                archive_top_level: spec.archive_top_level,
                install_subdir: spec.install_subdir,
                sha_pin: spec.sha_pin,
                app_id: policy.app_id,
                worker_base: policy.worker_base,
                device_id,
                timeout: policy.timeout,
                progress_step_bytes: policy.progress_step_bytes,
                max_archive_bytes: policy.max_archive_bytes,
                max_installed_bytes: policy.max_installed_bytes,
                operation_gate_wait: policy.operation_gate_wait,
                idle_wait: policy.idle_wait,
            },
            &InstallText {
                archive: FlowText {
                    downloading_named: &downloading_named,
                    ..policy.text.archive
                },
                ..policy.text
            },
            &|phase, received, total, message| {
                emit(ModelProgress {
                    backend: spec.backend.to_string(),
                    phase: phase.to_string(),
                    received,
                    total,
                    message: message.to_string(),
                });
            },
            log_message,
        )?;
        Ok(spec.backend)
    }

    /// Activate the shared model when this process has not verified it yet. See
    /// [`install_flow::ensure_active`].
    pub fn ensure_active(&self) -> Result<(), ModelUnavailable> {
        install_flow::ensure_active(self, self.0.not_installed, log_message)
            .map_err(ModelUnavailable)
    }

    /// Run the boot's shared-model activation. See [`install_flow::prepare_shared_model`].
    pub fn prepare_shared(&self) -> Result<bool, String> {
        install_flow::prepare_shared_model(self, false, log_message)
    }

    /// Replace the resident engine with one on the settings and the model as they are now.
    pub fn restart_resident(&self) -> Result<(), RestartFailure> {
        self.ensure_active()
            .map_err(|error| RestartFailure::Model(error.0))?;
        let mut runtime = runtime_lock_for_commands().map_err(RestartFailure::Engine)?;
        if crate::runtime::file_job_running() {
            return Err(RestartFailure::Engine(self.0.busy.to_string()));
        }
        runtime.shutdown_resident_backend();
        runtime.prewarm().map_err(RestartFailure::Engine)
    }

    /// Activate the model and load it into the engine, under the backend transition gate. Blocking.
    /// `emit` receives `preparing` before and `installed` after a success, for a local backend only.
    pub fn prewarm(
        &self,
        backend: &str,
        source: &str,
        text: PrewarmText,
        emit: impl Fn(ModelProgress),
    ) -> Result<(), String> {
        log_message("engine_prewarm_requested", &format!("source={source}"));
        let row = local_row(backend);
        let progress = |phase: &str, count: u64, message: &str| {
            if let Some(row) = row {
                emit(ModelProgress {
                    backend: row.to_string(),
                    phase: phase.to_string(),
                    received: count,
                    total: count,
                    message: message.to_string(),
                });
            }
        };
        progress("preparing", 0, text.preparing);
        let result = with_backend_transition(|| {
            self.ensure_active().map_err(|error| error.to_string())?;
            crate::sidecar::prewarm_staged()
        });
        match &result {
            Ok(()) => {
                log_message("engine_prewarm_complete", &format!("source={source}"));
                progress("installed", 1, text.ready);
            }
            Err(error) => log_message(
                "engine_prewarm_error",
                &format!("code={}", error_log_code(error)),
            ),
        }
        result
    }
}

/// The model row a stored backend choice shows progress on; `None` for a backend with no local
/// model of this family.
fn local_row(backend: &str) -> Option<&'static str> {
    backend
        .trim()
        .to_ascii_lowercase()
        .starts_with("parakeet")
        .then(|| canonical_local_asr_backend(backend))
}

/// The engine facts a settings or about UI reads.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct EngineInfo {
    pub mode: String,
    pub cold_load_s: Option<f64>,
}

/// The running engine's info: the lock-free snapshot, else read under the runtime lock. Blocking:
/// run it off the async runtime.
pub fn engine_info() -> Result<EngineInfo, String> {
    let info = match crate::runtime::engine_info_lock_free() {
        Some(info) => info,
        None => runtime_lock_for_commands()?.engine_info()?,
    };
    Ok(EngineInfo {
        mode: info.mode,
        cold_load_s: info.cold_load_s,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(launch: fn() -> String) -> ModelHost {
        ModelHost(ModelPolicy {
            launch_backend: launch,
            shared_backend: "parakeet-tdt",
            finalize_retired_switch: || Ok(()),
            model_present: |backend| backend == "parakeet-tdt",
            reclaim_superseded: || {},
            busy: "busy",
            not_installed: "missing",
        })
    }

    #[test]
    fn the_shared_model_is_only_the_launch_backend_that_uses_the_store() {
        assert!(policy(|| "parakeet-tdt".into()).launch_backend_is_shared());
        assert!(!policy(|| "cloud".into()).launch_backend_is_shared());
    }

    #[test]
    fn the_fallback_model_is_the_one_the_engine_would_launch() {
        assert!(policy(|| "parakeet-tdt".into()).fallback_model_present());
        assert!(!policy(|| "parakeet-unified".into()).fallback_model_present());
    }

    #[test]
    fn a_shared_model_install_does_not_start_under_a_file_job() {
        let _job = crate::runtime::FileJob::begin();
        let host = policy(|| "parakeet-tdt".into());
        assert!(!host.dictation_idle());
        assert!(!host.wait_for_dictation_idle(Duration::ZERO));
    }

    #[test]
    fn a_backend_outside_the_shared_store_needs_no_activation() {
        assert_eq!(policy(|| "cloud".into()).ensure_active(), Ok(()));
    }

    #[test]
    fn a_backend_without_a_release_is_refused_by_the_name_it_was_asked_by() {
        const TEXT: FlowText<'static> = FlowText {
            downloading_named: "",
            downloading: "",
            verifying: "",
            installing_archive: "",
            installing_shared: "",
            preparing: "",
            ready: "",
            checksum_missing: "",
            incomplete_archive: "",
        };
        let download = DownloadPolicy {
            app_id: "app",
            worker_base: "https://example.invalid",
            timeout: Duration::ZERO,
            progress_step_bytes: 1,
            max_archive_bytes: 1,
            max_installed_bytes: 1,
            operation_gate_wait: Duration::ZERO,
            idle_wait: Duration::ZERO,
            text: InstallText {
                shared: TEXT,
                archive: TEXT,
                waiting_for_dictation: "",
                dictation_still_running: "",
                activation_deferred: "",
                ready: "",
            },
        };
        assert_eq!(
            policy(|| "cloud".into()).install(" Other ", &[], &download, "device", |_| {}),
            Err("no model release for backend  Other ".to_string())
        );
    }

    #[test]
    fn a_download_result_line_keeps_the_backend_as_asked() {
        let status = LocalAsrModelStatus {
            backend: "parakeet-tdt".into(),
            label: "Model".into(),
            installed: true,
            source: "shared",
            replacement_required: false,
        };
        assert_eq!(
            download_result_line("Parakeet-TDT", &Ok(status), 5),
            "backend=Parakeet-TDT ok installed=true source=shared elapsed_ms=5"
        );
        assert_eq!(
            download_result_line("x", &Err("no \"grant\"".into()), 7),
            "backend=x error=\"no \\\"grant\\\"\" elapsed_ms=7"
        );
    }

    #[test]
    fn only_a_local_backend_has_a_progress_row() {
        assert_eq!(local_row(" Parakeet-TDT "), local_row("parakeet-tdt"));
        assert!(local_row("parakeet-unified").is_some());
        assert_eq!(local_row("cloud"), None);
    }
}
