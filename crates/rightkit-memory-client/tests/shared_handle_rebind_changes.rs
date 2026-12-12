#![cfg(target_os = "macos")]

use rightkit_memory_client::backend::{BindingState, MembraneHandle};
use rightkit_memory_client::membrane::LocatorRoots;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

#[test]
fn a_changed_binding_rebinds_on_refresh_and_raises_the_epoch_without_a_restart() {
    let home = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("rebind-home");
    let _ = std::fs::remove_dir_all(&home);
    let helpers = home.join("Applications/Pulse.app/Contents/Helpers");
    std::fs::create_dir_all(&helpers).expect("create helpers");
    MembraneHandle::use_locator_roots(LocatorRoots {
        membrane_state: None,
        pulse_helpers: vec![helpers.clone()],
        shared_runtime: None,
    });

    let first = MembraneHandle::refresh();
    let first_epoch = MembraneHandle::epoch();
    assert_eq!(first.binding_state(), BindingState::Unbound);
    assert!(first.is_off());

    let binary = helpers.join("membrane");
    std::fs::write(&binary, "#!/bin/sh\nexit 1\n").expect("write payload");
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).expect("chmod");

    let second = MembraneHandle::refresh();
    let second_epoch = MembraneHandle::epoch();
    assert!(
        second_epoch > first_epoch,
        "a new candidate raises the epoch"
    );
    assert!(!second.is_off());
    assert_ne!(second.binding_state(), BindingState::Unbound);
    let (shared, shared_epoch) = MembraneHandle::shared_with_epoch();
    assert_eq!(shared_epoch, second_epoch);
    assert!(!shared.is_off(), "the shared handle uses the new binding");

    std::fs::remove_file(&binary).expect("remove payload");

    let third = MembraneHandle::refresh();
    assert!(
        MembraneHandle::epoch() > second_epoch,
        "losing the payload raises the epoch"
    );
    assert_eq!(third.binding_state(), BindingState::Unbound);
    assert!(MembraneHandle::shared().is_off());

    std::fs::write(&binary, "#!/bin/sh\nexit 1\n").expect("write payload");
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let refused = MembraneHandle::refresh();
    assert_eq!(refused.binding_state(), BindingState::Refused);
    let refused_reason = refused.off_reason().expect("a refusal reason");
    assert!(
        refused_reason.contains("the code signature check failed (exit status: 1)"),
        "an unsigned payload fails the signature check: {refused_reason}"
    );
    let refused_epoch = MembraneHandle::epoch();

    let replacement = helpers.join("membrane.next");
    std::fs::copy("/usr/bin/true", &replacement).expect("copy an Apple-signed binary");
    std::fs::set_permissions(&replacement, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    std::fs::rename(&replacement, &binary).expect("replace at the same path");

    let replaced = MembraneHandle::refresh();
    assert_eq!(replaced.binding_state(), BindingState::Refused);
    let replaced_reason = replaced.off_reason().expect("a refusal reason");
    assert!(
        replaced_reason.contains("the code signature check failed (exit status: 3)"),
        "a signed payload of another team fails the team requirement: {replaced_reason}"
    );
    assert_ne!(
        replaced_reason, refused_reason,
        "a payload replaced at the same path is verified again"
    );
    assert!(
        MembraneHandle::epoch() > refused_epoch,
        "the changed refusal raises the epoch"
    );
}
