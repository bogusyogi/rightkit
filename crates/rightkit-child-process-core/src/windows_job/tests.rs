#![cfg(windows)]

use super::*;
use std::os::windows::process::CommandExt;
use windows::Win32::System::JobObjects::{JOB_OBJECT_LIMIT, JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK};

fn limit_flags(job: &WindowsJob) -> JOB_OBJECT_LIMIT {
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    unsafe {
        QueryInformationJobObject(
            Some(job.handle),
            JobObjectExtendedLimitInformation,
            (&mut limits as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            None,
        )
    }
    .unwrap();
    limits.BasicLimitInformation.LimitFlags
}

fn has(flags: JOB_OBJECT_LIMIT, flag: JOB_OBJECT_LIMIT) -> bool {
    flags.0 & flag.0 != 0
}

/// Breakaway is off unless the caller asks for it, and silent breakaway is never granted.
#[test]
fn default_job_allows_no_breakaway() {
    let flags = limit_flags(&WindowsJob::builder().build().unwrap());
    assert!(has(flags, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE));
    assert!(!has(flags, JOB_OBJECT_LIMIT_BREAKAWAY_OK));
    assert!(!has(flags, JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK));
}

#[test]
fn explicit_breakaway_sets_only_breakaway_ok() {
    let flags = limit_flags(&WindowsJob::builder().allow_breakaway(true).build().unwrap());
    assert!(has(flags, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE));
    assert!(has(flags, JOB_OBJECT_LIMIT_BREAKAWAY_OK));
    assert!(!has(flags, JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK));
}

#[test]
fn breakaway_keeps_the_other_limits() {
    let job = WindowsJob::builder()
        .allow_breakaway(true)
        .active_process_limit(8)
        .job_memory_limit(1 << 30)
        .build()
        .unwrap();
    let flags = limit_flags(&job);
    assert!(has(flags, JOB_OBJECT_LIMIT_ACTIVE_PROCESS));
    assert!(has(flags, JOB_OBJECT_LIMIT_JOB_MEMORY));
    assert!(has(flags, JOB_OBJECT_LIMIT_BREAKAWAY_OK));
}

// ---- Pid enumeration (ADR-0001 W2-0, Sage condition C7) ----
//
// The helper is this test binary run again: a child assigned to the job under test, which
// waits for a gate file (so the assignment is always made before it creates anything), then
// asks Windows for a grandchild with or without `CREATE_BREAKAWAY_FROM_JOB` and reports what
// happened.

const HELPER_ENV: &str = "RIGHTKIT_JOB_PIDS_HELPER";

/// Not a test by itself: it does nothing unless `RIGHTKIT_JOB_PIDS_HELPER` is set, which only
/// `run_helper` does. Value: `<mode>|<gate file>|<out file>`; mode is `breakaway` or
/// `contained`.
#[test]
fn job_pids_helper_child() {
    use std::process::{Command, Stdio};

    let Ok(spec) = std::env::var(HELPER_ENV) else {
        return;
    };
    let mut parts = spec.splitn(3, '|');
    let mode = parts.next().unwrap().to_owned();
    let gate = std::path::PathBuf::from(parts.next().unwrap());
    let out = std::path::PathBuf::from(parts.next().unwrap());
    let deadline = Instant::now() + Duration::from_secs(20);
    while !gate.exists() {
        assert!(Instant::now() < deadline, "gate file was not created");
        thread::sleep(Duration::from_millis(20));
    }
    let mut command = Command::new("powershell.exe");
    command
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"])
        .arg("Start-Sleep -Seconds 60")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if mode == "breakaway" {
        command.creation_flags(crate::CREATE_BREAKAWAY_FROM_JOB);
    }
    let report = match command.spawn() {
        Ok(child) => format!("pid:{}", child.id()),
        Err(error) => format!("err:{}", error.raw_os_error().unwrap_or(-1)),
    };
    let tmp = out.with_extension("tmp");
    std::fs::write(&tmp, report).unwrap();
    std::fs::rename(&tmp, &out).unwrap();
    // Stay alive until the parent has looked, so a dying helper cannot be what ends the
    // grandchild; the parent terminates the job long before this ends.
    thread::sleep(Duration::from_secs(20));
}

/// Starts the helper, assigns it to `job`, opens the gate and returns what it reported and
/// the helper child. The helper is in the (kill-on-close) job at once, so a panic between
/// spawn and return cannot leave it running past the job's drop.
fn run_helper(job: &WindowsJob, mode: &str, dir: &std::path::Path) -> (String, Child) {
    use std::process::{Command, Stdio};

    let gate = dir.join(format!("{mode}.gate"));
    let out = dir.join(format!("{mode}.out"));
    let _ = std::fs::remove_file(&gate);
    let _ = std::fs::remove_file(&out);
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "windows_job::tests::job_pids_helper_child",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(
            HELPER_ENV,
            format!("{mode}|{}|{}", gate.display(), out.display()),
        )
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    job.assign_child(&child).unwrap();
    std::fs::write(&gate, "go").unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let report = loop {
        if let Ok(text) = std::fs::read_to_string(&out) {
            break Some(text);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        thread::sleep(Duration::from_millis(20));
    };
    (report.expect("helper reported nothing"), child)
}

fn scratch_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("rightkit-job-pids-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn an_empty_job_lists_no_process_ids() {
    let job = WindowsJob::builder().build().unwrap();
    assert!(job.process_ids().unwrap().is_empty());
    assert!(job.process_ids_from(1).unwrap().is_empty());
}

/// Sage C7 (1): with breakaway denied, a `CREATE_BREAKAWAY_FROM_JOB` spawn from inside the
/// job fails with `ERROR_ACCESS_DENIED` (5) and the child never exists, so the job's pid
/// list is exactly the helper and no process id was created for the refused spawn.
#[test]
fn a_breakaway_spawn_in_a_no_breakaway_job_fails_with_access_denied_and_creates_nothing() {
    let dir = scratch_dir("denied");
    let job = WindowsJob::builder()
        .allow_breakaway(false)
        .build()
        .unwrap();
    let (report, mut helper) = run_helper(&job, "breakaway", &dir);
    assert_eq!(
        report, "err:5",
        "the job must refuse CREATE_BREAKAWAY_FROM_JOB"
    );
    assert_eq!(
        job.process_ids().unwrap(),
        vec![helper.id()],
        "the refused spawn must leave only the helper in the job"
    );
    job.terminate().unwrap();
    let _ = helper.wait();
    assert!(job.wait_empty(Duration::from_secs(5)).unwrap());
    assert!(job.process_ids().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Sage C7 (2): the pid list holds every live member, a grandchild of the process the caller
/// assigned included (the grandchild joined the job by inheritance, not by assignment). A
/// one-slot first buffer must give the same answer through the growth path. After the job is
/// terminated the list is empty.
#[test]
fn process_ids_lists_every_live_member_including_a_grandchild() {
    let dir = scratch_dir("members");
    let job = WindowsJob::builder().build().unwrap();
    let (report, mut helper) = run_helper(&job, "contained", &dir);
    let grandchild: u32 = report
        .strip_prefix("pid:")
        .unwrap_or_else(|| panic!("helper did not create a process: {report}"))
        .parse()
        .unwrap();
    for ids in [job.process_ids().unwrap(), job.process_ids_from(1).unwrap()] {
        assert!(ids.contains(&helper.id()), "helper missing from {ids:?}");
        assert!(ids.contains(&grandchild), "grandchild missing from {ids:?}");
        assert!(ids.len() >= 2, "{ids:?}");
    }
    assert!(job.active_process_count().unwrap() as usize >= 2);
    job.terminate().unwrap();
    let _ = helper.wait();
    assert!(job.wait_empty(Duration::from_secs(5)).unwrap());
    assert!(job.process_ids().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}
