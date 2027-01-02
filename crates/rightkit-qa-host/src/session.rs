use crate::recovery::Recovery;
use crate::QaApp;
use rightkit_child_process::{command_std, find_processes, AdoptedIdentity, ProcessQuery};
use std::io::Read;
use std::num::NonZeroU32;
use std::process::Stdio;
use std::time::{Duration, Instant};

const GUARD_READY: &str = "guard ready";
const EXIT_WAIT: Duration = Duration::from_secs(60);
const NEXT_APP_WAIT: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(50);
const OWNER_CHOICE: &str = "--qa-restore-now puts the earlier data back and keeps the present data beside it; --qa-keep-now keeps the present data in place";

fn recovery<A: QaApp>() -> Recovery {
    Recovery::new(A::recovery_folder()).leaving_out(A::LEFT_OUT)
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
    A::use_production_data();
    let recovery = recovery::<A>();
    recovery.guarded(|| watch::<A>(app, &recovery))
}

fn watch<A: QaApp>(app: u32, recovery: &Recovery) -> Result<(), String> {
    let app = NonZeroU32::new(app).ok_or("no app to guard")?;
    let app = AdoptedIdentity::capture(app).map_err(|error| error.to_string())?;
    println!("{GUARD_READY}");
    std::io::stdin()
        .read_to_end(&mut Vec::new())
        .map_err(|error| error.to_string())?;
    if let Some(app) = app {
        wait_until_gone(&app)?;
    }
    guard_restarted_apps(recovery, NEXT_APP_WAIT, &live_app_runs::<A>)?;
    if !recovery.pending() || recovery.live_app_was_used() {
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
    while recovery.restart_asked() && Instant::now() < deadline {
        if live_app_runs()? {
            // The normal app might already be gone by the next check.
            recovery.live_app_used()?;
            break;
        }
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
    let keep = matches!(how, Settle::KeepNow);
    let outcome = match how {
        Settle::AfterTheGuard => after_the_guard::<A>(),
        Settle::RestoreNow => restore_now::<A>(),
        Settle::KeepNow => keep_now::<A>(),
    };
    let state = recovery::<A>();
    let (report, code) = match outcome {
        Ok(()) if state.pending() => (
            serde_json::json!({"mode":"snapshot", "restore_required":true, "pending":true, "verified":false}),
            1,
        ),
        Ok(()) if keep => (
            serde_json::json!({"mode":"kept", "pending":false, "verified":false}),
            0,
        ),
        Ok(()) => (
            serde_json::json!({"mode":"snapshot", "restore_required":true, "pending":false, "verified":true, "session_data":state.session_data()}),
            0,
        ),
        Err(error) => (
            serde_json::json!({"mode":"snapshot", "restore_required":true, "pending":state.pending(), "verified":false, "error":error}),
            1,
        ),
    };
    println!("{report}");
    code
}

#[cfg(test)]
mod tests {
    #[test]
    fn normal_use_during_a_restart_blocks_restore_even_after_the_app_exits() {
        let root = tempfile::tempdir().unwrap();
        let recovery = super::Recovery::new(root.path().join("recovery"));
        drop(recovery.guard_lock().unwrap());
        let live = root.path().join("app");
        recovery
            .snapshot(std::slice::from_ref(&live), "k".into(), &|_| None)
            .unwrap();
        recovery.ask_restart().unwrap();
        std::fs::create_dir(&live).unwrap();
        std::fs::write(live.join("work"), b"normal").unwrap();
        super::guard_restarted_apps(&recovery, super::NEXT_APP_WAIT, &|| Ok(true)).unwrap();
        assert!(!recovery.restart_asked());
        assert!(recovery.restore("k", false, &|_| None).is_err());
        assert_eq!(std::fs::read(live.join("work")).unwrap(), b"normal");
        assert!(recovery.pending());
    }
}
