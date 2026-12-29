//! A real app restarts itself: this program is the app, its restart helper and the copy that opens
//! afterwards. With the quit drain off and on, the copy must come up as the single instance. A helper
//! that cannot start, or ends at once, must leave the app open, and a program that is gone by the time
//! the helper opens it must be told to the user. Never as a macOS bundle: an app that `open` starts makes
//! macOS ask the person at the screen for access to the build volume.
//!
//! Windows starts a detached program only from a job that permits it, and the gate's does not. The test then
//! shows that the app stays open and says SKIP for the restart; run the built program outside such a job.
//!
//! `harness = false`: the event loop must run on the main thread on macOS.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rightkit_tauri_shell::relaunch::{self, Protocol, ReopenFailure};
use rightkit_tauri_shell::Shell;
use tauri::test::{mock_context, noop_assets};
use tauri::{AppHandle, RunEvent, WebviewUrl, WebviewWindowBuilder, Wry};

const NAME: &str = "a_real_app_restarts_itself";
const CASES: [&str; 6] = [
    "drain-dead-helper",
    "plain",
    "drain",
    "no-helper",
    "dead-helper",
    "gone",
];
const PREFIX: &str = "--rk-relaunch-test";
/// Next to the program of a test app: its case and its app id.
const SETUP: &str = "setup";
const DEADLINE: Duration = Duration::from_secs(60);

/// The folder of this program, where the test app keeps everything.
fn dir() -> PathBuf {
    let program = std::env::current_exe().expect("program");
    program.parent().expect("folder").to_path_buf()
}

fn note(name: &str, text: &str) {
    let mut file = std::fs::File::options()
        .create(true)
        .append(true)
        .open(dir().join(name))
        .expect("note");
    writeln!(file, "{text}").expect("note");
}

/// Records the message, and ends the helper before a dialog waits for a person who is not there.
fn told(failure: &ReopenFailure) -> String {
    note("told", &format!("{} {}", failure.app, failure.tries_again));
    std::process::exit(9)
}

fn protocol() -> Protocol {
    Protocol::new(PREFIX).failure_text(told)
}

fn move_program_away() {
    let program = std::env::current_exe().expect("program");
    std::fs::rename(&program, program.with_extension("away")).expect("move the program away");
}

/// The first copy, once it is open.
fn restart(app: &AppHandle<Wry>, case: &str) {
    if case == "no-helper" {
        move_program_away();
    }
    let answer = relaunch::relaunch_self(app, &protocol(), "test", None);
    let denied = cfg!(windows)
        && matches!(&answer, Err(error) if error.contains("does not allow breakaway"));
    if denied || case.ends_with("helper") {
        assert!(answer.is_err(), "{answer:?}");
        // Still open well after an exit would have ended it.
        std::thread::sleep(Duration::from_secs(2));
        let handle = app.clone();
        app.run_on_main_thread(move || {
            note("stayed", if denied { "denied" } else { "open" });
            handle.exit(0);
        })
        .expect("the app still runs");
    } else {
        assert_eq!(answer, Ok(()));
    }
}

fn app(setup: &str) {
    let (case, id) = setup.split_once(' ').expect("case and id");
    let case = case.to_owned();
    let first = !dir().join("first").exists();
    let shell = Shell::builder(id)
        .never_show(true)
        .state_dir(dir().join("state"));
    let shell = match case.as_str() {
        "drain" | "drain-dead-helper" => shell.quit_drain_bound(Duration::from_secs(2)),
        _ => shell,
    };
    let mut context = mock_context::<Wry, _>(noop_assets());
    context.config_mut().identifier = format!("app.rightkit.{id}");
    let app = tauri::Builder::default()
        .plugin(shell.build().lifecycle_plugin())
        .build(context)
        .expect("app");
    // No Dock icon, no menu bar and never the front app: the person is working.
    #[cfg(target_os = "macos")]
    let app = {
        let mut app = app;
        app.set_activation_policy(tauri::ActivationPolicy::Prohibited);
        app
    };
    WebviewWindowBuilder::new(&app, "main", WebviewUrl::App("index.html".into()))
        .visible(false)
        .focused(false)
        .data_directory(dir().join("webview"))
        .build()
        .expect("window");
    app.run(move |app, event| {
        if !matches!(event, RunEvent::Ready) {
            return;
        }
        if !first {
            note("second", "open");
            app.exit(0);
            return;
        }
        note("first", "open");
        let (app, case) = (app.clone(), case.clone());
        std::thread::spawn(move || {
            let run = std::panic::AssertUnwindSafe(|| restart(&app, &case));
            if std::panic::catch_unwind(run).is_err() {
                std::process::exit(101);
            }
        });
    });
}

fn wait_for(path: &Path) -> Result<String, String> {
    let end = Instant::now() + DEADLINE;
    while !path.exists() {
        if Instant::now() > end {
            return Err(format!("no {}", path.display()));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_secs(1)); // a second copy or message would be a fault
    std::fs::read_to_string(path).map_err(|e| e.to_string())
}

/// `false`: this job lets no program start a detached one, so there was no restart to see.
fn run_case(case: &str) -> Result<bool, String> {
    let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let dir = temp.path();
    let program = dir.join(if cfg!(windows) { "rk.exe" } else { "rk" });
    std::fs::copy(std::env::current_exe().unwrap(), &program).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(SETUP), format!("{case} rk-relaunch-{case}"))
        .map_err(|e| e.to_string())?;
    let mut first = std::process::Command::new(&program)
        .spawn()
        .map_err(|e| e.to_string())?;
    let end = Instant::now() + DEADLINE;
    let status = loop {
        match first.try_wait().map_err(|e| e.to_string())? {
            Some(status) => break status,
            None if Instant::now() > end => {
                let _ = first.kill();
                let _ = first.wait();
                return Err("the first copy did not end".into());
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    if !status.success() {
        return Err(format!("the first copy ended with {status}"));
    }
    if std::fs::read_to_string(dir.join("stayed")).is_ok_and(|text| text == "denied\n") {
        return Ok(false);
    }
    let (file, expected) = match case {
        "no-helper" | "dead-helper" | "drain-dead-helper" => ("stayed", "open\n"),
        "gone" => ("told", "rk true\n"),
        _ => ("second", "open\n"),
    };
    let seen = wait_for(&dir.join(file))?;
    if seen != expected {
        return Err(format!("{file}: {seen:?}"));
    }
    if file != "second" && dir.join("second").exists() {
        return Err("a second copy opened".into());
    }
    Ok(true)
}

fn main() {
    let setup = std::fs::read_to_string(dir().join(SETUP)).ok();
    if std::env::args().any(|arg| arg.starts_with(PREFIX)) {
        match setup.as_deref().and_then(|setup| setup.split(' ').next()) {
            Some("dead-helper" | "drain-dead-helper") => std::process::exit(3),
            Some("gone") => move_program_away(),
            _ => {}
        }
    }
    if let Some(code) = relaunch::dispatch(&protocol()) {
        std::process::exit(code);
    }
    if let Some(setup) = setup {
        return app(&setup);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--list") {
        if !args.iter().any(|a| a == "--ignored") {
            println!("{NAME}: test");
        }
        return;
    }
    if !cfg!(any(target_os = "macos", windows)) {
        println!("test {NAME} ... ignored, there is no relaunch on this system");
        return;
    }
    let runs = CASES.map(|case| (case, std::thread::spawn(move || run_case(case))));
    let (mut failed, mut skipped) = (false, false);
    for (case, run) in runs {
        let result = run.join().unwrap_or_else(|_| Err("panicked".into()));
        match result {
            Ok(true) => println!("{case}: ok"),
            Ok(false) => {
                skipped = true;
                println!("{case}: SKIP, this job permits no detached start; the app stayed open");
            }
            Err(error) => {
                failed = true;
                println!("{case}: FAILED, {error}");
            }
        }
    }
    let outcome = match (failed, skipped) {
        (true, _) => "FAILED",
        (false, true) => "ignored, the restart was not seen",
        (false, false) => "ok",
    };
    println!("test {NAME} ... {outcome}");
    std::process::exit(if failed { 101 } else { 0 });
}
