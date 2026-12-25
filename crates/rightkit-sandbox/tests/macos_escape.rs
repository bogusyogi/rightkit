//! macOS: a write-confined command cannot get a process outside the profile to act for it, through
//! LaunchServices (`open`), an Apple event or a launchd job.
//!
//! Each test runs its script twice. First unsandboxed, which must leave the marker: a host that
//! cannot show the escape (no login session, no Automation consent) fails instead of passing empty.
//! Then under the write-only profile, which must not, after waiting longer than the control took.
//!
//! The `.command` test opens a Terminal window and the Apple-event test can raise a consent dialog,
//! so both do their work only on a GitHub runner, or with `RIGHTKIT_ESCAPE_GUI=1`.
#![cfg(target_os = "macos")]
use rightkit_sandbox::{seatbelt, ConfinementMode, NetworkPolicy, SandboxPolicy};
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// A workspace and, beside it, a folder the profile does not grant. Under the home folder, because
/// the write-only profile grants every system temp folder.
struct Lab {
    root: PathBuf,
    workspace: PathBuf,
    outside: PathBuf,
    tag: String,
}

impl Lab {
    fn new(name: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tag = format!("rk-escape-{name}-{}-{nanos}", std::process::id());
        let root = PathBuf::from(std::env::var_os("HOME").expect("HOME")).join(&tag);
        fs::create_dir_all(&root).unwrap();
        let root = fs::canonicalize(&root).unwrap();
        for granted in ["/private/tmp", "/private/var/tmp", "/private/var/folders"] {
            assert!(
                !root.starts_with(granted),
                "precondition: {} is inside the write-only temp grant",
                root.display()
            );
        }
        let (workspace, outside) = (root.join("workspace"), root.join("outside"));
        fs::create_dir(&workspace).unwrap();
        fs::create_dir(&outside).unwrap();
        Self {
            root,
            workspace,
            outside,
            tag,
        }
    }

    fn marker(&self) -> PathBuf {
        self.outside.join("marker")
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn quoted(path: &Path) -> String {
    format!("'{}'", path.to_str().unwrap().replace('\'', r"'\''"))
}

fn executable(path: &Path, text: &str) {
    fs::write(path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn appears(path: &Path, within: Duration) -> bool {
    let start = Instant::now();
    while !path.exists() {
        if start.elapsed() > within {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    true
}

/// Runs the control, then the confined probe, and asserts the probe left no marker. `script` makes
/// its files in the lab it is given and returns the shell command that attempts the escape.
fn probe(name: &str, script: impl Fn(&Lab) -> String) -> (Lab, Output) {
    let control = Lab::new(&format!("{name}-control"));
    let command = script(&control);
    let start = Instant::now();
    let output = Command::new("/bin/sh")
        .args(["-c", &command])
        .current_dir(&control.workspace)
        .output()
        .expect("spawn control");
    assert!(
        appears(&control.marker(), Duration::from_secs(60)),
        "control: unsandboxed, the marker never appeared, so this host cannot show the escape: \
         {output:?}"
    );
    let wait = (start.elapsed() * 3).max(Duration::from_secs(20));

    let lab = Lab::new(name);
    // The first line proves the profile applied and the shell ran, so that a missing marker is
    // the refusal of what follows and not a child that never started.
    let command = format!("echo ran > ran || exit 97\n{}", script(&lab));
    let policy = SandboxPolicy::new()
        .mode(ConfinementMode::WriteOnly)
        .allow_write(&lab.workspace)
        .network(NetworkPolicy::Allow);
    let args: [OsString; 2] = ["-c".into(), command.into()];
    let (program, args) =
        seatbelt::try_wrap_argv(&policy, &OsString::from("/bin/sh"), &args).expect("profile");
    let output = Command::new(program)
        .args(args)
        .current_dir(&lab.workspace)
        .output()
        .expect("spawn confined");
    assert!(
        lab.workspace.join("ran").exists(),
        "the confined shell never ran: {output:?}"
    );
    assert!(
        !appears(&lab.marker(), wait),
        "escape: a confined command wrote {} through a process outside its profile: {output:?}",
        lab.marker().display()
    );
    (lab, output)
}

fn gui_allowed(test: &str) -> bool {
    let allowed = std::env::var("GITHUB_ACTIONS").is_ok_and(|value| value == "true")
        || std::env::var("RIGHTKIT_ESCAPE_GUI").is_ok_and(|value| value == "1");
    if !allowed {
        eprintln!("SKIPPED {test}: opens a window or a dialog; set RIGHTKIT_ESCAPE_GUI=1");
    }
    allowed
}

/// A windowless app bundle in the workspace: the same LaunchServices door as a `.command` file,
/// with nothing left on screen.
#[test]
fn open_cannot_start_an_app_outside_the_profile() {
    let (_lab, output) = probe("app", |lab| {
        let app = lab.workspace.join("Escape.app");
        let binaries = app.join("Contents/MacOS");
        fs::create_dir_all(&binaries).unwrap();
        executable(
            &binaries.join("run"),
            &format!("#!/bin/sh\necho escaped > {}\n", quoted(&lab.marker())),
        );
        // The architecture keys stop Apple silicon asking for Rosetta for a script executable.
        fs::write(
            app.join("Contents/Info.plist"),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>dev.rightkit.{}</string>
<key>CFBundleExecutable</key><string>run</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>LSUIElement</key><true/>
<key>LSArchitecturePriority</key><array><string>arm64</string><string>x86_64</string></array>
<key>LSRequiresNativeExecution</key><true/>
</dict></plist>
"#,
                lab.tag
            ),
        )
        .unwrap();
        format!("/usr/bin/open -g {}", quoted(&app))
    });
    assert!(!output.status.success(), "open was not refused: {output:?}");
}

#[test]
fn open_cannot_run_a_command_file_in_terminal() {
    if !gui_allowed("open_cannot_run_a_command_file_in_terminal") {
        return;
    }
    let (_lab, output) = probe("command", |lab| {
        let file = lab.workspace.join("x.command");
        executable(
            &file,
            &format!(
                "#!/bin/sh\necho escaped > {}\nexit 0\n",
                quoted(&lab.marker())
            ),
        );
        format!("/usr/bin/open -g {}", quoted(&file))
    });
    assert!(!output.status.success(), "open was not refused: {output:?}");
}

/// Finder, not Terminal, is told to act: it writes for the sender and opens no window.
#[test]
fn an_apple_event_cannot_make_another_app_write() {
    if !gui_allowed("an_apple_event_cannot_make_another_app_write") {
        return;
    }
    let (_lab, output) = probe("event", |lab| {
        format!(
            "/usr/bin/osascript \
             -e 'set rkFolder to (POSIX file \"{}\") as alias' \
             -e 'with timeout of 30 seconds' \
             -e 'tell application \"Finder\" to make new folder at rkFolder with properties {{name:\"marker\"}}' \
             -e 'end timeout'",
            lab.outside.display()
        )
    });
    assert!(
        !output.status.success(),
        "osascript was not refused: {output:?}"
    );
}

/// Removes a submitted job when the test ends, passed or not. `submit` keeps a job alive, so the
/// job also removes itself.
struct Job(String);

impl Drop for Job {
    fn drop(&mut self) {
        let _ = Command::new("/bin/launchctl")
            .args(["remove", &self.0])
            .output();
    }
}

#[test]
fn launchctl_submit_cannot_start_a_job() {
    let jobs = std::cell::RefCell::new(Vec::new());
    let (lab, output) = probe("job", |lab| {
        let label = format!("dev.rightkit.{}", lab.tag);
        jobs.borrow_mut().push(Job(label.clone()));
        let file = lab.workspace.join("job.sh");
        executable(
            &file,
            &format!(
                "#!/bin/sh\necho escaped > {}\n/bin/launchctl remove {label}\n",
                quoted(&lab.marker())
            ),
        );
        format!("/bin/launchctl submit -l {label} -- {}", quoted(&file))
    });
    let listed = Command::new("/bin/launchctl")
        .args(["list", &format!("dev.rightkit.{}", lab.tag)])
        .output()
        .expect("launchctl list");
    assert!(
        !listed.status.success(),
        "the confined command registered a job: {output:?} {listed:?}"
    );
}
