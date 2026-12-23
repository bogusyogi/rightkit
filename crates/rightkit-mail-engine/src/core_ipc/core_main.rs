//! The core process (the core process). It owns the database and its key, sync, the
//! full-text and semantic index jobs, the engine method table (approvals
//! included) and the agent service service, and serves the table to the
//! shell on the UI service.
//!
//! Start-up: the shell verifies the app lock first (it needs the window
//! handle) and starts the core with `--locked` or `--unlocked`. The flag can
//! only add a lock: when the core's own read says the lock is on, it starts
//! locked whatever it was told, and the shell hands its verification over
//! `ui.set_lock` on the verified connection. A locked core
//! opens nothing. Only the shell beside the core may call it (`shell_expectation`).
//! The session secret (line one), then the private suite root and the data
//! folder the shell resolved as one JSON line (line two). The core
//! resolves its own data folder (rightkit_roots::mode, the same decision the
//! app makes) and refuses a mismatch (`AppRoot::verify_peer_dir`), so it can
//! never open a folder the shell did not mean. The key is read from the OS
//! credential store here and never crosses IPC.
//!
//! Exit: stdin end-of-file (the shell is gone), `ui.shutdown`, or a start-up
//! refusal (non-zero code). The shell supervises the process (`supervise.rs`): a core that ends
//! or stops answering is replaced with the same secret and suite, started `--locked` when the
//! lock was blocking the database at the last answer the shell saw.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rightkit_daemon::private::PrivateSecret;
use rightkit_daemon::stop::{self, StopSource};
use rightkit_daemon::{HostExpectation, Suite};

use super::agent_host;
use super::host::{self, CoreHandler};
use super::spawn::Handshake;
use crate::engine_api::{
    lock, EngineCtx, EngineError, EngineTransport, InProcess, StateProvider, StateRef,
};
use crate::host::{host, MailHostConfig};
use crate::runtime::events::{event_hub, EventSink};
use crate::runtime::services::outbox::{self, OutboxService};
use crate::runtime::services::sync::SyncService;
use crate::{AppState, DbInner};
use rightkit_app_lock::AppLockRuntime;

/// Exit codes: 2 bad launch (arguments or handshake), 3 data folder refused,
/// 4 the service could not be hosted, 5 the database to prepare did not open.
const EXIT_LAUNCH: i32 = 2;
const EXIT_DATA_DIR: i32 = 3;
const EXIT_HOST: i32 = 4;
const EXIT_PREPARE: i32 = 5;

/// The only program that may call this core: the shell in the core's own folder. Nothing the
/// caller sends takes part. On macOS a team-signed core also demands the shell's signature, so
/// a copy of the core beside another program still refuses it.
fn shell_expectation() -> std::io::Result<HostExpectation> {
    let shell = HostExpectation::sibling_executable(format!(
        "{}{}",
        host().identity.shell_exe_stem,
        std::env::consts::EXE_SUFFIX
    ))?;
    #[cfg(target_os = "macos")]
    if let Some(signer) = shell_signer(&std::env::current_exe()?) {
        let mut policy = rightkit_daemon::PeerPolicy::signed_by(signer);
        for exe in shell.executables() {
            policy = policy.only_executable(exe);
        }
        return Ok(policy.host_expectation());
    }
    Ok(shell)
}

/// The signature the shell must carry, matched to the core's own: Developer ID with the shell's
/// identifier for a release, the team for another team certificate (Apple Development), none for
/// an unsigned or ad-hoc build.
#[cfg(target_os = "macos")]
fn shell_signer(own: &Path) -> Option<rightkit_daemon::SigningIdentity> {
    use rightkit_daemon::SigningIdentity;
    let team_id = host().identity.mac_team_id;
    let team = format!("=anchor apple generic and certificate leaf[subject.OU] = \"{team_id}\"");
    // The certificate fields that mark Developer ID Application, as rightkit-daemon demands them.
    let developer_id = format!(
        "{team} and certificate 1[field.1.2.840.113635.100.6.2.6] \
         and certificate leaf[field.1.2.840.113635.100.6.1.13]"
    );
    if satisfies(own, &developer_id) {
        Some(SigningIdentity::MacDeveloperId {
            team_id: team_id.into(),
            identifier: host().identity.bundle_id.into(),
        })
    } else if satisfies(own, &team) {
        Some(SigningIdentity::MacTeamId(team_id.into()))
    } else {
        None
    }
}

/// False only when `codesign` positively says `exe` does not meet `requirement`. Any other
/// outcome counts as met, so the check fails closed.
#[cfg(target_os = "macos")]
fn satisfies(exe: &Path, requirement: &str) -> bool {
    let status = rightkit_child_process::command_std("/usr/bin/codesign")
        .args(["--verify", "-R", requirement])
        .arg(exe)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    // 1: unsigned or broken signature; 3: signed, but not by this team.
    !matches!(status.map(|s| s.code()), Ok(Some(1 | 3)))
}

/// The flag from the launcher can lock the core, never unlock it past the core's own setting.
fn starts_locked(flag_locked: bool, lock_enabled: bool) -> bool {
    flag_locked || lock_enabled
}

/// A core that started locked opened nothing, so the indexing marks a database gets when it is
/// opened are applied after the first unlock.
struct IndexAfterUnlock {
    inner: Arc<dyn EngineTransport>,
    state: StateRef,
    done: AtomicBool,
    /// Set when the core locked itself although the shell launched it unlocked: the first
    /// `ui.set_lock` is then the shell's start-up hand-off.
    handoff: AtomicBool,
}

/// The verified start-up unlock could not open the database. Publish what a start without a lock
/// publishes, unlocked with the open's own error, so the user sees the reason instead of a second
/// prompt. A newer lock transition keeps its own result.
fn publish_open_failure(state: &AppState, started: u64, error: String) {
    let _gate = state.transitions.enter();
    if state.transitions.current() != started {
        return;
    }
    state.inner.lock().unwrap_or_else(|e| e.into_inner()).error = Some(error);
    // A poisoned app lock stays as it is, which every reader treats as locked.
    match state.app_lock.lock() {
        Ok(mut lock) => *lock = AppLockRuntime::unlocked(),
        Err(_) => eprintln!(
            "[{}] app lock unavailable; the core stays locked",
            host().identity.core_exe_stem
        ),
    }
}

impl EngineTransport for IndexAfterUnlock {
    fn call(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, EngineError> {
        let handoff = method == lock::SET_LOCK && self.handoff.swap(false, Ordering::SeqCst);
        let started = params
            .get("generation")
            .and_then(serde_json::Value::as_u64)
            .filter(|_| handoff && params["state"] == "unlocked");
        let answer = match self.inner.call(method, params) {
            Ok(answer) => answer,
            Err(e) => {
                if let (Some(started), EngineError::Failed(message)) = (started, &e) {
                    publish_open_failure(self.state.app_state(), started, message.clone());
                }
                return Err(e);
            }
        };
        if method == lock::SET_LOCK && !self.done.load(Ordering::SeqCst) {
            // Refused while still locked, so only an unlock that opened the database counts.
            let marked = crate::db_gate::with_writer_gated(self.state.app_state(), |conn| {
                crate::db::ensure_local_indexing(conn)
            });
            match marked {
                Ok(()) => self.done.store(true, Ordering::SeqCst),
                Err(e) => eprintln!(
                    "[{}] ensure_local_indexing not run: {e}",
                    host().identity.core_exe_stem
                ),
            }
        }
        Ok(answer)
    }
}

/// The database state, owned by the core process.
struct CoreState(AppState);

impl StateProvider for CoreState {
    fn app_state(&self) -> &AppState {
        &self.0
    }
}

pub(crate) fn run(config: MailHostConfig) -> i32 {
    // The crash hook asks the store host for the data folder, so the host comes first.
    let installed = crate::host::install(config)
        .and_then(|()| crate::host::install_crash_hook(rightkit_crash::ProcessKind::Engine));
    if let Err(e) = installed {
        eprintln!("[{}] {e}", config.identity.core_exe_stem);
        return EXIT_LAUNCH;
    }
    match run_inner() {
        Ok(()) => 0,
        Err((code, message)) => {
            eprintln!("[{}] {message}", host().identity.core_exe_stem);
            code
        }
    }
}

/// `--locked` or `--unlocked`, exactly one.
fn parse_locked(args: &[String]) -> Result<bool, String> {
    match args {
        [flag] if flag == "--locked" => Ok(true),
        [flag] if flag == "--unlocked" => Ok(false),
        _ => Err(format!(
            "usage: {} --locked|--unlocked (handshake on stdin)",
            host().identity.core_exe_stem
        )),
    }
}

/// The folder the window calls the resource dir for the shell: beside the
/// executable, or `Contents/Resources` in a macOS bundle.
fn resource_dir() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    let dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    #[cfg(target_os = "macos")]
    if let Some(contents) = dir.parent() {
        return contents.join("Resources");
    }
    dir
}

/// Database state: closed while locked, opened (as the app does at start-up)
/// when there is no lock. A failed open leaves the error in place, as in the app.
fn initial_state(locked: bool) -> AppState {
    crate::agent::host_impl::install();
    let default_path = crate::db::data_dir()
        .join(host().files.database)
        .to_string_lossy()
        .to_string();
    let (inner, runtime) = if locked {
        let inner = DbInner {
            conn: None,
            path: default_path,
            error: Some(host().labels.locked.into()),
        };
        (inner, AppLockRuntime::locked(None))
    } else {
        let runtime = AppLockRuntime::disabled();
        let inner = match crate::engine_api::held::open_database() {
            Ok(res) => {
                if let Err(e) = crate::db::ensure_local_indexing(&res.conn) {
                    eprintln!(
                        "[{}] ensure_local_indexing failed: {e}",
                        host().identity.core_exe_stem
                    );
                }
                crate::agent::migrate_grants(&res.conn);
                DbInner {
                    conn: Some(res.conn),
                    path: res.path,
                    error: None,
                }
            }
            Err(e) => {
                eprintln!("[{}] DB open failed: {e}", host().identity.core_exe_stem);
                DbInner {
                    conn: None,
                    path: crate::db::data_dir()
                        .join(host().files.database)
                        .to_string_lossy()
                        .to_string(),
                    error: Some(e),
                }
            }
        };
        (inner, runtime)
    };
    AppState {
        transitions: Default::default(),
        db_path: std::sync::RwLock::new(inner.path.clone()),
        inner: Mutex::new(inner),
        reader: Mutex::new(None),
        app_lock: Mutex::new(runtime),
    }
}

/// Background work the core owns: sync, the outbox service handle, the
/// full-text rebuild and the semantic index. The licence check the semantic
/// job gates on is UI-free (`pro_gate`), so the core installs the starter
/// itself and unlock, enable and install events restart the job here.
fn start_jobs(state: &StateRef, sink: &Arc<dyn EventSink>) {
    let repos = crate::runtime::repos::build_repos(state.clone());
    outbox::install(Arc::new(OutboxService::new()));
    let sync = Arc::new(SyncService::new(repos));
    sync.set_event_sink(sink.clone());
    // `runtime.health` reads the live cadence from the installed service.
    SyncService::install(sync.clone());
    SyncService::start(sync, state.clone());
    crate::fts_rebuild_job::start();
    crate::engine_api::install_semantic_start(crate::semantic_job::start_indexing);
    crate::semantic_job::start_indexing();
    let warm = state.clone();
    let spawned = std::thread::Builder::new()
        .name("core-post-open".into())
        .spawn(move || {
            crate::engine_api::request_checkpoint(0);
            crate::db_gate::warm_reader_pool(warm.app_state());
        });
    if let Err(e) = spawned {
        eprintln!(
            "[{}] post-open thread spawn failed: {e}",
            host().identity.core_exe_stem
        );
    }
}

fn run_inner() -> Result<(), (i32, String)> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag_locked = parse_locked(&args).map_err(|m| (EXIT_LAUNCH, m))?;
    let shell = shell_expectation().map_err(|e| (EXIT_LAUNCH, format!("shell identity: {e}")))?;

    // Line one is the session secret (`PrivateSecret::read_from`), line two the handshake. The
    // lock is a temporary: the stdin watcher below takes stdin next.
    let (secret, handshake) = {
        let mut input = std::io::stdin().lock();
        let secret = PrivateSecret::read_from(&mut input)
            .map_err(|e| (EXIT_LAUNCH, format!("session secret: {e}")))?;
        let handshake = Handshake::read(&mut input).map_err(|m| (EXIT_LAUNCH, m))?;
        (secret, handshake)
    };
    // Before the database opens or any job starts.
    if handshake.hold_outside {
        crate::outside::hold();
    }
    crate::store_host::verify_shell_dir(&handshake.data_dir).map_err(|m| (EXIT_DATA_DIR, m))?;
    if handshake.hold_outside {
        crate::write_perf_diag("outside changes held in this core");
    }
    let suite = Suite::at(handshake.suite_root.clone())
        .map_err(|e| (EXIT_LAUNCH, format!("suite root: {e}")))?;

    let locked = starts_locked(flag_locked, crate::app_lock_transition::is_enabled());
    let state: StateRef = Arc::new(CoreState(initial_state(locked)));
    let hub = Arc::new(event_hub());
    let sink: Arc<dyn EventSink> = hub.clone();
    let checkpoint_state = state.clone();
    let ctx = Arc::new(
        EngineCtx::new(
            state.clone(),
            sink.clone(),
            resource_dir(),
            crate::db::data_dir(),
        )
        .with_checkpoint(Arc::new(move |min_wal_bytes| {
            crate::wal_checkpoint::request(checkpoint_state.clone(), min_wal_bytes)
        })),
    );
    // Preparing a moved database: with no jobs context neither a start-up nor an unlock starts any
    // job. The open above, or the shell's unlock, is all the work there is.
    if handshake.prepare {
        let inner = state
            .app_state()
            .inner
            .lock()
            .map_err(|_| (EXIT_PREPARE, "the database is unavailable".to_string()))?;
        if let Some(e) = inner.error.clone().filter(|_| !locked) {
            return Err((EXIT_PREPARE, e));
        }
    } else {
        crate::engine_api::install_jobs_ctx(ctx.clone());
    }
    // `agents.pair` and `agents.revoke` run here now, so the pairing key store is installed here.
    crate::engine_api::os_keys::install();
    let transport: Arc<dyn EngineTransport> = Arc::new(IndexAfterUnlock {
        inner: Arc::new(InProcess::shared(ctx)),
        state: state.clone(),
        done: AtomicBool::new(!locked),
        handoff: AtomicBool::new(locked && !flag_locked),
    });
    if !handshake.prepare {
        start_jobs(&state, &sink);
    }

    let source = StopSource::new();
    let token = source.token();
    let handler = CoreHandler::new(transport, hub, &source).with_shell_check(shell);
    let hosted =
        host::start(&suite, handler, secret).map_err(|m| (EXIT_HOST, format!("host: {m}")))?;
    // The agent channel: the agent service in the per-user suite, in front of the gate. A failure
    // logs one line and the core carries on without it, as the shell did. Under native QA the
    // shell asks for none (`agent: false` in the handshake), as it hosted none itself.
    let agent = if handshake.agent {
        match agent_host::start(state.clone(), sink.clone()) {
            Ok(hosted) => Some(hosted),
            Err(e) => {
                eprintln!(
                    "[{}] agent service not started: {e}",
                    host().identity.core_exe_stem
                );
                None
            }
        }
    } else {
        None
    };

    // The shell is the owner: end-of-file on stdin means it is gone.
    stop::stop_on_stdin_close(&source);

    while token.wait(Duration::from_secs(1)).is_none() {}
    drop(agent);
    drop(hosted);
    Ok(())
}
