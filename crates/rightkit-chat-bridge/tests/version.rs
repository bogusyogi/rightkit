#[test]
fn bridge_version_is_this_crates_version() {
    assert_eq!(
        rightkit_chat_bridge::chat::brand::BRIDGE_VERSION,
        env!("CARGO_PKG_VERSION")
    );
}
