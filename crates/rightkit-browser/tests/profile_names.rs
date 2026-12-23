//! Which private copy a browser profile gets. A shared copy hands one profile the sign-ins of another.

use std::path::Path;

use rightkit_browser::{
    imported_profile_name, purge_imported_profile, BrowserKind, UserConsentReceipt,
};

fn consent(browser: BrowserKind, profile: &str) -> UserConsentReceipt {
    UserConsentReceipt::new("consent-1", browser, profile, None, 1).unwrap()
}

/// A copy as an import leaves it: a folder with the record of what was imported.
fn copy_of(root: &Path, name: &str, profile: &str) {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let record = serde_json::json!({ "consent_id": "consent-0", "browser": "chrome", "source_profile": profile });
    std::fs::write(dir.join(".rightkit-import.json"), record.to_string()).unwrap();
}

#[test]
fn profiles_that_are_spelled_alike_never_share_a_copy() {
    let root = tempfile::tempdir().unwrap();
    let profiles = ["Work 1", "Work-1", "Work_1", "Work.1", "work 1", "work-1"];
    let names: std::collections::BTreeSet<String> = profiles
        .iter()
        .map(|p| imported_profile_name(root.path(), &consent(BrowserKind::Chrome, p)))
        .collect();
    assert_eq!(names.len(), profiles.len(), "{names:?}");
    let chrome = imported_profile_name(root.path(), &consent(BrowserKind::Chrome, "Default"));
    let edge = imported_profile_name(root.path(), &consent(BrowserKind::Edge, "Default"));
    assert_ne!(chrome, edge);
    let again = imported_profile_name(root.path(), &consent(BrowserKind::Chrome, "Default"));
    assert_eq!(chrome, again, "a later start finds the same copy");
}

#[test]
fn a_copy_from_before_is_found_by_its_own_profile_only() {
    let root = tempfile::tempdir().unwrap();
    copy_of(root.path(), "user-chrome-work-1", "Work 1");
    let own = imported_profile_name(root.path(), &consent(BrowserKind::Chrome, "Work 1"));
    assert_eq!(own, "user-chrome-work-1");
    for other in ["Work-1", "work-1"] {
        let name = imported_profile_name(root.path(), &consent(BrowserKind::Chrome, other));
        assert_ne!(name, own, "{other}");
    }
    // A folder that does not say whose sign-ins it holds is nobody's.
    std::fs::write(
        root.path().join("user-chrome-work-1/.rightkit-import.json"),
        "{",
    )
    .unwrap();
    let name = imported_profile_name(root.path(), &consent(BrowserKind::Chrome, "Work 1"));
    assert_ne!(name, own);
}

#[test]
fn the_longest_profile_name_gives_a_copy_that_can_be_opened_and_deleted() {
    let root = tempfile::tempdir().unwrap();
    let (long, other) = ("p".repeat(64), format!("{}q", "p".repeat(63)));
    let name = imported_profile_name(root.path(), &consent(BrowserKind::Chromium, &long));
    let second = imported_profile_name(root.path(), &consent(BrowserKind::Chromium, &other));
    assert_ne!(name, second);
    copy_of(root.path(), &name, &long);
    purge_imported_profile(root.path(), &name).unwrap();
    assert!(!root.path().join(&name).exists());
}
