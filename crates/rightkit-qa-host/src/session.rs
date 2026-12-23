use crate::recovery::Recovery;
use crate::QaApp;
use rightkit_child_process::{command_std, find_processes, AdoptedIdentity, ProcessQuery};
use std::io::{BufRead, BufReader, Read};
use std::num::NonZeroU32;
use std::process::{ChildStdin, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const GUARD_READY: &str = "guard ready";
const EXIT_WAIT: Duration = Duration::from_secs(60);
const NEXT_APP_WAIT: Duration = Duration::from_secs(60);
const ACCEPT_WAIT: Duration = Duration::from_secs(20);
const POLL: Duration = Duration::from_millis(50);
const OWNER_CHOICE: &str = "--qa-restore-now puts the earlier data back and keeps the present data beside it; --qa-keep-now keeps the present data in place";

static GUARD: OnceLock<ChildStdin> = OnceLock::new();

fn recovery<A: QaApp>() -> Recovery {
    Recovery::new(A::recovery_folder())
}

fn processes(program: &str) -> Result<Vec<AdoptedIdentity>, String> {
    let name = format!("{program}{}", std::env::consts::EXE_SUFFIX);
    find_processes(&ProcessQuery::new().exe_name_ignore_case(name))
        .map(|found| found.iter().map(|one| one.identity().clone()).collect())
        .map_err(|error| format!("cannot list processes: {error}"))
}

fn live_app_runs<A: QaApp>() -> Result<bool, String> {
    let own = std::env::current_exe().and_then(std::fs::canonicalize);
    let own = own.map_err(|error| error.to_string())?;
    let found = processes(A::LIVE_PROGRAM)?;
    Ok(found.iter().any(|one| {
        one.exe()
            .and_then(|exe| std::fs::canonicalize(exe).ok())
            .is_none_or(|exe| exe != own)
    }))
}

fn refuse_if_running<A: QaApp>() -> Result<(), String> {
    let own = [A::LIVE_PROGRAM, A::DEV_PROGRAM];
    for program in own.iter().chain(A::HELPERS) {
        if !processes(program)?.is_empty() {
            return Err(format!("{} is running ({program})", A::NAME));
        }
    }
    Ok(())
}

fn key_print<A: QaApp>() -> Result<String, String> {
    let key = A::data_key()?;
    Ok(blake3::hash(key.as_bytes()).to_hex().to_string())
}

pub fn pending<A: QaApp>() -> bool {
    recovery::<A>().pending()
}

pub fn begin<A: QaApp>() -> Result<rightkit_control::OwnerSession, String> {
    A::use_production_data();
    refuse_if_running::<A>()?;
    if pending::<A>() {
        return Err("an earlier session is not restored yet".to_string());
    }
    A::ready()?;
    let instance = A::hold_single_instance()?;
    let session = rightkit_control::admit_dev_entry()?;
    start_guard()?;
    recovery::<A>().snapshot(&A::data_roots(), key_print::<A>()?, &A::newest_work)?;
    drop(instance);
    Ok(session)
}

/// Starts the app again inside the open session: no new snapshot, and the session's guard, which has
/// waited since the last app ended, takes this process over before the data is opened.
pub fn resume<A: QaApp>() -> Result<rightkit_control::OwnerSession, String> {
    A::use_production_data();
    let recovery = recovery::<A>();
    if !recovery.pending() || !recovery.restart_asked() {
        return Err("no open session asked for a restart".to_string());
    }
    if live_app_runs::<A>()? {
        return Err(format!("{} is running", A::NAME));
    }
    wait_for_helpers::<A>()?;
    let instance = A::hold_single_instance()?;
    let session = rightkit_control::admit_dev_entry()?;
    let own = std::process::id();
    recovery.offer_app(own)?;
    let deadline = Instant::now() + ACCEPT_WAIT;
    while recovery.guarded_app() != Some(own) {
        if Instant::now() >= deadline {
            return Err("the restore guard did not take the restarted app over".to_string());
        }
        std::thread::sleep(POLL);
    }
    drop(instance);
    Ok(session)
}

fn start_guard() -> Result<(), String> {
    let failed = |error: std::io::Error| format!("cannot start the restore guard: {error}");
    let program = std::env::current_exe().map_err(failed)?;
    let mut command = command_std(program);
    command
        .args(["--qa-guard-start", &std::process::id().to_string()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut starter = command.spawn().map_err(failed)?;
    let (Some(input), Some(output)) = (starter.stdin.take(), starter.stdout.take()) else {
        return Err("the restore guard has no pipes".to_string());
    };
    let mut line = String::new();
    BufReader::new(output)
        .read_line(&mut line)
        .map_err(failed)?;
    if line.trim() != GUARD_READY {
        return Err("the restore guard did not start".to_string());
    }
    starter.wait().map_err(failed)?;
    GUARD
        .set(input)
        .map_err(|_| "a restore guard already runs".to_string())
}

pub fn start_guard_outside_the_app_tree(app: u32) -> i32 {
    let started = std::env::current_exe().and_then(|program| {
        command_std(program)
            .args(["--qa-guard", &app.to_string()])
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::null())
            .spawn()
    });
    i32::from(started.is_err())
}

pub fn guard<A: QaApp>(app: u32) -> i32 {
    match watch::<A>(app) {
        Ok(()) => 0,
        Err(problem) => match recovery::<A>().note(&problem) {
            Ok(()) => 1,
            Err(_) => 2,
        },
    }
}

fn watch<A: QaApp>(app: u32) -> Result<(), String> {
    A::use_production_data();
    let app = NonZeroU32::new(app).ok_or("no app to guard")?;
    let app = AdoptedIdentity::capture(app).map_err(|error| error.to_string())?;
    let recovery = recovery::<A>();
    let _lock = recovery.guard_lock()?;
    println!("{GUARD_READY}");
    std::io::stdin()
        .read_to_end(&mut Vec::new())
        .map_err(|error| error.to_string())?;
    if let Some(app) = app {
        wait_until_gone(&app)?;
    }
    guard_restarted_apps(&recovery, NEXT_APP_WAIT, &live_app_runs::<A>)?;
    if !recovery.pending() {
        return Ok(());
    }
    if live_app_runs::<A>()? {
        return recovery.live_app_used();
    }
    wait_for_helpers::<A>()?;
    match A::hold_single_instance() {
        Ok(_instance) => recovery.restore(&key_print::<A>()?, false, &A::newest_work),
        Err(reason) => {
            recovery.live_app_used()?;
            Err(reason)
        }
    }
}

/// Follows the session from one app to the next. Returns when the last app has ended and no other
/// is coming: none was asked for, none came within `wait`, or the shipped app has started.
fn guard_restarted_apps(
    recovery: &Recovery,
    wait: Duration,
    live_app_runs: &dyn Fn() -> Result<bool, String>,
) -> Result<(), String> {
    let mut deadline = Instant::now() + wait;
    while recovery.restart_asked() && Instant::now() < deadline && !live_app_runs()? {
        let offered = recovery.offered_app().and_then(NonZeroU32::new);
        let next = match offered {
            Some(pid) => AdoptedIdentity::capture(pid).map_err(|error| error.to_string())?,
            None => None,
        };
        let Some(app) = next else {
            std::thread::sleep(POLL);
            continue;
        };
        recovery.accept_app(app.pid())?;
        while !app
            .wait_confirmed_gone(EXIT_WAIT)
            .map_err(|error| error.to_string())?
        {}
        deadline = Instant::now() + wait;
    }
    recovery.forget_restart()
}

fn wait_for_helpers<A: QaApp>() -> Result<(), String> {
    for helper in A::HELPERS {
        for process in processes(helper)? {
            wait_until_gone(&process)?;
        }
    }
    Ok(())
}

fn wait_until_gone(process: &AdoptedIdentity) -> Result<(), String> {
    match process.wait_confirmed_gone(EXIT_WAIT) {
        Ok(true) => Ok(()),
        Ok(false) => Err(format!("process {} did not stop", process.pid())),
        Err(error) => Err(error.to_string()),
    }
}

fn after_the_guard<A: QaApp>() -> Result<(), String> {
    let recovery = recovery::<A>();
    // The session is closing: a guard that waits for a restarted app restores now.
    recovery.forget_restart()?;
    let _lock = recovery.guard_lock()?;
    if !recovery.pending() {
        return Ok(());
    }
    if recovery.live_app_was_used() {
        return Err(format!(
            "{} was used before the restore, so its data was left alone; {OWNER_CHOICE}",
            A::NAME
        ));
    }
    Err(format!(
        "the restore guard stopped ({}), so the data was left alone; {OWNER_CHOICE}",
        recovery.problem()
    ))
}

fn restore_now<A: QaApp>() -> Result<(), String> {
    refuse_if_running::<A>()?;
    let recovery = recovery::<A>();
    let _lock = recovery.guard_lock()?;
    let _instance = A::hold_single_instance()?;
    recovery.restore(&key_print::<A>()?, true, &A::newest_work)
}

fn keep_now<A: QaApp>() -> Result<(), String> {
    refuse_if_running::<A>()?;
    let recovery = recovery::<A>();
    let _lock = recovery.guard_lock()?;
    recovery.keep_present_data()
}

/// Asks the guard to wait for the next app start. `right-ctl qa restart` stops the app only after
/// this answered `restart: true`.
pub fn ask_restart<A: QaApp>() -> i32 {
    A::use_production_data();
    let (report, code) = match recovery::<A>().ask_restart() {
        Ok(()) => (serde_json::json!({"restart": true}), 0),
        Err(error) => (serde_json::json!({"restart": false, "error": error}), 1),
    };
    println!("{report}");
    code
}

pub enum Settle {
    AfterTheGuard,
    RestoreNow,
    KeepNow,
}

pub fn settle<A: QaApp>(how: Settle) -> i32 {
    A::use_production_data();
    let outcome = match how {
        Settle::AfterTheGuard => after_the_guard::<A>(),
        Settle::RestoreNow => restore_now::<A>(),
        Settle::KeepNow => keep_now::<A>(),
    };
    let (report, code) = match outcome {
        Ok(()) => (
            serde_json::json!({"verified": true, "session_data": recovery::<A>().session_data()}),
            0,
        ),
        Err(error) => (serde_json::json!({"verified": false, "error": error}), 1),
    };
    println!("{report}");
    code
}

#[cfg(test)]
mod tests {
    use super::{begin, guard_restarted_apps, restore_now};
    use crate::recovery::Recovery;
    use crate::QaApp;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    static READY_CALLS: AtomicUsize = AtomicUsize::new(0);
    static HOLDS: AtomicUsize = AtomicUsize::new(0);
    static READY_REFUSES: AtomicBool = AtomicBool::new(false);

    struct Probe;

    impl QaApp for Probe {
        const NAME: &'static str = "Probe";
        const LIVE_PROGRAM: &'static str = "rightkit-qa-host-probe-live";
        const DEV_PROGRAM: &'static str = "rightkit-qa-host-probe-dev";
        type Instance = ();

        fn use_production_data() {}

        fn data_roots() -> Vec<PathBuf> {
            Vec::new()
        }

        fn recovery_folder() -> PathBuf {
            std::env::temp_dir().join(format!("rightkit-qa-host-ready-{}", std::process::id()))
        }

        fn data_key() -> Result<String, String> {
            Ok("probe".to_string())
        }

        fn newest_work(_root: &Path) -> Option<i64> {
            None
        }

        fn ready() -> Result<(), String> {
            READY_CALLS.fetch_add(1, Ordering::SeqCst);
            if READY_REFUSES.load(Ordering::SeqCst) {
                Err("not ready".to_string())
            } else {
                Ok(())
            }
        }

        fn hold_single_instance() -> Result<(), String> {
            HOLDS.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    #[test]
    fn only_a_new_session_asks_ready() {
        READY_REFUSES.store(true, Ordering::SeqCst);
        // A refused new session stops before the instance is held.
        assert_eq!(begin::<Probe>().err().as_deref(), Some("not ready"));
        assert_eq!(READY_CALLS.load(Ordering::SeqCst), 1);
        assert_eq!(HOLDS.load(Ordering::SeqCst), 0);
        // The restore holds the instance but does not ask ready, even when ready would refuse.
        let _ = restore_now::<Probe>();
        assert_eq!(READY_CALLS.load(Ordering::SeqCst), 1);
        assert_eq!(HOLDS.load(Ordering::SeqCst), 1);
        let _ = std::fs::remove_dir_all(Probe::recovery_folder());
    }

    const LONG: Duration = Duration::from_secs(30);

    fn open_session(root: &Path) -> (Recovery, PathBuf) {
        let live = root.join("App");
        std::fs::create_dir_all(&live).unwrap();
        std::fs::write(live.join("settings"), "before").unwrap();
        let recovery = Recovery::new(root.join("recovery"));
        drop(recovery.guard_lock().unwrap());
        recovery
            .snapshot(std::slice::from_ref(&live), "k".into(), &|_| None)
            .unwrap();
        (recovery, live)
    }

    #[cfg(unix)]
    #[test]
    fn a_restart_keeps_the_session_data_until_the_last_app_ends() {
        let root = tempfile::tempdir().unwrap();
        let (recovery, live) = open_session(root.path());
        std::fs::write(live.join("settings"), "changed in the session").unwrap();
        recovery.ask_restart().unwrap();
        std::thread::scope(|scope| {
            let guard = scope.spawn(|| guard_restarted_apps(&recovery, LONG, &|| Ok(false)));
            for _ in 0..2 {
                let mut app = std::process::Command::new("/bin/sleep")
                    .arg("60")
                    .spawn()
                    .unwrap();
                recovery.offer_app(app.id()).unwrap();
                let deadline = Instant::now() + LONG;
                while recovery.guarded_app() != Some(app.id()) {
                    assert!(Instant::now() < deadline, "the guard took no app over");
                    std::thread::sleep(Duration::from_millis(10));
                }
                assert!(!guard.is_finished() && recovery.pending());
                let kept = std::fs::read_to_string(live.join("settings")).unwrap();
                assert_eq!(kept, "changed in the session");
                recovery.ask_restart().unwrap();
                app.kill().unwrap();
                app.wait().unwrap();
            }
            // `qa close`: nothing more is coming.
            recovery.forget_restart().unwrap();
            guard.join().unwrap().unwrap();
        });
        recovery.restore("k", false, &|_| None).unwrap();
        let restored = std::fs::read_to_string(live.join("settings")).unwrap();
        assert_eq!(restored, "before");
    }

    #[test]
    fn a_restart_that_never_comes_ends_the_wait() {
        let root = tempfile::tempdir().unwrap();
        let (recovery, _live) = open_session(root.path());
        recovery.ask_restart().unwrap();
        guard_restarted_apps(&recovery, Duration::from_millis(100), &|| Ok(false)).unwrap();
        assert!(!recovery.restart_asked() && recovery.pending());
        // The shipped app started in between: the wait ends at once.
        recovery.ask_restart().unwrap();
        let started = Instant::now();
        guard_restarted_apps(&recovery, LONG, &|| Ok(true)).unwrap();
        assert!(started.elapsed() < LONG);
        recovery.restore("k", false, &|_| None).unwrap();
        assert!(recovery.ask_restart().is_err());
    }
}
