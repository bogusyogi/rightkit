use rightkit_fsindex::Index;

/// True when no subtree re-list is pending or running and no full rescan is wanted or
/// running. Call after `flush()`, which makes the worker apply everything delivered so far.
pub fn settled(idx: &Index) -> bool {
    let st = idx.status();
    st.relists_pending == 0 && !st.rescan_pending
}
