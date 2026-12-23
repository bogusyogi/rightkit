use crate::recovery::Recovery;
use crate::QaApp;
use rightkit_child_process::{command_std, find_processes, AdoptedIdentity, ProcessQuery};
use std::io::{BufRead, BufReader, Read};
use std::num::NonZeroU32;
use std::process::{ChildStdin, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

const GUARD_READY: &str = "guard ready";
const EXIT_WAIT: Duration = Duration::from_secs(60);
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
    if !recovery.pending() {
        return Ok(());
    }
    if live_app_runs::<A>()? {
        return recovery.live_app_used();
    }
    for helper in A::HELPERS {
        for process in processes(helper)? {
            wait_until_gone(&process)?;
        }
    }
    match A::hold_single_instance() {
        Ok(_instance) => recovery.restore(&key_print::<A>()?, false, &A::newest_work),
        Err(reason) => {
            recovery.live_app_used()?;
            Err(reason)
        }
    }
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
    use super::{begin, restore_now};
    use crate::QaApp;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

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
}
