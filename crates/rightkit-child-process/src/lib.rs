//! `OwnedCommand::inherit_handles_only` restricts inheritance to caller handles/fds plus stdio (Unix children inherit no other descriptor by default, `inherit_fds` adds some, `inherit_all_descriptors(true)` opts out); Windows requires `windows_spawn_config` for opaque Command settings.

pub mod adopted_stop;
mod bundled_app;
mod bundled_helper;
#[cfg(windows)]
pub mod file_holders;
mod git_read;
mod health;
mod launch;
pub mod login_shell;
mod power;
mod quiet;
mod read_ledger;
mod restart;
pub mod reveal;
pub mod sibling;
mod stall;
#[cfg(feature = "tokio")]
pub use rightkit_child_process_core::tokio_support;
mod usage;
mod usage_pid;
pub use bundled_app::{probe_codesign, resolve_app_in_bundle, resolve_bundled_app};
pub use bundled_helper::{
    is_team_id, login_item_in_bundle, login_item_in_bundle_with, resolve_bundled,
    resolve_bundled_login_item, resolve_bundled_login_item_with, resolve_in_bundle,
    team_requirement, verify_team_signature, BundledHelperError, LoginItemOptions,
};
pub use git_read::{export_tree, git_program, run_git_read, run_git_read_with_stdin};
pub use health::{HealthOutcome, HealthPolicy, HealthProbe, HealthTracker};
pub use launch::{launch_app, launch_bundle, open_url};
pub use power::{PowerAssertion, PowerKind};
pub use quiet::run_or_stderr;
pub use read_ledger::ReadLedger;
pub use restart::{
    ConsecutiveFailures, Generation, RestartMode, RestartOutcome, RestartPermit, RestartPolicy,
    RestartTracker,
};
#[cfg(windows)]
pub use rightkit_child_process_core::windows_job;
pub use rightkit_child_process_core::ChildUsage;
#[cfg(windows)]
pub use rightkit_child_process_core::JobKeeper;
#[cfg(any(unix, windows))]
pub use rightkit_child_process_core::NativeOutputCapture;
pub use rightkit_child_process_core::ProcessHandle;
pub use rightkit_child_process_core::StderrTail;
#[cfg(unix)]
pub use rightkit_child_process_core::UnixChild;
pub use rightkit_child_process_core::{
    command_std, NoWindow, CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW,
};
pub use rightkit_child_process_core::{command_terminal, status_inherited_terminal};
pub use rightkit_child_process_core::{
    find_processes, process_group_exists, suspend_current_process, sweep, sweep_descendants,
    sweep_matching, wait_process_group_empty, AdoptedIdentity, AdoptedSignal, CloseRequest,
    IdentityCheck, MatchSweepOptions, MatchSweepReport, MatchedProcess, ProcessQuery, SignalResult,
    StartToken, SweepReport,
};
#[cfg(unix)]
pub use rightkit_child_process_core::{jobserver_descriptors, SanitizeDescriptors};
pub use rightkit_child_process_core::{
    limit_for, output_detached_within, status_detached_within, ArgLimit,
};
pub use rightkit_child_process_core::{owned_count, terminate_all_owned, TerminateAllReport};
pub use rightkit_child_process_core::{pid_liveness, PidLiveness};
pub use rightkit_child_process_core::{process_table, ProcessEntry};
pub use rightkit_child_process_core::{read_bounded, CapturedOutput, OutputCapture};
pub use rightkit_child_process_core::{recover_journal, JournalRecovery, WorkerJournal};
#[cfg(unix)]
pub use rightkit_child_process_core::{resume_session, signal_session, suspend_session};
pub use rightkit_child_process_core::{
    run, run_command, run_command_capture, run_command_capture_secret_stdin, run_streaming,
    run_with_stdin, status_with_timeout, CaptureOptions, LeaderTermination, RunOptions, RunOutput,
    RunnerFailure, RunnerPhase, StreamOptions, StreamOutput,
};
pub use rightkit_child_process_core::{
    tie_group_to_parent, tie_group_to_parent_after, tie_session_to_parent,
};
#[cfg(windows)]
pub use rightkit_child_process_core::{
    with_windows_spawn_lock, WindowsChild, WindowsSpawnConfig, WindowsStdio,
};
pub use rightkit_child_process_core::{
    AdoptedProcess, BreakawayDenied, JobAssignmentFailure, JobAssignmentMode, OwnedChild,
    OwnedCommand, ProcessPriority, RawHandleOrFd, ReapOutcome, TerminationOptions, TreeTermination,
    UnixContainment, WaitOutcome, DEFAULT_DROP_REAP_TIMEOUT, DEFAULT_ENV_ALLOWLIST,
};
#[cfg(feature = "tokio")]
pub use rightkit_child_process_core::{AsyncStderr, AsyncStdin, AsyncStdout, OwnedTokioChild};
#[cfg(windows)]
pub use rightkit_child_process_core::{
    ExitReason, WindowsJob, WindowsJobBuilder, DEFAULT_ACTIVE_PROCESS_LIMIT,
};
pub use stall::{
    Ack, Cooldown, HeartbeatConfig, HeartbeatEvent, HeartbeatWatch, StallConfig, StallEvent,
    StallWatchdog,
};
pub use usage::{
    observe_idle, observe_idle_with_threads, process_usage, process_usage_with_threads,
    thread_deltas, tree_usage, BudgetLabels, IdleObservation, IdleThreadObservation,
    ProcessThreads, ProcessUsage, ThreadDelta, ThreadDeltas, ThreadSample, TreeUsage, UsageRates,
    UsageSampler,
};
pub use usage_pid::{
    process_usage_of, process_usage_of_identity, run_soak, PidUsage, SoakEnd, SoakSampler,
};
