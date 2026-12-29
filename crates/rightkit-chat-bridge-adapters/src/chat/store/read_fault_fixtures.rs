//! The scratch store and messages the read-fault and retry tests share, here and in the facade.
use crate::chat::envelope::{Envelope, Sender, Target};
use crate::chat::store::{Delivery, Store};
use std::fs;
use std::path::PathBuf;

/// A store in a temporary folder of its own, removed on drop (after a failure too).
pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new(name: &str) -> (Scratch, Store) {
        let dir = std::env::temp_dir().join(format!("chat-reads-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("chat")).expect("temp store");
        let store = Store::new(&dir);
        (Scratch(dir), store)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn message() -> Envelope {
    Envelope::new(
        Sender {
            device: "there".to_string(),
            session: "s-1".to_string(),
            name: "chat on there".to_string(),
            harness: String::new(),
            device_id: String::new(),
        },
        Target {
            device: "here".to_string(),
            session: "s-2".to_string(),
        },
        "hello",
    )
    .expect("envelope")
}

/// Leave `env` in the record of chat `s-2` as in progress in a process that is gone.
pub fn abandoned(store: &Store, env: &Envelope) {
    assert_eq!(
        store.begin_delivery("s-2", env).expect("claim"),
        Delivery::New
    );
    // No process has this pid.
    let path = store.delivered_path("s-2");
    let text = fs::read_to_string(&path).expect("record").replace(
        &format!("\"pid\":{}", std::process::id()),
        "\"pid\":2147483646",
    );
    fs::write(&path, text).expect("record");
}
