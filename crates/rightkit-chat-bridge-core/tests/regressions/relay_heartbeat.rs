//! The relay heartbeat is asked for every two seconds and written far less often.

use rightkit_chat_bridge_core::chat::store::Store;

#[test]
fn an_unchanged_heartbeat_is_not_rewritten_on_every_tick() {
    let dir = std::env::temp_dir().join(format!("rk-relay-beat-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch");
    let store = Store::at_chat_folder(&dir);
    let path = store.relay_path();
    store.write_relay_status("here").expect("first beat");
    // Anything written from now on would replace this.
    std::fs::write(&path, "untouched").expect("mark");
    for _ in 0..5 {
        store.write_relay_status("here").expect("next tick");
    }
    assert_eq!(
        std::fs::read_to_string(&path).expect("beat"),
        "untouched",
        "every tick rewrote the heartbeat"
    );
    // A new name is news and is written at once.
    store.write_relay_status("renamed").expect("new name");
    assert_ne!(std::fs::read_to_string(&path).expect("beat"), "untouched");
    let _ = std::fs::remove_dir_all(&dir);
}
