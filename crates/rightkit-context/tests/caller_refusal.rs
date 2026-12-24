//! A session with a named memory caller against the real `membrane` binary.

mod common;

use rightkit_child_process::command_std;
use std::path::Path;
use std::process::Stdio;

const REFUSED: &str = "may only run memory push, search, get, list and scopes";

/// Exit code and stderr of one `membrane` run in an isolated home.
fn membrane(root: &Path, caller: Option<&str>, args: &[&str]) -> (Option<i32>, String) {
    let mut command = command_std(common::installed_binary(root));
    common::isolate_home(&mut command, root);
    let variable = rightkit_context_runtime::paths::host_env_name("CALLER");
    match caller {
        Some(caller) => command.env(variable, caller),
        None => command.env_remove(variable),
    };
    let out = command
        .args(args)
        .current_dir(root)
        .stdin(Stdio::null())
        .output()
        .expect("run membrane");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn a_named_caller_runs_only_memory_reads_and_push() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    common::install_binary(root);
    let guest = Some("guest:x");

    for args in [
        &["memory", "delete", "some-id"][..],
        &["memory", "erase", "--source", "some-source"],
        &["memory", "put"],
        &["memory", "export"],
        &["history", "erase", "--source", "some-source"],
        &["adapt", "apply", "--manifest", "manifest.json"],
        &["init", ".", "--repository", "r", "--scope", "s"],
    ] {
        let (code, stderr) = membrane(root, guest, args);
        assert_eq!(code, Some(2), "{args:?}: {stderr}");
        assert!(stderr.contains(REFUSED), "{args:?}: {stderr}");
    }
    for args in [
        &["hook", "--wire", "claude", "--event", "Stop"][..],
        &["blueprint", "hook"],
        &[
            "receipts",
            "confirm",
            "--wire",
            "claude",
            "--session",
            "s",
            "--transcript",
            "t.jsonl",
        ],
    ] {
        let (code, stderr) = membrane(root, guest, args);
        assert_eq!(code, Some(0), "{args:?}: {stderr}");
        assert!(stderr.contains(REFUSED), "{args:?}: {stderr}");
    }
    for args in [
        &["memory", "search", "text"][..],
        &["memory", "get", "some-id"],
        &["memory", "list"],
        &["memory", "scopes"],
    ] {
        let (_, stderr) = membrane(root, guest, args);
        assert!(!stderr.contains(REFUSED), "{args:?}: {stderr}");
    }

    let (code, stderr) = membrane(root, Some("nobody"), &["memory", "list"]);
    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.contains("memory caller is not"), "{stderr}");

    let (_, stderr) = membrane(root, None, &["memory", "delete", "some-id"]);
    assert!(!stderr.contains(REFUSED), "{stderr}");
}
