//! The database-free half of `rightkit-job-queue`: `JobError`, the stdio/CLI dispatcher,
//! the engine supervisor and client, the doctor probe and the C ABI. `rightkit-job-queue`
//! re-exports all of it under its own feature names, so an app keeps depending on that crate.
//! `unsafe` is denied module by module; only `ffi` and `stdio_takeover` use it.

#[cfg(feature = "supervisor")]
#[deny(unsafe_code)]
mod child_supervisor;
#[cfg(feature = "app-cli")]
#[deny(unsafe_code)]
mod cli_error;
#[cfg(feature = "supervisor")]
#[deny(unsafe_code)]
mod client;
#[cfg(feature = "serve")]
#[deny(unsafe_code)]
mod contract;
#[cfg(feature = "crash")]
#[deny(unsafe_code)]
mod crash_observer;
#[cfg(feature = "daemon")]
#[deny(unsafe_code)]
mod daemon_error;
#[cfg(feature = "doctor")]
#[deny(unsafe_code)]
mod doctor_probe;
#[deny(unsafe_code)]
mod error;
#[cfg(feature = "ffi")]
pub mod ffi;
#[deny(unsafe_code)]
mod inline;
#[cfg(feature = "protocol")]
#[deny(unsafe_code)]
mod launch;
#[deny(unsafe_code)]
pub mod lease;
#[cfg(feature = "doctor")]
#[deny(unsafe_code)]
mod one_shot;
#[cfg(feature = "protocol")]
mod stdio_takeover;
#[cfg(feature = "supervisor")]
#[deny(unsafe_code)]
mod supervisor;
#[cfg(feature = "protocol")]
#[deny(unsafe_code)]
mod wire;

#[cfg(feature = "supervisor")]
pub use child_supervisor::{
    ChildBoot, ChildSession, ChildStatus, ChildStdio, ChildSupervisor, ChildSupervisorConfig,
    DEFAULT_CHILD_READY_TIMEOUT,
};
#[cfg(feature = "supervisor")]
pub use client::{
    ChildExit, ClientOptions, ContractRequirement, EngineClient, EventFrame, OnEventFrame,
    ProgressDeadline, ProtocolError, ProtocolErrorSink, DEFAULT_HELLO_TIMEOUT,
};
#[cfg(feature = "serve")]
pub use contract::{
    exit_code_for, exit_with_error, parse_flags, read_only_reply, run_cli, run_cli_delivered,
    run_cli_framed, serve, serve_report, CommandSet, Dispatcher, DoctorFn, ErrorRedactor,
    EventEmitter, Flags, Framing, Outcome, ReadinessFn, ServeReport, Sink,
};
#[cfg(feature = "input-file")]
pub use contract::{expand_input_file, INPUT_FILE_MAX};
#[cfg(feature = "crash")]
pub use crash_observer::CrashExitObserver;
#[cfg(feature = "doctor")]
pub use doctor_probe::{
    parse_doctor, run_doctor, DoctorOptions, DoctorProbe, DEFAULT_DOCTOR_TIMEOUT,
    DOCTOR_CLEANUP_TIMEOUT, MAX_DOCTOR_BYTES, MAX_DOCTOR_CACHE_ENTRIES,
};
#[cfg(feature = "store")]
pub use error::OpenFailure;
pub use error::{
    ErrorOrigin, JobError, JobResult, CONTRACT_VERSION_MISMATCH, CURSOR_MISMATCH, DB_UNREADABLE,
    DELIVERY_UNKNOWN, HANDLER_UNSETTLED, HOST_HANDOFF, INTERRUPTED, INVALID_CURSOR, JOB_EXISTS,
    REVISION_CONFLICT, STALE_ATTEMPT, STALLED, SUPERSEDED, UNCERTAIN,
};
pub use inline::{
    cancel_dry_run, ActivityOptions, ActivityRegistry, ActivitySnapshot, CountUnit, Counts,
    InlineCancelRegistry, InlineJobGuard,
};
#[cfg(feature = "protocol")]
pub use launch::{read_launch_frame, LaunchError};
#[cfg(feature = "doctor")]
pub use one_shot::{
    OneShot, RawOutput, DEFAULT_CAPTURE_LIMIT, DEFAULT_MAX_ARG_BYTES, DEFAULT_ONE_SHOT_TIMEOUT,
    ONE_SHOT_CLEANUP_TIMEOUT,
};
#[cfg(feature = "protocol")]
pub use stdio_takeover::take_frame_io;
#[cfg(feature = "supervisor")]
pub use supervisor::{
    CallOptions, EngineSupervisor, ExitObserver, ExitReason, HandshakeCall, HandshakeMode,
    HealthCheck, InitialFailure, LaunchFrame, Lifecycle, LifecycleEvent, RawParams, Readiness,
    ShutdownOutcome, ShutdownReport, SupervisorConfig, SupervisorStatus, Terminal,
    LAUNCH_FRAME_FAILED, MAX_LAUNCH_FRAME_BYTES,
};
#[cfg(feature = "protocol")]
pub use wire::{finite_frame_limit, CONTRACT_VERSION, DEFAULT_FRAME_LIMIT, MAX_FRAME_LIMIT};
/// The buffer type [`HandshakeCall::new`] takes for its params, re-exported so a host builds it
/// with the `zeroize` this crate links.
#[cfg(feature = "supervisor")]
pub use zeroize::Zeroizing;
// Re-exported so a host that only depends on rightkit-job-queue can build the policy and spawn command.
#[cfg(feature = "supervisor")]
pub use rightkit_child_process::{JobAssignmentMode, OwnedCommand, RestartMode, RestartPolicy};

#[cfg(test)]
mod test_programs;
