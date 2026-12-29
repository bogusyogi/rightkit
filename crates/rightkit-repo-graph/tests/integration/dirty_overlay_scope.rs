//! A secret or `.blueprintignore` excluded file stays out of every working-tree read.

use std::fs;
use std::path::Path;

use rightkit_repo_graph::{
    dirty_files, freshness_observation, git_source_observation, live_overlay,
};

fn write(root: &Path, path: &str, text: &str) {
    let target = root.join(path);
    fs::create_dir_all(target.parent().expect("parent")).expect("create directory");
    fs::write(target, text).expect("write file");
}

fn git(root: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["-c", "user.name=rk", "-c", "user.email=rk@example.invalid"])
        .args(args)
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

#[test]
fn excluded_files_stay_out_of_the_dirty_overlay() {
    if !crate::alone(concat!(
        module_path!(),
        "::excluded_files_stay_out_of_the_dirty_overlay"
    )) {
        return;
    }
    let root = std::env::temp_dir().join(format!("rk-overlay-scope-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("scratch dir");
    git(&root, &["init", "-q"]);
    write(&root, ".blueprintignore", "evidence/\n");
    write(&root, "evidence/run.json", "{\"value\": 1}\n");
    write(&root, "src/lib.rs", "pub fn one() {}\n");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "seed"]);
    write(
        &root,
        "evidence/run.json",
        "{\"value\": \"excluded-marker\"}\n",
    );
    write(&root, "src/lib.rs", "pub fn two() {}\n");
    write(&root, ".env", "VALUE=one\n");

    for overlay in [
        dirty_files::produce(&root, 4000, 25),
        live_overlay::query_overlay(&root),
    ] {
        let text = overlay.to_string();
        assert!(text.contains("src/lib.rs"), "{text}");
        assert!(!text.contains("excluded-marker"), "{text}");
        assert!(!text.contains("evidence/run.json"), "{text}");
    }
    let summary = dirty_files::working_tree_summary(&root);
    assert_eq!(summary["dirtyTracked"], serde_json::json!(["src/lib.rs"]));
    assert_eq!(summary["untracked"], serde_json::json!([]));

    let observed = freshness_observation::observe_repository_freshness(&root, None);
    let paths: Vec<&str> = observed.entries.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths, ["src/lib.rs"]);

    // Withheld content is not part of the fingerprint; source content is.
    let fingerprint = || {
        git_source_observation::git_source_observation_at(&root)
            .expect("observation")
            .status_digest
    };
    let before = fingerprint();
    write(&root, ".env", "VALUE=two\n");
    write(&root, "evidence/run.json", "{\"value\": 3}\n");
    assert_eq!(fingerprint(), before);
    write(&root, "src/lib.rs", "pub fn three() {}\n");
    assert_ne!(fingerprint(), before);
    let _ = fs::remove_dir_all(&root);
}
