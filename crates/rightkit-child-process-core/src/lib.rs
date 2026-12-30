//! Process-ownership core of `rightkit-child-process`: spawn, identity, containment (job objects,
//! process groups, parent and session ties), cancellation, wait, capture, reaping, the process table
//! and the Tokio wrappers. Apps depend on `rightkit-child-process`, which re-exports it.

mod capture;
mod child_usage;
#[cfg(unix)]
mod descriptors;
mod detached_run;
#[cfg(unix)]
mod exit_watch;
mod foreign;
#[cfg(unix)]
mod identity;
mod journal;
mod liveness;
#[cfg(any(unix, windows))]
mod native_capture;
mod no_window;
mod owned;
#[cfg(feature = "tokio")]
mod owned_tokio;
mod parent_tie;
mod process_handle;
mod process_table;
#[cfg(unix)]
mod process_unix;
#[cfg(windows)]
mod process_windows;
#[cfg(windows)]
#[doc(hidden)]
pub use process_windows::os_error;
mod registry;
mod run;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod session_tie;
#[cfg(windows)]
mod spawn_windows;
mod stderr_tail;
mod terminal;
#[cfg(feature = "tokio")]
pub mod tokio_support;
#[cfg(unix)]
mod unix_child;
#[cfg(windows)]
pub mod windows_job;
pub use capture::{read_bounded, CapturedOutput, OutputCapture};
pub use child_usage::ChildUsage;
#[cfg(unix)]
pub use descriptors::{jobserver_descriptors, SanitizeDescriptors};
pub use detached_run::{limit_for, output_detached_within, status_detached_within, ArgLimit};
pub use foreign::{
    find_processes, process_group_exists, suspend_current_process, sweep, sweep_descendants,
    sweep_matching, wait_process_group_empty, AdoptedIdentity, AdoptedSignal, CloseRequest,
    IdentityCheck, MatchSweepOptions, MatchSweepReport, MatchedProcess, ProcessQuery, SignalResult,
    StartToken, SweepReport,
};
#[cfg(unix)]
pub use foreign::{resume_session, signal_session, suspend_session};
pub use journal::{recover as recover_journal, JournalRecovery, WorkerJournal};
pub use liveness::{pid_liveness, PidLiveness};
#[cfg(any(unix, windows))]
pub use native_capture::NativeOutputCapture;
pub use no_window::{command_std, NoWindow, CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW};
pub use owned::{
    AdoptedProcess, BreakawayDenied, JobAssignmentFailure, JobAssignmentMode, OwnedChild,
    OwnedCommand, ProcessPriority, RawHandleOrFd, ReapOutcome, TerminationOptions, TreeTermination,
    UnixContainment, WaitOutcome, DEFAULT_DROP_REAP_TIMEOUT, DEFAULT_ENV_ALLOWLIST,
};
#[cfg(feature = "tokio")]
pub use owned_tokio::{AsyncStderr, AsyncStdin, AsyncStdout, OwnedTokioChild};
pub use parent_tie::{tie_group_to_parent, tie_group_to_parent_after, tie_session_to_parent};
pub use process_handle::ProcessHandle;
pub use process_table::{process_table, ProcessEntry};
pub use registry::{owned_count, terminate_all_owned, TerminateAllReport};
pub use run::{
    run, run_command, run_command_capture, run_command_capture_secret_stdin, run_streaming,
    run_with_stdin, status_with_timeout, CaptureOptions, LeaderTermination, RunOptions, RunOutput,
    RunnerFailure, RunnerPhase, StreamOptions, StreamOutput,
};
#[cfg(windows)]
pub use spawn_windows::{with_windows_spawn_lock, WindowsChild, WindowsSpawnConfig, WindowsStdio};
pub use stderr_tail::StderrTail;
pub use terminal::{command_terminal, status_inherited_terminal};
#[cfg(unix)]
pub use unix_child::UnixChild;
#[cfg(windows)]
pub use windows_job::{ExitReason, WindowsJob, WindowsJobBuilder, DEFAULT_ACTIVE_PROCESS_LIMIT};
#[cfg(windows)]
mod job_keeper;
#[cfg(windows)]
pub use job_keeper::JobKeeper;
