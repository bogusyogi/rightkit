//! M22 conformance: the control-method list asserted against the QA crate's dispatch table so
//! the seven newer methods cannot drift.

use std::path::PathBuf;

use rightkit_agent_tools::*;

const SEVEN: [&str; 7] = [
    "pointer",
    "set_viewport",
    "focus",
    "lease_acquire",
    "lease_release",
    "lease_reconcile",
    "lease_status",
];

/// `"name",` rows of the QA server's `METHODS` array, in order.
fn qa_methods(source: &str) -> Vec<String> {
    let start = source
        .find("pub const METHODS")
        .expect("QA METHODS table not found");
    let rest = &source[start..];
    let open = rest.find('[').unwrap();
    let close = rest.find("];").unwrap();
    rest[open..close]
        .lines()
        .filter_map(|line| {
            let t = line.trim().strip_prefix('"')?;
            t.strip_suffix("\",").map(str::to_string)
        })
        .collect()
}

#[test]
fn control_methods_match_the_qa_dispatch_table() {
    for m in SEVEN {
        assert!(CONTROL_METHODS.contains(&m), "{m}");
    }
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../rightkit-qa/src/embedded/mod.rs");
    let Ok(source) = std::fs::read_to_string(&path) else {
        eprintln!("rightkit-qa source not found at {path:?}; skipping the drift check");
        return;
    };
    let qa = qa_methods(&source);
    assert!(qa.len() >= 21, "parsed only {} QA methods", qa.len());
    assert_eq!(
        qa.iter().map(String::as_str).collect::<Vec<_>>(),
        CONTROL_METHODS.to_vec(),
        "control methods drifted from QA METHODS"
    );
}
