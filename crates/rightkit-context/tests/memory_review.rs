//! `memory review <verb>` against the real `membrane` binary.

mod common;

use rightkit_child_process::command_std;
use std::process::Stdio;

#[test]
fn review_verbs_reach_the_store_commands() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    common::install_binary(root);

    for verb in ["list", "due", "decide", "prepare"] {
        let mut command = command_std(common::installed_binary(root));
        common::isolate_home(&mut command, root);
        let out = command
            .env_remove(rightkit_context_runtime::paths::host_env_name("CALLER"))
            .args(["memory", "review", verb, "--help"])
            .current_dir(root)
            .stdin(Stdio::null())
            .output()
            .expect("run membrane");
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!said.contains("unsupported command"), "{verb}: {said}");
        assert!(said.contains(&format!("review-{verb}")), "{verb}: {said}");
    }
}
