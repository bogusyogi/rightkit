#![cfg(unix)]

use rightkit_memory_client::backend::{BindingState, MembraneHandle};
use rightkit_memory_client::membrane::LocatorRoots;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

fn populated_root(name: &str) -> PathBuf {
    let helpers = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("refusal-roots")
        .join(name);
    let _ = std::fs::remove_dir_all(&helpers);
    std::fs::create_dir_all(helpers.join("current/bin")).expect("create helpers");
    let binary = helpers.join("current/bin/membrane");
    std::fs::write(&binary, "#!/bin/sh\nexit 1\n").expect("write payload");
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    helpers
}

fn bind(helpers: &Path) -> (MembraneHandle, u64) {
    MembraneHandle::use_locator_roots(LocatorRoots {
        membrane_state: Some(helpers.join("state")),
        ..LocatorRoots::default()
    });
    let handle = MembraneHandle::refresh();
    (handle, MembraneHandle::epoch())
}

#[test]
fn two_populated_roots_refused_with_the_same_text_are_two_bindings() {
    let first_root = populated_root("first");
    let second_root = populated_root("second");

    let (first, first_epoch) = bind(&first_root);
    assert_eq!(first.binding_state(), BindingState::Refused);
    let first_reason = first.off_reason().expect("a refusal reason");

    let (second, second_epoch) = bind(&second_root);
    assert_eq!(second.binding_state(), BindingState::Refused);
    let second_reason = second.off_reason().expect("a refusal reason");

    assert_eq!(
        first_reason, second_reason,
        "the two roots fail with identical refusal text"
    );
    assert!(
        second_epoch > first_epoch,
        "a different root replaces the handle, so the epoch rises"
    );
    let (shared, shared_epoch) = MembraneHandle::shared_with_epoch();
    assert_eq!(shared_epoch, second_epoch);
    assert_eq!(shared.binding_state(), BindingState::Refused);

    let again = MembraneHandle::refresh();
    assert_eq!(again.binding_state(), BindingState::Refused);
    assert_eq!(
        MembraneHandle::epoch(),
        second_epoch,
        "the same root with the same refusal keeps its epoch"
    );
}
