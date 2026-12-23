//! `rightkit-qa run-tests`: compile an app's test binaries in the broker, run them outside it.
//!
//! The broker is for compiling. A test binary that runs minutes inside `rustright cargo test` holds a
//! broker slot for all of them, and everything else queues behind it (Pulse, 2026-10-23: 55 minutes with
//! 15 builds waiting). Real-app tests also cannot run there: the broker's context has no GUI session and a
//! scrubbed environment. This command is the one shared form of what five apps hand-rolled
//! (`scripts/run-ui-tests.sh`, `postright/scripts/run-e2e.sh`, `viewright/scripts/qa-native.sh`,
//! `pulse/scripts/gate.sh` with `run-test-bins.py`):
//!
//! 1. **Compile** with `cargo test --no-run --message-format=json` through the managed client
//!    (`rustright cargo ...`) when it resolves on `PATH`, else plain cargo (a cloud host; `require_broker`
//!    refuses that), or take an existing listing (`--from-cargo-json`). The compile argv passes the same
//!    validator the journeys build uses: compile-only, no `--target-dir`.
//! 2. **Select** the test executables from the `compiler-artifact` records
//!    ([`artifacts`](crate::run_tests::artifacts)).
//! 3. **Run** each one outside any broker job, from its package directory as cargo does, with bounded
//!    parallelism, a per-binary and a total deadline, the process tree killed on a deadline, libtest
//!    arguments passed through, and environment and working directory under control (`ExecCtx`).
//! 4. **Record** one JSON receipt, `rightkit.run-tests.receipt/1`
//!    ([`receipt`](crate::run_tests::receipt)), in the managed run storage
//!    (`<managed root>/runs/<app>-run-tests/<run id>/`), with every binary's output in files beside it.
//!
//! Exit codes: 0 every binary passed; 1 a binary failed, timed out or could not start, or a run rule
//! failed; 2 the run could not be set up (including: the compile listed no test binary); 3 the compile
//! failed. The whole file set is described in `docs/run-tests.md`.
// The links above are crate paths on purpose: `lib.rs` also documents `pub mod run_tests;` with an outer
// `///` line, and rustdoc then resolves the links of this whole combined text from the crate root, where a
// bare `artifacts` or `receipt` is not in scope. `ExecCtx` is `pub(crate)`, so it is a code span (a link
// from public docs to a private item is a rustdoc error under `-D warnings`).
/// Terminal output that never panics: with stdout or stderr closed (`run-tests | head`), a `println!` would
/// panic inside a worker thread and take the receipt with it. (Under `cfg(test)` the print macros are used,
/// because only they are captured by the test harness.)
macro_rules! say {
    ($($arg:tt)*) => {{
        {
            use std::io::Write as _;
            let _ = writeln!(std::io::stdout(), $($arg)*);
        }
    }};
}

macro_rules! shout {
    ($($arg:tt)*) => {{
        {
            use std::io::Write as _;
            let _ = writeln!(std::io::stderr(), $($arg)*);
        }
    }};
}

pub mod artifacts;
pub mod cli;
mod exec;
pub mod libtest;
mod lines;
pub mod receipt;

use crate::config::{QaConfig, RunTestsConfig, SnapshotConfig};
use crate::journeys::build_record::{parse_request_id, resolve_broker, validate_build_command};
use crate::retention;
use crate::snapshot::{self, Armed, OwnerConfig};
use crate::storage::{self, RunOutcome};
use crate::util::{canonical_plain, err, now_iso, Error, Result};
use artifacts::{parse_listing, TestBinary};
use exec::{run_to_files, ProcSpec};
use receipt::{
    judge, BinaryRecord, CompileRecord, HostInfo, Receipt, Rules, SettingsRecord, SnapshotRecord,
    Status, SurvivorRecord, Totals, Verdict, EXIT_COMPILE, EXIT_FAILED, EXIT_SETUP, RECEIPT_SCHEMA,
};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Run storage uses `<app>-run-tests` as the app key, so the retention of these runs (newest pass per app
/// and kind, every failure) never evicts the app's journeys receipt.
pub const STORAGE_SUFFIX: &str = "-run-tests";
/// The cargo JSON listing, kept in the run directory.
pub const LISTING_FILE: &str = "listing.jsonl";
/// The compile's stderr (cargo's human output), kept in the run directory.
pub const COMPILE_STDERR_FILE: &str = "compile.stderr.log";
/// Per-binary stdout and stderr files live here.
pub const LOGS_DIR: &str = "logs";
/// A failed binary's output is shown to the terminal this many lines at most.
const FAILURE_TAIL_LINES: usize = 40;
const FAILURE_TAIL_BYTES: u64 = 16 * 1024;
const TMP_ROOT_PREFIX: &str = "rkt-";
const SNAPSHOT_ID_ENV: &str = "RIGHTKIT_JOURNEYS_SNAPSHOT_ID";

/// Which compiler front end builds the test executables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildWith {
    /// `rustright cargo ...` when `rustright` resolves on `PATH`, else plain cargo (never when
    /// `require_broker` is set).
    Auto,
    /// `rustright cargo ...` only; a host without it fails.
    Rustright,
    /// Plain cargo. Refused when `require_broker` is set.
    Cargo,
}

impl BuildWith {
    pub fn parse(text: &str) -> Result<Self> {
        match text {
            "auto" => Ok(BuildWith::Auto),
            "rustright" => Ok(BuildWith::Rustright),
            "cargo" => Ok(BuildWith::Cargo),
            other => err(format!(
                "--build-with {other:?}: expected auto, rustright or cargo"
            )),
        }
    }
}

/// Where each test binary runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CwdMode {
    /// The package directory (the directory of the manifest that owns the target), as cargo does.
    Package,
    /// The app root.
    Workspace,
    /// A directory (relative to the app root unless absolute).
    Path(PathBuf),
}

impl CwdMode {
    pub fn parse(text: &str) -> Self {
        match text.trim() {
            "package" => CwdMode::Package,
            "workspace" => CwdMode::Workspace,
            other => CwdMode::Path(PathBuf::from(other)),
        }
    }

    pub fn as_text(&self) -> String {
        match self {
            CwdMode::Package => "package".to_string(),
            CwdMode::Workspace => "workspace".to_string(),
            CwdMode::Path(p) => p.display().to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListingSource {
    File(PathBuf),
    Stdin,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// Compile with `cargo test --no-run --message-format=json <cargo_args>`.
    Compile {
        cargo_args: Vec<String>,
        build_with: BuildWith,
    },
    /// Take the executables from an existing cargo JSON listing; nothing is compiled.
    Listing(ListingSource),
}

/// The merged settings of a run (command line over config file over defaults).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub parallel: usize,
    pub binary_timeout: Duration,
    pub total_timeout: Duration,
    pub compile_timeout: Duration,
    pub cwd: CwdMode,
    pub env: BTreeMap<String, String>,
    pub unset_env: Vec<String>,
    pub isolate_tmp: bool,
    pub deny_ignored: bool,
    pub allow_empty: bool,
    pub require_broker: bool,
    pub show_output: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            parallel: RunTestsConfig::DEFAULT_PARALLEL,
            binary_timeout: Duration::from_secs(RunTestsConfig::DEFAULT_BINARY_TIMEOUT_S),
            total_timeout: Duration::from_secs(RunTestsConfig::DEFAULT_TOTAL_TIMEOUT_S),
            compile_timeout: Duration::from_secs(RunTestsConfig::DEFAULT_COMPILE_TIMEOUT_S),
            cwd: CwdMode::Package,
            env: BTreeMap::new(),
            unset_env: RunTestsConfig::DEFAULT_UNSET_ENV
                .iter()
                .map(|s| s.to_string())
                .collect(),
            isolate_tmp: false,
            deny_ignored: false,
            allow_empty: false,
            require_broker: false,
            show_output: false,
        }
    }
}

impl Settings {
    fn record(&self, test_args: &[String], config: Option<&Path>) -> SettingsRecord {
        SettingsRecord {
            parallel: self.parallel,
            binary_timeout_s: self.binary_timeout.as_secs(),
            total_timeout_s: self.total_timeout.as_secs(),
            compile_timeout_s: self.compile_timeout.as_secs(),
            test_args: test_args.to_vec(),
            cwd: self.cwd.as_text(),
            env_keys: self.env.keys().cloned().collect(),
            unset_env: self.unset_env.clone(),
            isolate_tmp: self.isolate_tmp,
            deny_ignored: self.deny_ignored,
            allow_empty: self.allow_empty,
            require_broker: self.require_broker,
            config: config.map(|p| p.display().to_string()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Options {
    /// The app root: where cargo runs, and where `cwd = "workspace"` points.
    pub root: PathBuf,
    /// The app key (`genright`). Names the run storage as `<app>-run-tests`.
    pub app: String,
    /// The managed root; `None` means `RIGHTKIT_MANAGED_ROOT` or the platform default.
    pub managed_root: Option<PathBuf>,
    pub run_id: Option<String>,
    pub source: Source,
    /// Libtest arguments passed to every binary (`--skip x`, `--exact`, a filter, `--nocapture`).
    pub test_args: Vec<String>,
    pub settings: Settings,
    /// Also copy the receipt here.
    pub receipt_copy: Option<PathBuf>,
    /// The config file the defaults came from, for the receipt.
    pub config_path: Option<PathBuf>,
    /// Installed executable used for credential operations; never a TOML schema extension.
    pub credential_owner: Option<PathBuf>,
}

/// What a run produced.
#[derive(Debug, Clone)]
pub struct Outcome {
    pub exit_code: i32,
    pub receipt_path: PathBuf,
    pub run_dir: PathBuf,
    pub receipt: Receipt,
}

// ------------------------------------------------------------------------------ the compile

/// How the compile is spawned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompilePlan {
    pub program: PathBuf,
    pub args: Vec<String>,
    /// True for `rustright cargo ...`.
    pub managed: bool,
    /// Why the route is not the managed one, when it is not.
    pub note: Option<String>,
}

impl CompilePlan {
    pub fn argv(&self) -> Vec<String> {
        std::iter::once(self.program.display().to_string())
            .chain(self.args.iter().cloned())
            .collect()
    }
}

/// Choose and validate the compile command. The words go through
/// [`validate_build_command`] as `rustright cargo test <cargo_args> --no-run`: compile-only, JSON
/// messages, no `--target-dir`, `--out-dir` or `--artifact-dir`. `path_var` is the `PATH` to search for
/// `rustright`; `cargo_program` is the plain cargo to use (the `CARGO` variable, else `cargo`).
pub fn plan_compile(
    cargo_args: &[String],
    build_with: BuildWith,
    require_broker: bool,
    path_var: &std::ffi::OsStr,
    windows: bool,
    cargo_program: Option<&str>,
) -> Result<CompilePlan> {
    let mut words: Vec<String> = vec!["rustright".into(), "cargo".into(), "test".into()];
    words.extend(cargo_args.iter().filter(|a| *a != "--no-run").cloned());
    words.push("--no-run".into());
    let validated = validate_build_command(&words).map_err(|e| Error(format!("run-tests: {e}")))?;
    let managed = |program: PathBuf| CompilePlan {
        program,
        args: validated[1..].to_vec(),
        managed: true,
        note: None,
    };
    let plain = |note: &str| CompilePlan {
        program: PathBuf::from(cargo_program.unwrap_or("cargo")),
        args: validated[2..].to_vec(),
        managed: false,
        note: Some(note.to_string()),
    };
    let broker = resolve_broker("rustright", path_var, windows);
    match build_with {
        BuildWith::Cargo => {
            if require_broker {
                return err("run-tests: plain cargo is refused: require_broker is set, so this host compiles through the broker (`rustright cargo`) only");
            }
            Ok(plain("plain cargo was requested with --build-with cargo"))
        }
        BuildWith::Rustright => Ok(managed(broker.map_err(|e| Error(format!("run-tests: {e}")))?)),
        BuildWith::Auto => match broker {
            Ok(program) => Ok(managed(program)),
            Err(e) if require_broker => err(format!(
                "run-tests: require_broker is set and the broker is not available: {e}"
            )),
            Err(_) => Ok(plain(
                "`rustright` does not resolve on PATH, so plain cargo compiled (no broker on this host)",
            )),
        },
    }
}

// ------------------------------------------------------------------------------ execution

/// What the execution phase needs.
pub(crate) struct ExecCtx<'a> {
    pub root: &'a Path,
    pub logs: &'a Path,
    pub settings: &'a Settings,
    pub test_args: &'a [String],
    /// Snapshot context belonging to this run, never inherited from the caller.
    pub snapshot_env: Vec<(String, String)>,
    /// Parent of each binary's private temp directory (`isolate_tmp`).
    pub tmp_base: PathBuf,
    pub phase_start: Instant,
    pub total_deadline: Instant,
    /// Serialises terminal output so parallel binaries never interleave a line.
    pub print: Mutex<()>,
}

fn sanitize(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn log_stem(index: usize, bin: &TestBinary) -> String {
    let mut name = sanitize(&format!("{}-{}", bin.package, bin.target));
    name.truncate(80);
    format!("{index:03}-{name}")
}

fn tail_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// The last `max_bytes` of a file, cut to whole lines.
fn read_tail(path: &Path, max_bytes: u64) -> String {
    let Ok(mut file) = File::open(path) else {
        return String::new();
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(max_bytes);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return String::new();
    }
    let mut buf = Vec::new();
    let _ = file.take(max_bytes).read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf).into_owned();
    if start > 0 {
        text.split_once('\n')
            .map(|(_, rest)| rest.to_string())
            .unwrap_or(text)
    } else {
        text
    }
}

fn copy_to_terminal(path: &Path, to_stderr: bool) {
    let Ok(mut file) = File::open(path) else {
        return;
    };
    let _ = if to_stderr {
        std::io::copy(&mut file, &mut std::io::stderr().lock())
    } else {
        std::io::copy(&mut file, &mut std::io::stdout().lock())
    };
}

/// How a binary's end is classified. A binary that exited 0 but whose own summary reports failed
/// tests did not pass: a custom harness that returns 0 over a red summary is a false clean.
pub(crate) fn classify(
    timed_out: bool,
    code: Option<i32>,
    summary: Option<&libtest::LibtestSummary>,
) -> (Status, Option<String>) {
    if timed_out {
        return (Status::TimedOut, None);
    }
    if code != Some(0) {
        return (Status::Failed, None);
    }
    match summary {
        Some(s) if s.failed > 0 => (
            Status::Failed,
            Some(format!(
                "exited 0 but its summary reports {} failed test(s)",
                s.failed
            )),
        ),
        _ => (Status::Passed, None),
    }
}

/// `exit=0`, `exit=101`, `exit=timeout`, `exit=signal-9`, `exit=error` or `exit=not-run`.
fn exit_word(rec: &BinaryRecord) -> String {
    match rec.status {
        Status::TimedOut => "timeout".to_string(),
        Status::Error => "error".to_string(),
        Status::NotRun => "not-run".to_string(),
        _ => match (rec.exit, rec.signal) {
            (Some(code), _) => code.to_string(),
            (None, Some(sig)) => format!("signal-{sig}"),
            (None, None) => "unknown".to_string(),
        },
    }
}

/// The one-line summary printed for each binary:
/// `run-tests: fx::ui exit=0 passed=3 failed=0 ignored=1 12.3s`.
pub fn summary_line(rec: &BinaryRecord) -> String {
    let mut line = format!("run-tests: {} exit={}", rec.label(), exit_word(rec));
    if let Some(s) = &rec.summary {
        line.push_str(&format!(
            " passed={} failed={} ignored={}",
            s.passed, s.failed, s.ignored
        ));
    }
    if let Some(ms) = rec.duration_ms {
        line.push_str(&format!(" {:.1}s", ms as f64 / 1000.0));
    }
    line
}

fn run_one(ctx: &ExecCtx, index: usize, bin: &TestBinary) -> BinaryRecord {
    let settings = ctx.settings;
    let cwd = match &settings.cwd {
        CwdMode::Package if !bin.manifest_dir.as_os_str().is_empty() => bin.manifest_dir.clone(),
        CwdMode::Package | CwdMode::Workspace => ctx.root.to_path_buf(),
        CwdMode::Path(p) if p.is_absolute() => p.clone(),
        CwdMode::Path(p) => ctx.root.join(p),
    };
    let exe = if bin.executable.is_absolute() {
        bin.executable.clone()
    } else {
        ctx.root.join(&bin.executable)
    };
    let mut rec = BinaryRecord::pending(index, bin, ctx.test_args, &cwd);
    rec.binary = exe.display().to_string();
    let now = Instant::now();
    if now >= ctx.total_deadline {
        rec.error = Some(format!(
            "the total deadline ({}s) passed before it started",
            settings.total_timeout.as_secs()
        ));
        let _g = ctx.print.lock().unwrap();
        say!("{}", summary_line(&rec));
        return rec;
    }
    let remaining = ctx.total_deadline - now;
    let (timeout, kind) = if remaining < settings.binary_timeout {
        (remaining, "total")
    } else {
        (settings.binary_timeout, "binary")
    };
    rec.timeout_s = Some(timeout.as_secs_f64().ceil() as u64);
    rec.timeout_kind = Some(kind.to_string());
    if !exe.is_file() {
        rec.status = Status::Error;
        rec.error = Some(
            "the test executable is missing (was the broker's target directory cleaned since the compile?)"
                .to_string(),
        );
        let _g = ctx.print.lock().unwrap();
        say!("{}", summary_line(&rec));
        shout!(
            "run-tests: {}: {}",
            rec.label(),
            rec.error.as_deref().unwrap_or("")
        );
        return rec;
    }
    rec.sha256 = rightkit_fs::digest::sha256_file(&exe).ok();
    let stem = log_stem(index, bin);
    let stdout = ctx.logs.join(format!("{stem}.stdout.log"));
    let stderr = ctx.logs.join(format!("{stem}.stderr.log"));
    rec.stdout = Some(stdout.display().to_string());
    rec.stderr = Some(stderr.display().to_string());

    // The variables cargo gives a test process that tests read at run time, then the isolated temp
    // directory, then the caller's own: the caller wins.
    let mut env: Vec<(String, String)> = vec![("CARGO_PKG_NAME".into(), bin.package.clone())];
    if !bin.manifest_dir.as_os_str().is_empty() {
        env.push((
            "CARGO_MANIFEST_DIR".into(),
            bin.manifest_dir.display().to_string(),
        ));
    }
    let tmpdir = if settings.isolate_tmp {
        let dir = ctx.tmp_base.join(index.to_string());
        match std::fs::create_dir_all(&dir) {
            Ok(()) => {
                let text = dir.display().to_string();
                if cfg!(windows) {
                    env.push(("TEMP".into(), text.clone()));
                    env.push(("TMP".into(), text.clone()));
                } else {
                    env.push(("TMPDIR".into(), text.clone()));
                }
                rec.tmpdir = Some(text);
                Some(dir)
            }
            Err(e) => {
                rec.status = Status::Error;
                rec.error = Some(format!(
                    "cannot create the temp directory {}: {e}",
                    dir.display()
                ));
                let _g = ctx.print.lock().unwrap();
                say!("{}", summary_line(&rec));
                return rec;
            }
        }
    } else {
        None
    };
    env.extend(settings.env.iter().map(|(k, v)| (k.clone(), v.clone())));
    env.extend(ctx.snapshot_env.iter().cloned());
    let mut unset_env = settings.unset_env.clone();
    // A caller's marker grants no ownership to run-tests. Only this run's Armed value may supply it.
    unset_env.push(snapshot::MARKER_ENV.to_string());
    unset_env.push(SNAPSHOT_ID_ENV.to_string());

    {
        let _g = ctx.print.lock().unwrap();
        say!("     Running {} ({})", bin.label(), exe.display());
    }
    rec.started_after_ms = Some(ctx.phase_start.elapsed().as_millis() as u64);
    let spec = ProcSpec {
        program: exe,
        args: ctx.test_args.to_vec(),
        cwd,
        env,
        unset_env,
        stdout: stdout.clone(),
        stderr: stderr.clone(),
        timeout,
        label: bin.label(),
    };
    match run_to_files(&spec) {
        Err(e) => {
            rec.status = Status::Error;
            rec.error = Some(e.0);
        }
        Ok(o) => {
            rec.exit = o.code;
            rec.signal = o.signal;
            rec.timed_out = o.timed_out;
            rec.duration_ms = Some(o.elapsed.as_millis() as u64);
            rec.survivors = o
                .survivors
                .iter()
                .map(|s| SurvivorRecord {
                    pid: s.pid,
                    name: s.name.clone(),
                })
                .collect();
            if let Ok(file) = File::open(&stdout) {
                if let Ok(parsed) = libtest::parse_stream(BufReader::new(file)) {
                    rec.summary = parsed.summary;
                    rec.failed_tests = parsed.failed_tests;
                }
            }
            let (status, note) = classify(o.timed_out, o.code, rec.summary.as_ref());
            rec.status = status;
            rec.error = note;
        }
    }
    rec.stdout_bytes = std::fs::metadata(&stdout).ok().map(|m| m.len());
    rec.stderr_bytes = std::fs::metadata(&stderr).ok().map(|m| m.len());
    if let Some(dir) = tmpdir {
        let _ = std::fs::remove_dir_all(dir);
    }
    report_binary(ctx, &rec, &stdout, &stderr);
    rec
}

/// Print the binary's summary line, and for a binary that did not pass the failed tests and the end of
/// its output. `show_output` prints everything.
fn report_binary(ctx: &ExecCtx, rec: &BinaryRecord, stdout: &Path, stderr: &Path) {
    let _g = ctx.print.lock().unwrap();
    say!("{}", summary_line(rec));
    if ctx.settings.show_output {
        copy_to_terminal(stdout, false);
        copy_to_terminal(stderr, true);
    }
    if rec.passed() {
        for s in &rec.survivors {
            shout!(
                "run-tests: {}: left pid {} running ({}); it was killed",
                rec.label(),
                s.pid,
                s.name
            );
        }
        return;
    }
    if let Some(note) = &rec.error {
        shout!("run-tests: {}: {note}", rec.label());
    }
    for name in rec.failed_tests.iter().take(20) {
        shout!("run-tests: {}: FAILED {name}", rec.label());
    }
    if !ctx.settings.show_output {
        for (what, path) in [("stdout", stdout), ("stderr", stderr)] {
            let tail = tail_lines(&read_tail(path, FAILURE_TAIL_BYTES), FAILURE_TAIL_LINES);
            if !tail.trim().is_empty() {
                shout!(
                    "--- {} {what} (last lines; full log: {}) ---\n{tail}",
                    rec.label(),
                    path.display()
                );
            }
        }
    }
}

/// Run every binary, `settings.parallel` at a time, and return one record per binary in listing order.
pub(crate) fn execute(ctx: &ExecCtx, bins: &[TestBinary]) -> Vec<BinaryRecord> {
    let n = bins.len();
    let workers = ctx.settings.parallel.clamp(1, n.max(1));
    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<Option<BinaryRecord>>> = Mutex::new((0..n).map(|_| None).collect());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::SeqCst);
                if i >= n {
                    break;
                }
                let rec = run_one(ctx, i, &bins[i]);
                results.lock().unwrap()[i] = Some(rec);
            });
        }
    });
    results
        .into_inner()
        .unwrap()
        .into_iter()
        .enumerate()
        .map(|(i, r)| {
            r.unwrap_or_else(|| {
                let mut rec = BinaryRecord::pending(i, &bins[i], ctx.test_args, ctx.root);
                rec.error = Some("a worker stopped before it ran this binary".to_string());
                rec
            })
        })
        .collect()
}

// ------------------------------------------------------------------------------ the run

struct Driven {
    compile: CompileRecord,
    binaries: Vec<BinaryRecord>,
    verdict: Verdict,
    snapshot: Option<SnapshotRecord>,
}

fn display_command(argv: &[String]) -> String {
    argv.iter()
        .map(|a| {
            if a.contains(' ') {
                format!("{a:?}")
            } else {
                a.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The compile: spawn the plan, listing to `listing.jsonl`, stderr to `compile.stderr.log`. `Ok(true)`
/// when the compile exited 0 in time.
fn compile(
    plan: &CompilePlan,
    opts: &Options,
    root: &Path,
    run_dir: &Path,
    d: &mut Driven,
) -> Result<bool> {
    let stderr_path = run_dir.join(COMPILE_STDERR_FILE);
    let spec = ProcSpec {
        program: plan.program.clone(),
        args: plan.args.clone(),
        cwd: root.to_path_buf(),
        env: vec![],
        unset_env: vec![],
        stdout: run_dir.join(LISTING_FILE),
        stderr: stderr_path.clone(),
        timeout: opts.settings.compile_timeout,
        label: "compile".to_string(),
    };
    d.compile.managed = plan.managed;
    d.compile.program = Some(plan.program.display().to_string());
    d.compile.argv = plan.argv();
    d.compile.note = plan.note.clone();
    say!(
        "run-tests: compiling ({}): {}",
        if plan.managed {
            "broker"
        } else {
            "plain cargo"
        },
        display_command(&plan.argv())
    );
    if let Some(note) = &plan.note {
        shout!("run-tests: note: {note}");
    }
    let outcome = run_to_files(&spec)?;
    d.compile.exit = outcome.code;
    d.compile.timed_out = outcome.timed_out;
    d.compile.duration_ms = Some(outcome.elapsed.as_millis() as u64);
    if plan.managed {
        let head = read_head(&stderr_path, 256 * 1024);
        d.compile.request_id = parse_request_id(&head).ok();
    }
    if !outcome.success() {
        let tail = tail_lines(
            &read_tail(&stderr_path, FAILURE_TAIL_BYTES * 4),
            FAILURE_TAIL_LINES * 2,
        );
        if !tail.trim().is_empty() {
            shout!(
                "--- compile stderr (last lines; full log: {}) ---\n{tail}",
                stderr_path.display()
            );
        }
    } else if opts.settings.show_output {
        copy_to_terminal(&stderr_path, true);
    }
    Ok(outcome.success())
}

fn read_head(path: &Path, max_bytes: u64) -> String {
    let Ok(file) = File::open(path) else {
        return String::new();
    };
    let mut buf = Vec::new();
    let _ = file.take(max_bytes).read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

fn drive(
    opts: &Options,
    root: &Path,
    run_dir: &Path,
    plan: Option<&CompilePlan>,
    d: &mut Driven,
    snapshot_config: Option<&SnapshotConfig>,
    armed: &mut Option<Armed>,
) -> Result<()> {
    let listing_path = run_dir.join(LISTING_FILE);
    let from_listing = matches!(opts.source, Source::Listing(_));
    match (&opts.source, plan) {
        (Source::Compile { .. }, Some(plan)) => {
            if !compile(plan, opts, root, run_dir, d)? {
                let how = if d.compile.timed_out {
                    format!(
                        "the compile timed out after {}s",
                        opts.settings.compile_timeout.as_secs()
                    )
                } else {
                    format!(
                        "the compile failed (exit {})",
                        d.compile.exit.map_or("none".to_string(), |c| c.to_string())
                    )
                };
                d.verdict = Verdict::fail(EXIT_COMPILE, how);
                d.compile.listing = Some(listing_path.display().to_string());
                return Ok(());
            }
        }
        (Source::Listing(source), _) => {
            match source {
                ListingSource::File(path) => {
                    std::fs::copy(path, &listing_path).map_err(|e| {
                        Error(format!("cannot read the listing {}: {e}", path.display()))
                    })?;
                }
                ListingSource::Stdin => {
                    let mut out = File::create(&listing_path)?;
                    std::io::copy(&mut std::io::stdin().lock(), &mut out)
                        .map_err(|e| Error(format!("cannot read the listing from stdin: {e}")))?;
                }
            }
            d.compile.argv = vec!["--from-cargo-json".to_string()];
        }
        (Source::Compile { .. }, None) => return err("run-tests: internal: no compile plan"),
    }
    d.compile.listing = Some(listing_path.display().to_string());
    d.compile.listing_sha256 = rightkit_fs::digest::sha256_file(&listing_path).ok();
    let listing = parse_listing(BufReader::new(File::open(&listing_path)?))?;
    d.compile.build_finished = listing.build_finished;
    d.compile.test_binaries = listing.binaries.len();
    match listing.build_finished {
        Some(true) => {}
        Some(false) => {
            d.verdict = Verdict::fail(
                EXIT_COMPILE,
                "cargo's build-finished record says the build failed",
            );
            return Ok(());
        }
        None if from_listing => {
            d.verdict = Verdict::fail(
                EXIT_SETUP,
                "the listing has no build-finished record: it is not a complete compile (cut short, or filtered)",
            );
            return Ok(());
        }
        None => {
            d.verdict = Verdict::fail(
                EXIT_COMPILE,
                "the compile exited 0 without a build-finished record in its listing",
            );
            return Ok(());
        }
    }
    if listing.binaries.is_empty() {
        d.verdict = Verdict::fail(
            EXIT_SETUP,
            format!(
                "the compile listed no test executable ({} artifact record(s), none of the test profile with an executable)",
                listing.artifacts
            ),
        );
        return Ok(());
    }

    let logs = run_dir.join(LOGS_DIR);
    std::fs::create_dir_all(&logs)?;
    let token = {
        let mut b = [0u8; 4];
        getrandom::fill(&mut b).map_err(|e| Error(format!("random source unavailable: {e}")))?;
        rightkit_fs::digest::hex(&b)
    };
    let mut snapshot_env = Vec::new();
    if let Some(cfg) = snapshot_config {
        let owner = opts
            .credential_owner
            .as_deref()
            .map(OwnerConfig::for_executable)
            .transpose()?;
        let managed_root = retention::managed_root_of_run(run_dir)
            .ok_or_else(|| Error("run-tests: cannot resolve managed snapshot root".to_string()))?;
        *armed = Some(snapshot::arm_with_owner(
            &opts.app,
            cfg,
            &managed_root,
            owner,
        )?);
        let owned = armed
            .as_ref()
            .ok_or_else(|| Error("run-tests: snapshot was not armed".to_string()))?;
        d.snapshot = Some(SnapshotRecord {
            snapshot_id: owned.snapshot_id().to_string(),
            marker: owned.marker_path().display().to_string(),
            manifest_sha256: None,
            credentials_sha256: None,
            roots_restored: 0,
            credentials_restored: 0,
            android_restored: false,
            restore_verified: false,
            error: None,
        });
        let marker = owned.marker_path().to_str().ok_or_else(|| {
            Error("run-tests: snapshot marker path is not valid UTF-8".to_string())
        })?;
        snapshot_env.push((snapshot::MARKER_ENV.to_string(), marker.to_string()));
        snapshot_env.push((SNAPSHOT_ID_ENV.to_string(), owned.snapshot_id().to_string()));
    }
    let s = &opts.settings;
    let phase_start = Instant::now();
    let ctx = ExecCtx {
        root,
        logs: &logs,
        settings: s,
        test_args: &opts.test_args,
        snapshot_env,
        tmp_base: std::env::temp_dir().join(format!("{TMP_ROOT_PREFIX}{token}")),
        phase_start,
        total_deadline: phase_start + s.total_timeout,
        print: Mutex::new(()),
    };
    say!(
        "run-tests: {} test binar{} (parallel {}, {}s per binary, {}s total)",
        listing.binaries.len(),
        if listing.binaries.len() == 1 {
            "y"
        } else {
            "ies"
        },
        s.parallel.min(listing.binaries.len()).max(1),
        s.binary_timeout.as_secs(),
        s.total_timeout.as_secs()
    );
    d.binaries = execute(&ctx, &listing.binaries);
    if s.isolate_tmp {
        let _ = std::fs::remove_dir(&ctx.tmp_base);
    }
    d.verdict = judge(
        &d.binaries,
        Rules {
            deny_ignored: s.deny_ignored,
            allow_empty: s.allow_empty,
        },
    );
    Ok(())
}

/// Run the command. An `Err` means nothing was started (a bad argument, an unavailable broker, a run
/// directory that could not be made); every other outcome, a failed compile included, is an
/// [`Outcome`] with a receipt on disk and `exit_code` to exit with.
pub fn run(opts: &Options) -> Result<Outcome> {
    let root = canonical_plain(&opts.root).map_err(|e| {
        Error(format!(
            "run-tests: cannot resolve the app root {}: {e}",
            opts.root.display()
        ))
    })?;
    if !root.is_dir() {
        return err(format!("run-tests: {} is not a directory", root.display()));
    }
    let storage_app = format!("{}{STORAGE_SUFFIX}", opts.app);
    storage::safe_key(&storage_app, "app")?;
    let s = &opts.settings;
    if s.env.contains_key(snapshot::MARKER_ENV) || s.env.contains_key(SNAPSHOT_ID_ENV) {
        return err("run-tests: snapshot environment is runner-owned; declare [snapshot] instead");
    }
    let snapshot_config = opts
        .config_path
        .as_deref()
        .map(QaConfig::load)
        .transpose()?
        .and_then(|cfg| cfg.snapshot);
    if let Some(owner) = &opts.credential_owner {
        if !owner.is_absolute() {
            return err("--credential-owner requires an absolute installed executable path");
        }
        if !snapshot_config
            .as_ref()
            .is_some_and(|cfg| !cfg.credentials.is_empty())
        {
            return err("--credential-owner requires [snapshot] with credential sets");
        }
    }
    // The compile is planned before anything is created: a host that must use the broker and has none
    // fails here, with no run directory left behind.
    let plan = match &opts.source {
        Source::Compile {
            cargo_args,
            build_with,
        } => {
            let path_var = std::env::var_os("PATH").unwrap_or_default();
            let cargo = std::env::var("CARGO").ok().filter(|c| !c.trim().is_empty());
            Some(plan_compile(
                cargo_args,
                *build_with,
                s.require_broker,
                &path_var,
                cfg!(windows),
                cargo.as_deref(),
            )?)
        }
        Source::Listing(_) => None,
    };
    let lease = s.compile_timeout + s.total_timeout + Duration::from_secs(600);
    let run = storage::create(
        opts.managed_root.as_deref(),
        &storage_app,
        opts.run_id.as_deref(),
        lease,
    )?;
    let started = Instant::now();
    let started_at = now_iso();
    say!(
        "run-tests: run {} ({})",
        run.marker.run_id,
        run.root.display()
    );

    let source_word = match (&opts.source, &plan) {
        (Source::Listing(_), _) => "listing",
        (_, Some(p)) if p.managed => "broker",
        _ => "cargo",
    };
    let mut driven = Driven {
        compile: CompileRecord::empty(source_word),
        binaries: vec![],
        verdict: Verdict::pass(),
        snapshot: None,
    };
    let mut armed = None;
    if let Err(e) = drive(
        opts,
        &root,
        &run.root,
        plan.as_ref(),
        &mut driven,
        snapshot_config.as_ref(),
        &mut armed,
    ) {
        driven.verdict = Verdict::fail(EXIT_SETUP, e.0);
    }
    if let Some(owned) = armed {
        match owned.restore() {
            Ok(report) if !report.discarded => {
                if let Some(record) = &mut driven.snapshot {
                    record.manifest_sha256 = Some(report.manifest_sha256);
                    record.credentials_sha256 = report.credentials_sha256;
                    record.roots_restored = report.roots_restored;
                    record.credentials_restored = report.credentials_restored;
                    record.android_restored = report.android_restored;
                    record.restore_verified = true;
                }
            }
            result => {
                let reason = match result {
                    Err(e) => format!("snapshot restore FAILED: {e}; restore marker retained"),
                    Ok(_) => "snapshot restore did not restore live data".to_string(),
                };
                if let Some(record) = &mut driven.snapshot {
                    record.error = Some(reason.clone());
                }
                driven.verdict.passed = false;
                driven.verdict.exit_code = EXIT_FAILED;
                driven.verdict.reasons.push(reason);
            }
        }
    }

    let receipt = Receipt {
        schema: RECEIPT_SCHEMA.to_string(),
        run_id: run.marker.run_id.clone(),
        app: opts.app.clone(),
        started_at,
        finished_at: now_iso(),
        duration_ms: started.elapsed().as_millis() as u64,
        root: root.display().to_string(),
        host: HostInfo::current(),
        compile: driven.compile,
        settings: s.record(&opts.test_args, opts.config_path.as_deref()),
        snapshot: driven.snapshot,
        totals: Totals::of(&driven.binaries),
        binaries: driven.binaries,
        verdict: driven.verdict,
    };
    let receipt_path = receipt::write(&run.root, &receipt)?;
    if let Some(copy) = &opts.receipt_copy {
        if let Some(parent) = copy.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(&receipt_path, copy).map_err(|e| {
            Error(format!(
                "cannot copy the receipt to {}: {e}",
                copy.display()
            ))
        })?;
    }
    // The run is closed with its outcome, then the ordinary retention applies: every failed run is kept,
    // the newest passing run is kept, older passes go.
    let outcome = if receipt.verdict.passed {
        RunOutcome::Passed
    } else {
        RunOutcome::Failed
    };
    if let Err(e) = storage::set_run_outcome(&run.root, outcome)
        .and_then(|()| storage::finish(&run).map(|_| ()))
    {
        shout!("run-tests: cannot close the run: {e}");
    }
    if let Some(managed) = retention::managed_root_of_run(&run.root) {
        let _ = retention::prune_runs_after_job(&managed, &storage_app);
    }
    print_verdict(&receipt, &receipt_path);
    Ok(Outcome {
        exit_code: receipt.verdict.exit_code,
        receipt_path,
        run_dir: run.root,
        receipt,
    })
}

fn print_verdict(receipt: &Receipt, path: &Path) {
    let t = &receipt.totals;
    if t.binaries > 0 {
        say!(
            "run-tests: {} test binar{}: {} passed, {} failed, {} timed out, {} could not run, {} not run (tests: {} passed, {} failed, {} ignored)",
            t.binaries,
            if t.binaries == 1 { "y" } else { "ies" },
            t.passed,
            t.failed,
            t.timed_out,
            t.errors,
            t.not_run,
            t.tests.passed,
            t.tests.failed,
            t.tests.ignored
        );
    }
    if receipt.verdict.passed {
        say!("run-tests: passed");
    } else {
        for reason in &receipt.verdict.reasons {
            shout!("run-tests: FAILED: {reason}");
        }
        shout!("run-tests: exit {}", receipt.verdict.exit_code);
    }
    say!("run-tests: receipt {}", path.display());
}

#[cfg(test)]
mod tests {
    #![cfg(any(target_os = "macos", windows))]
    // Tests of the compile plan (every platform) and of the whole run against fake test binaries (Unix: the
    // "binaries" are symlinks to `/bin/sh`, told what to do by the libtest arguments and by the
    // `CARGO_PKG_NAME` the runner sets, so no file is written and then executed).
    use super::*;
    use std::ffi::OsString;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "rkqa-rt-{name}-{}-{}",
            std::process::id(),
            crate::util::new_id()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn argv(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_string).collect()
    }

    // ------------------------------------------------------------------------------ plan_compile

    fn path_with_broker() -> (PathBuf, OsString) {
        let dir = temp("broker");
        std::fs::write(dir.join("rustright"), b"#!/bin/sh\n").unwrap();
        let path = std::env::join_paths([dir.clone()]).unwrap();
        (dir, path)
    }

    #[test]
    fn a_host_with_the_broker_compiles_through_it() {
        let (dir, path) = path_with_broker();
        let plan = plan_compile(
            &argv("-p fx --test ui"),
            BuildWith::Auto,
            false,
            &path,
            false,
            None,
        )
        .unwrap();
        assert!(plan.managed);
        assert_eq!(plan.program, dir.join("rustright"));
        assert_eq!(
            plan.args,
            argv("cargo test -p fx --test ui --no-run --message-format=json")
        );
        assert!(plan.note.is_none());
        // Forcing the broker works the same; plain cargo is still allowed by name when not required.
        assert!(
            plan_compile(&[], BuildWith::Rustright, true, &path, false, None)
                .unwrap()
                .managed
        );
        let cargo =
            plan_compile(&[], BuildWith::Cargo, false, &path, false, Some("/x/cargo")).unwrap();
        assert!(!cargo.managed);
        assert_eq!(cargo.program, PathBuf::from("/x/cargo"));
        assert_eq!(cargo.args, argv("test --no-run --message-format=json"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_host_without_the_broker_falls_back_to_plain_cargo_and_says_why() {
        let empty = temp("nobroker");
        let path = std::env::join_paths([empty.clone()]).unwrap();
        let plan =
            plan_compile(&argv("-p fx"), BuildWith::Auto, false, &path, false, None).unwrap();
        assert!(!plan.managed);
        assert_eq!(plan.program, PathBuf::from("cargo"));
        assert!(plan
            .note
            .as_deref()
            .unwrap()
            .contains("does not resolve on PATH"));
        assert_eq!(plan.args, argv("test -p fx --no-run --message-format=json"));
        let _ = std::fs::remove_dir_all(empty);
    }

    #[test]
    fn require_broker_leaves_no_fallback_to_plain_cargo() {
        let empty = temp("required");
        let path = std::env::join_paths([empty.clone()]).unwrap();
        let e = plan_compile(&[], BuildWith::Auto, true, &path, false, None).unwrap_err();
        assert!(e.0.contains("require_broker"), "{e}");
        let e = plan_compile(&[], BuildWith::Cargo, true, &path, false, None).unwrap_err();
        assert!(e.0.contains("plain cargo is refused"), "{e}");
        assert!(plan_compile(&[], BuildWith::Rustright, false, &path, false, None).is_err());
        let _ = std::fs::remove_dir_all(empty);
    }

    #[test]
    fn the_compile_command_passes_the_journeys_build_validator() {
        let (dir, path) = path_with_broker();
        for bad in [
            "--target-dir /t",
            "--target-dir=/t",
            "--out-dir /o",
            "--artifact-dir=/o",
            "--message-format short",
            "--message-format=human",
        ] {
            let e =
                plan_compile(&argv(bad), BuildWith::Auto, false, &path, false, None).unwrap_err();
            assert!(e.0.contains("run-tests:"), "{bad}: {e}");
        }
        // A caller's own --no-run is not doubled, and a JSON format they name is kept as theirs.
        let p = plan_compile(
            &argv("--no-run --message-format=json-render-diagnostics -p fx"),
            BuildWith::Auto,
            false,
            &path,
            false,
            None,
        )
        .unwrap();
        assert_eq!(p.args.iter().filter(|a| *a == "--no-run").count(), 1);
        assert_eq!(
            p.args
                .iter()
                .filter(|a| a.starts_with("--message-format"))
                .count(),
            1
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    // ------------------------------------------------------------------------------ pure helpers

    #[test]
    fn classify_marks_a_zero_exit_over_a_red_summary_as_failed() {
        use libtest::LibtestSummary;
        let green = LibtestSummary {
            results: 1,
            ok: true,
            passed: 2,
            ..Default::default()
        };
        let red = LibtestSummary {
            results: 1,
            ok: false,
            failed: 1,
            ..Default::default()
        };
        assert_eq!(classify(false, Some(0), Some(&green)).0, Status::Passed);
        assert_eq!(classify(false, Some(0), None).0, Status::Passed);
        let (status, note) = classify(false, Some(0), Some(&red));
        assert_eq!(status, Status::Failed);
        assert!(note
            .unwrap()
            .contains("exited 0 but its summary reports 1 failed"));
        assert_eq!(classify(false, Some(101), Some(&green)).0, Status::Failed);
        assert_eq!(classify(false, None, None).0, Status::Failed);
        assert_eq!(classify(true, None, Some(&green)).0, Status::TimedOut);
    }

    #[test]
    fn summary_lines_name_the_binary_its_exit_its_counts_and_its_time() {
        let bin = TestBinary {
            package: "fx".into(),
            target: "ui".into(),
            kind: vec!["test".into()],
            executable: PathBuf::from("/t/ui"),
            manifest_dir: PathBuf::from("/w/fx"),
        };
        let mut rec = BinaryRecord::pending(0, &bin, &[], Path::new("/w/fx"));
        rec.status = Status::Passed;
        rec.exit = Some(0);
        rec.duration_ms = Some(12_340);
        rec.summary = Some(libtest::LibtestSummary {
            results: 1,
            ok: true,
            passed: 3,
            failed: 0,
            ignored: 1,
            measured: 0,
            filtered_out: 0,
        });
        assert_eq!(
            summary_line(&rec),
            "run-tests: fx::ui exit=0 passed=3 failed=0 ignored=1 12.3s"
        );
        rec.status = Status::TimedOut;
        rec.exit = None;
        rec.summary = None;
        rec.duration_ms = Some(2_000);
        assert_eq!(summary_line(&rec), "run-tests: fx::ui exit=timeout 2.0s");
        rec.status = Status::Failed;
        rec.signal = Some(9);
        assert_eq!(summary_line(&rec), "run-tests: fx::ui exit=signal-9 2.0s");
        rec.status = Status::NotRun;
        rec.duration_ms = None;
        assert_eq!(summary_line(&rec), "run-tests: fx::ui exit=not-run");
    }

    #[test]
    fn log_names_are_indexed_and_safe() {
        let bin = TestBinary {
            package: "my pkg".into(),
            target: "a/b:c".into(),
            kind: vec![],
            executable: PathBuf::new(),
            manifest_dir: PathBuf::new(),
        };
        assert_eq!(log_stem(7, &bin), "007-my_pkg-a_b_c");
    }

    // ------------------------------------------------------------------------------ whole runs (Unix)

    #[cfg(unix)]
    mod runs {
        use super::*;
        use std::os::unix::fs::symlink;

        struct Fx {
            dir: PathBuf,
            root: PathBuf,
            managed: PathBuf,
            bins: PathBuf,
        }

        impl Fx {
            fn new(name: &str) -> Self {
                let dir = temp(name);
                let root = dir.join("app");
                let managed = dir.join("managed");
                let bins = dir.join("bins");
                for d in [&root, &managed, &bins] {
                    std::fs::create_dir_all(d).unwrap();
                }
                Fx {
                    dir,
                    root,
                    managed,
                    bins,
                }
            }

            /// A listing naming one test binary per package, each a distinct symlink to `/bin/sh`, its
            /// package directory `<root>/crates/<package>`.
            fn listing(&self, packages: &[&str]) -> PathBuf {
                let mut text = String::new();
                for p in packages {
                    let exe = self.bins.join(format!("{p}-test"));
                    let _ = std::fs::remove_file(&exe);
                    symlink("/bin/sh", &exe).unwrap();
                    let pkg_dir = self.root.join("crates").join(p);
                    std::fs::create_dir_all(&pkg_dir).unwrap();
                    text.push_str(&format!(
                    "{{\"reason\":\"compiler-artifact\",\"package_id\":\"path+file://{dir}#{p}@0.1.0\",\"manifest_path\":\"{dir}/Cargo.toml\",\"target\":{{\"kind\":[\"test\"],\"name\":\"t\"}},\"profile\":{{\"test\":true}},\"executable\":\"{exe}\"}}\n",
                    dir = pkg_dir.display(),
                    exe = exe.display()
                ));
                }
                text.push_str("{\"reason\":\"build-finished\",\"success\":true}\n");
                let path = self.dir.join("listing.jsonl");
                std::fs::write(&path, text).unwrap();
                path
            }

            fn options(&self, listing: &Path, script: &str) -> Options {
                Options {
                    root: self.root.clone(),
                    app: "fx".into(),
                    managed_root: Some(self.managed.clone()),
                    run_id: None,
                    source: Source::Listing(ListingSource::File(listing.to_path_buf())),
                    test_args: vec!["-c".into(), script.into(), "name".into()],
                    settings: Settings::default(),
                    receipt_copy: None,
                    config_path: None,
                    credential_owner: None,
                }
            }
        }

        const OK_LINE: &str = "test result: ok. 2 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s";

        #[test]
        fn a_passing_run_writes_the_receipt_the_logs_and_a_passed_marker() {
            let fx = Fx::new("pass");
            let listing = fx.listing(&["alpha", "beta"]);
            let o = run(&fx.options(
                &listing,
                &format!("echo 'running 3 tests'; echo '{OK_LINE}'"),
            ))
            .unwrap();
            assert_eq!(o.exit_code, 0, "{:?}", o.receipt.verdict);
            assert!(o.receipt.verdict.passed && o.receipt.verdict.reasons.is_empty());
            assert_eq!(o.receipt.schema, RECEIPT_SCHEMA);
            assert_eq!(o.receipt.app, "fx");
            assert_eq!(o.receipt.compile.source, "listing");
            // Default settings, pinned as literals: the receipt of a run that names none records 2 binaries
            // at a time and the documented deadlines.
            let recorded = &o.receipt.settings;
            assert_eq!(recorded.parallel, 2);
            assert_eq!(recorded.binary_timeout_s, 1800);
            assert_eq!(recorded.total_timeout_s, 7200);
            assert_eq!(recorded.compile_timeout_s, 2700);
            assert_eq!(o.receipt.compile.test_binaries, 2);
            assert_eq!(o.receipt.compile.build_finished, Some(true));
            assert!(o.receipt.compile.listing_sha256.is_some());
            assert_eq!(o.receipt.binaries.len(), 2);
            for b in &o.receipt.binaries {
                assert_eq!(b.status, Status::Passed);
                assert_eq!(b.exit, Some(0));
                assert!(b.sha256.as_deref().is_some_and(|h| h.len() == 64));
                let s = b.summary.as_ref().unwrap();
                assert_eq!((s.passed, s.failed, s.ignored), (2, 0, 1));
                assert!(Path::new(b.stdout.as_ref().unwrap()).is_file());
                assert!(Path::new(b.stderr.as_ref().unwrap()).is_file());
                assert_eq!(
                    b.stdout_bytes.unwrap() as usize,
                    std::fs::read(b.stdout.as_ref().unwrap()).unwrap().len()
                );
            }
            assert_eq!(o.receipt.totals.tests.passed, 4);
            assert_eq!(o.receipt.totals.tests.ignored, 2);
            // The receipt on disk is the receipt returned, in the run storage under <app>-run-tests. The run
            // storage resolves its root before it creates anything (`storage::trusted_root`), so the run
            // directory is under the resolved path: on macOS the temp dir is `/var/folders/...`, a symlink
            // into `/private/var/folders/...`, and only the resolved form is what the receipt names.
            let on_disk: Receipt =
                serde_json::from_slice(&std::fs::read(&o.receipt_path).unwrap()).unwrap();
            assert_eq!(on_disk, o.receipt);
            assert_eq!(
                o.run_dir.parent().unwrap(),
                std::fs::canonicalize(&fx.managed)
                    .unwrap()
                    .join("runs")
                    .join("fx-run-tests")
            );
            assert!(o.run_dir.join(LISTING_FILE).is_file());
            let marker: serde_json::Value = serde_json::from_slice(
                &std::fs::read(o.run_dir.join(".rightkit-run.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(marker["outcome"], "passed");
            assert_eq!(marker["app"], "fx-run-tests");
            assert!(marker["completedAt"].is_number());
            let _ = std::fs::remove_dir_all(&fx.dir);
        }

        #[test]
        fn a_failing_binary_fails_the_run_and_names_its_failed_tests() {
            let fx = Fx::new("fail");
            let listing = fx.listing(&["good", "bad"]);
            let script = format!(
            "if [ \"$CARGO_PKG_NAME\" = bad ]; then echo 'test t::broken ... FAILED'; echo 'test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'; exit 101; fi; echo '{OK_LINE}'"
        );
            let o = run(&fx.options(&listing, &script)).unwrap();
            assert_eq!(o.exit_code, 1);
            assert_eq!(o.receipt.verdict.reasons, ["bad::t failed (exit 101)"]);
            let bad = o
                .receipt
                .binaries
                .iter()
                .find(|b| b.package == "bad")
                .unwrap();
            assert_eq!(bad.status, Status::Failed);
            assert_eq!(bad.exit, Some(101));
            assert_eq!(bad.failed_tests, ["t::broken"]);
            let good = o
                .receipt
                .binaries
                .iter()
                .find(|b| b.package == "good")
                .unwrap();
            assert_eq!(
                good.status,
                Status::Passed,
                "one failure does not stop the others"
            );
            assert_eq!(o.receipt.totals.failed, 1);
            let marker: serde_json::Value = serde_json::from_slice(
                &std::fs::read(o.run_dir.join(".rightkit-run.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(marker["outcome"], "failed");
            let _ = std::fs::remove_dir_all(&fx.dir);
        }

        #[test]
        fn a_binary_over_its_deadline_is_killed_and_the_run_fails_in_time() {
            let fx = Fx::new("timeout");
            let listing = fx.listing(&["slow", "quick"]);
            let script =
                format!("if [ \"$CARGO_PKG_NAME\" = slow ]; then sleep 60; fi; echo '{OK_LINE}'");
            let mut opts = fx.options(&listing, &script);
            opts.settings.binary_timeout = Duration::from_secs(1);
            let started = Instant::now();
            let o = run(&opts).unwrap();
            assert!(
                started.elapsed() < Duration::from_secs(40),
                "{:?}",
                started.elapsed()
            );
            assert_eq!(o.exit_code, 1);
            let slow = o
                .receipt
                .binaries
                .iter()
                .find(|b| b.package == "slow")
                .unwrap();
            assert_eq!(slow.status, Status::TimedOut);
            assert!(slow.timed_out);
            assert_eq!(slow.exit, None);
            assert_eq!(slow.timeout_s, Some(1));
            assert_eq!(slow.timeout_kind.as_deref(), Some("binary"));
            assert!(o.receipt.verdict.reasons[0].contains("timed out after 1s (binary deadline)"));
            let quick = o
                .receipt
                .binaries
                .iter()
                .find(|b| b.package == "quick")
                .unwrap();
            assert_eq!(quick.status, Status::Passed);
            let _ = std::fs::remove_dir_all(&fx.dir);
        }

        #[test]
        fn the_total_deadline_cuts_the_running_binary_and_leaves_the_rest_not_run() {
            let fx = Fx::new("total");
            let listing = fx.listing(&["a", "b", "c"]);
            let mut opts = fx.options(&listing, "sleep 60");
            opts.settings.parallel = 1;
            opts.settings.total_timeout = Duration::from_secs(1);
            let o = run(&opts).unwrap();
            assert_eq!(o.exit_code, 1);
            let statuses: Vec<Status> = o.receipt.binaries.iter().map(|b| b.status).collect();
            assert_eq!(statuses, [Status::TimedOut, Status::NotRun, Status::NotRun]);
            assert_eq!(o.receipt.binaries[0].timeout_kind.as_deref(), Some("total"));
            assert!(o.receipt.binaries[1]
                .error
                .as_deref()
                .unwrap()
                .contains("total deadline"));
            assert_eq!(o.receipt.totals.not_run, 2);
            let _ = std::fs::remove_dir_all(&fx.dir);
        }

        #[test]
        fn two_binaries_run_at_the_same_time_with_parallel_two() {
            let fx = Fx::new("parallel");
            let listing = fx.listing(&["a", "b"]);
            // Each binary announces itself, then waits (up to 10 s) until the other has too. Run one after the
            // other, the first would wait out the loop and exit 7.
            let sync = fx.dir.join("sync");
            std::fs::create_dir_all(&sync).unwrap();
            let script = format!(
            "touch '{d}'/$CARGO_PKG_NAME.up; n=0; while [ ! -e '{d}'/a.up ] || [ ! -e '{d}'/b.up ]; do n=$((n+1)); [ $n -gt 200 ] && exit 7; sleep 0.05; done; echo '{OK_LINE}'",
            d = sync.display()
        );
            let mut opts = fx.options(&listing, &script);
            opts.settings.parallel = 2;
            let o = run(&opts).unwrap();
            assert_eq!(o.exit_code, 0, "{:?}", o.receipt.verdict);
            let starts: Vec<u64> = o
                .receipt
                .binaries
                .iter()
                .map(|b| b.started_after_ms.unwrap())
                .collect();
            assert!(
                starts.iter().all(|s| *s < 5_000),
                "both started together: {starts:?}"
            );
            let _ = std::fs::remove_dir_all(&fx.dir);
        }

        #[test]
        fn parallel_one_runs_the_binaries_in_listing_order_one_at_a_time() {
            let fx = Fx::new("serial");
            let listing = fx.listing(&["a", "b", "c"]);
            let order = fx.dir.join("order.txt");
            let script = format!(
                "echo $CARGO_PKG_NAME >> '{o}'; sleep 0.2; echo '{OK_LINE}'",
                o = order.display()
            );
            let mut opts = fx.options(&listing, &script);
            opts.settings.parallel = 1;
            let o = run(&opts).unwrap();
            assert_eq!(o.exit_code, 0);
            assert_eq!(std::fs::read_to_string(&order).unwrap(), "a\nb\nc\n");
            let _ = std::fs::remove_dir_all(&fx.dir);
        }

        #[test]
        fn a_descendant_a_binary_leaves_running_is_recorded_in_the_receipt_and_killed() {
            let fx = Fx::new("survivor");
            let listing = fx.listing(&["a"]);
            let marker = fx.dir.join("grandchild-lived");
            // The binary starts a background grandchild that would touch the marker after 2 s, then exits 0
            // over a green summary while the grandchild still sleeps.
            let script = format!(
                "(sleep 2; touch '{m}') >/dev/null 2>&1 & echo '{OK_LINE}'",
                m = marker.display()
            );
            let o = run(&fx.options(&listing, &script)).unwrap();
            let b = &o.receipt.binaries[0];
            assert_eq!(b.status, Status::Passed, "{:?}", o.receipt.verdict);
            assert_eq!(b.exit, Some(0));
            assert!(
                !b.survivors.is_empty(),
                "the sleeping grandchild was not recorded: {b:?}"
            );
            assert!(b.survivors.iter().all(|s| s.pid > 1 && !s.name.is_empty()));
            // The record is in the receipt on disk, not only in the returned value.
            let on_disk: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&o.receipt_path).unwrap()).unwrap();
            assert!(!on_disk["binaries"][0]["survivors"]
                .as_array()
                .unwrap()
                .is_empty());
            // ... and it was killed: the marker never appears.
            std::thread::sleep(Duration::from_millis(2800));
            assert!(!marker.exists(), "the survivor was not killed");
            let _ = std::fs::remove_dir_all(&fx.dir);
        }

        #[test]
        fn libtest_arguments_cwd_and_environment_reach_each_binary() {
            let fx = Fx::new("passthrough");
            let listing = fx.listing(&["alpha"]);
            let mut opts = fx.options(
            &listing,
            "echo \"args=$1,$2,$3\"; echo \"cwd=$PWD\"; echo \"manifest=$CARGO_MANIFEST_DIR\"; echo \"mine=$RK_MINE\"; echo 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;'",
        );
            opts.test_args = [
                "-c",
                opts.test_args[1].as_str(),
                "name",
                "--skip",
                "slow",
                "--exact",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect();
            opts.settings.env.insert("RK_MINE".into(), "yes".into());
            let read = |o: &Outcome| {
                std::fs::read_to_string(o.receipt.binaries[0].stdout.as_ref().unwrap()).unwrap()
            };

            // The default is the package directory, as cargo does.
            let pkg = fx.root.join("crates").join("alpha");
            let o = run(&opts).unwrap();
            assert_eq!(o.exit_code, 0, "{:?}", o.receipt.verdict);
            let out = read(&o);
            assert!(out.contains("args=--skip,slow,--exact"), "{out}");
            assert!(out.contains("mine=yes"), "{out}");
            assert!(
                out.contains(&format!("manifest={}", pkg.display())),
                "{out}"
            );
            let printed_cwd = out.lines().find_map(|l| l.strip_prefix("cwd=")).unwrap();
            assert_eq!(
                std::fs::canonicalize(printed_cwd).unwrap(),
                std::fs::canonicalize(&pkg).unwrap()
            );
            assert_eq!(
                o.receipt.binaries[0].args[3..],
                ["--skip", "slow", "--exact"]
            );
            assert_eq!(o.receipt.settings.env_keys, ["RK_MINE"]);
            assert!(
                !std::fs::read_to_string(&o.receipt_path)
                    .unwrap()
                    .contains("yes"),
                "env values are never recorded"
            );

            // The workspace and an explicit directory.
            opts.settings.cwd = CwdMode::Workspace;
            let out = read(&run(&opts).unwrap());
            let printed = out.lines().find_map(|l| l.strip_prefix("cwd=")).unwrap();
            assert_eq!(
                std::fs::canonicalize(printed).unwrap(),
                std::fs::canonicalize(&fx.root).unwrap()
            );
            std::fs::create_dir_all(fx.root.join("sub")).unwrap();
            opts.settings.cwd = CwdMode::Path(PathBuf::from("sub"));
            let out = read(&run(&opts).unwrap());
            let printed = out.lines().find_map(|l| l.strip_prefix("cwd=")).unwrap();
            assert_eq!(
                std::fs::canonicalize(printed).unwrap(),
                std::fs::canonicalize(fx.root.join("sub")).unwrap()
            );
            let _ = std::fs::remove_dir_all(&fx.dir);
        }

        #[test]
        fn isolate_tmp_gives_each_binary_its_own_directory_and_removes_it() {
            let fx = Fx::new("tmp");
            let listing = fx.listing(&["a", "b"]);
            let mut opts = fx.options(
                &listing,
                &format!("echo \"tmp=$TMPDIR\"; touch \"$TMPDIR/left-behind\"; echo '{OK_LINE}'"),
            );
            opts.settings.isolate_tmp = true;
            let o = run(&opts).unwrap();
            assert_eq!(o.exit_code, 0);
            let dirs: Vec<String> = o
                .receipt
                .binaries
                .iter()
                .map(|b| b.tmpdir.clone().unwrap())
                .collect();
            assert_ne!(dirs[0], dirs[1]);
            for (b, dir) in o.receipt.binaries.iter().zip(&dirs) {
                let out = std::fs::read_to_string(b.stdout.as_ref().unwrap()).unwrap();
                assert!(out.contains(&format!("tmp={dir}")), "{out}");
                assert!(!Path::new(dir).exists(), "{dir} was not removed");
            }
            assert!(
                !Path::new(&dirs[0]).parent().unwrap().exists(),
                "the run's temp root was not removed"
            );
            let _ = std::fs::remove_dir_all(&fx.dir);
        }

        #[test]
        fn the_default_unset_list_removes_build_variables_and_the_caller_can_set_them_back() {
            let fx = Fx::new("unset");
            let listing = fx.listing(&["a"]);
            let mut opts = fx.options(
            &listing,
            "echo \"wrapper=[$RUSTC_WRAPPER] forward=[$RIGHTKIT_FORWARD_ENV]\"; echo 'test result: ok. 1 passed; 0 failed;'",
        );
            opts.settings
                .env
                .insert("RUSTC_WRAPPER".into(), "kept".into());
            let o = run(&opts).unwrap();
            let out =
                std::fs::read_to_string(o.receipt.binaries[0].stdout.as_ref().unwrap()).unwrap();
            assert!(out.contains("wrapper=[kept] forward=[]"), "{out}");
            let _ = std::fs::remove_dir_all(&fx.dir);
        }

        #[test]
        fn a_listing_with_no_test_executable_is_a_setup_error_with_a_receipt() {
            let fx = Fx::new("none");
            let listing = fx.dir.join("none.jsonl");
            std::fs::write(
            &listing,
            "{\"reason\":\"compiler-artifact\",\"package_id\":\"path+file:///w#x@0.1.0\",\"target\":{\"kind\":[\"lib\"],\"name\":\"x\"},\"profile\":{\"test\":false},\"executable\":null}\n{\"reason\":\"build-finished\",\"success\":true}\n",
        )
        .unwrap();
            let o = run(&fx.options(&listing, "exit 0")).unwrap();
            assert_eq!(o.exit_code, 2);
            assert!(o.receipt.verdict.reasons[0].contains("listed no test executable"));
            assert!(o.receipt.binaries.is_empty());
            assert!(
                o.receipt_path.is_file(),
                "a failed run still leaves its receipt"
            );
            let _ = std::fs::remove_dir_all(&fx.dir);
        }

        #[test]
        fn a_listing_that_is_not_a_complete_compile_is_refused() {
            let fx = Fx::new("partial");
            let full = fx.listing(&["a"]);
            // Cut short: the build-finished record is gone.
            let text = std::fs::read_to_string(&full).unwrap();
            let cut = fx.dir.join("cut.jsonl");
            std::fs::write(
                &cut,
                text.lines()
                    .filter(|l| !l.contains("build-finished"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
            .unwrap();
            let o = run(&fx.options(&cut, "exit 0")).unwrap();
            assert_eq!(o.exit_code, 2);
            assert!(o.receipt.verdict.reasons[0].contains("no build-finished record"));
            // A recorded failed build is a compile failure.
            let failed = fx.dir.join("failed.jsonl");
            std::fs::write(
                &failed,
                text.replace("\"success\":true", "\"success\":false"),
            )
            .unwrap();
            let o = run(&fx.options(&failed, "exit 0")).unwrap();
            assert_eq!(o.exit_code, 3);
            assert!(o.receipt.binaries.is_empty(), "nothing ran");
            // A listing that is not there is an error before a run exists.
            let missing = run(&fx.options(&fx.dir.join("missing.jsonl"), "exit 0")).unwrap();
            assert_eq!(missing.exit_code, 2);
            assert!(missing.receipt.verdict.reasons[0].contains("cannot read the listing"));
            let _ = std::fs::remove_dir_all(&fx.dir);
        }

        #[test]
        fn a_missing_executable_is_an_error_status_not_a_pass() {
            let fx = Fx::new("gone");
            let listing = fx.listing(&["a", "b"]);
            std::fs::remove_file(fx.bins.join("b-test")).unwrap();
            let o = run(&fx.options(&listing, &format!("echo '{OK_LINE}'"))).unwrap();
            assert_eq!(o.exit_code, 1);
            let b = o
                .receipt
                .binaries
                .iter()
                .find(|b| b.package == "b")
                .unwrap();
            assert_eq!(b.status, Status::Error);
            assert!(b.error.as_deref().unwrap().contains("missing"));
            assert_eq!(o.receipt.totals.errors, 1);
            let _ = std::fs::remove_dir_all(&fx.dir);
        }

        #[test]
        fn deny_ignored_and_the_empty_run_rule_are_enforced() {
            let fx = Fx::new("rules");
            let listing = fx.listing(&["a"]);
            let mut opts = fx.options(&listing, &format!("echo '{OK_LINE}'"));
            opts.settings.deny_ignored = true;
            let o = run(&opts).unwrap();
            assert_eq!(o.exit_code, 1);
            assert!(o.receipt.verdict.reasons[0].contains("1 ignored test(s) did not run"));

            let empty = "echo 'test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out; finished in 0.00s'";
            let mut opts = fx.options(&listing, empty);
            let o = run(&opts).unwrap();
            assert_eq!(o.exit_code, 1);
            assert!(o.receipt.verdict.reasons[0].starts_with("no test ran"));
            opts.settings.allow_empty = true;
            assert_eq!(run(&opts).unwrap().exit_code, 0);
            let _ = std::fs::remove_dir_all(&fx.dir);
        }

        #[test]
        fn a_zero_exit_over_a_red_summary_is_not_a_pass() {
            let fx = Fx::new("liar");
            let listing = fx.listing(&["a"]);
            let o = run(&fx.options(
            &listing,
            "echo 'test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out;'; exit 0",
        ))
        .unwrap();
            assert_eq!(o.exit_code, 1);
            assert_eq!(o.receipt.binaries[0].status, Status::Failed);
            assert!(o.receipt.binaries[0]
                .error
                .as_deref()
                .unwrap()
                .contains("exited 0 but"));
            let _ = std::fs::remove_dir_all(&fx.dir);
        }

        #[test]
        fn the_receipt_can_be_copied_and_an_explicit_run_id_names_the_directory() {
            let fx = Fx::new("copy");
            let listing = fx.listing(&["a"]);
            let mut opts = fx.options(&listing, &format!("echo '{OK_LINE}'"));
            opts.run_id = Some("gate-1".into());
            opts.receipt_copy = Some(fx.dir.join("out").join("receipt.json"));
            let o = run(&opts).unwrap();
            assert_eq!(o.run_dir.file_name().unwrap(), "gate-1");
            assert_eq!(
                std::fs::read(fx.dir.join("out").join("receipt.json")).unwrap(),
                std::fs::read(&o.receipt_path).unwrap()
            );
            let _ = std::fs::remove_dir_all(&fx.dir);
        }

        #[test]
        fn retention_keeps_a_failed_run_and_the_newest_pass_only() {
            let fx = Fx::new("retention");
            let listing = fx.listing(&["a"]);
            let pass = fx.options(&listing, &format!("echo '{OK_LINE}'"));
            let first = run(&pass).unwrap();
            let second = run(&pass).unwrap();
            let fail = run(&fx.options(&listing, "exit 3")).unwrap();
            assert!(!first.run_dir.exists(), "an older pass is pruned");
            assert!(second.run_dir.exists(), "the newest pass is kept");
            assert!(fail.run_dir.exists(), "a failed run is always kept");
            let _ = std::fs::remove_dir_all(&fx.dir);
        }

        #[test]
        fn a_missing_app_root_and_an_unsafe_app_key_are_refused_before_a_run_exists() {
            let fx = Fx::new("refuse");
            let listing = fx.listing(&["a"]);
            let mut opts = fx.options(&listing, "exit 0");
            opts.root = fx.dir.join("no-such-root");
            assert!(run(&opts).is_err());
            let mut opts = fx.options(&listing, "exit 0");
            opts.app = "../escape".into();
            assert!(run(&opts).is_err());
            assert!(!fx.managed.join("runs").exists(), "nothing was created");
            let _ = std::fs::remove_dir_all(&fx.dir);
        }

        #[test]
        fn a_compile_the_host_must_not_make_fails_before_anything_is_created() {
            let fx = Fx::new("nocompile");
            let mut opts = fx.options(&fx.dir.join("unused"), "exit 0");
            opts.source = Source::Compile {
                cargo_args: vec![],
                build_with: BuildWith::Cargo,
            };
            opts.settings.require_broker = true;
            let e = run(&opts).unwrap_err();
            assert!(e.0.contains("plain cargo is refused"), "{e}");
            assert!(
                !fx.managed.join("runs").exists(),
                "no run directory was left behind"
            );
            let _ = std::fs::remove_dir_all(&fx.dir);
        }
    }
}
