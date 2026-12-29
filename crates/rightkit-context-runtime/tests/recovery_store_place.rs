//! A pull must leave the repository it reads as it was, so its recovery store is under the state root.
use rightkit_context_runtime::{paths::state_root, push::recovery};

#[test]
fn the_recovery_store_is_not_in_the_workspace() {
    let store = recovery::default_directory();
    assert!(store.starts_with(state_root()), "{}", store.display());
    assert!(
        !store.starts_with(recovery::workspace_root()),
        "{}",
        store.display()
    );
}
