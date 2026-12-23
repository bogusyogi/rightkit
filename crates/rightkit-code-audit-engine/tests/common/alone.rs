// A test that has to poison the environment runs alone in a child of its own test binary, so no
// parallel test sees the change.
const CHILD: &str = "RIGHTKIT_TEST_ALONE";

/// `true` in the child, where the body runs. In the parent: runs `test` in the child, `false`.
pub fn in_child(test: &str) -> bool {
    if std::env::var_os(CHILD).is_some() {
        return true;
    }
    let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([test, "--exact", "--nocapture"])
        .env(CHILD, "1")
        .output()
        .expect("run the child test");
    let report = String::from_utf8_lossy(&output.stdout);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{report}{errors}");
    assert!(
        report.contains("1 passed"),
        "the child ran no test: {report}"
    );
    false
}
