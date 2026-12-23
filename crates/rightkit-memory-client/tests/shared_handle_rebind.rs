use rightkit_memory_client::backend::{BindingState, MembraneHandle};
use rightkit_memory_client::membrane::LocatorRoots;

#[test]
fn an_unchanged_binding_keeps_its_epoch_across_refresh() {
    // No folders: the real, installed Membrane is neither read nor started.
    MembraneHandle::use_locator_roots(LocatorRoots::default());
    let (_, first) = MembraneHandle::shared_with_epoch();
    assert!(first > 0);
    let refreshed = MembraneHandle::refresh();
    assert_eq!(MembraneHandle::epoch(), first);
    assert_eq!(MembraneHandle::epoch(), first);
    let state = refreshed.binding_state();
    assert_eq!(refreshed.is_off(), state == BindingState::Unbound);
    assert_eq!(refreshed.refusal().is_some(), state != BindingState::Bound);
}
