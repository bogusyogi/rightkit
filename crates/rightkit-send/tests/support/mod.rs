//! A real loopback `Service` in a scratch folder.

use rightkit_send::{Config, Identity, Policy, Service};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new() -> Scratch {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "rightkit-send-commands-e2e-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).expect("create scratch");
        Scratch(root)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn config(root: &Path) -> Config {
    let save_dir = root.join("save");
    std::fs::create_dir_all(&save_dir).expect("create save dir");
    Config {
        product_name: "rightkit-send-e2e".into(),
        alias: "e2e".into(),
        port: 0,
        device_type: "headless".into(),
        device_model: String::new(),
        save_dir,
        trust_path: root.join("trust.json"),
        user_agent: "rightkit-send-e2e".into(),
        quarantine_agent: "rightkit-send-e2e".into(),
        temp_suffix: ".part".into(),
        log_prefix: "e2e:".into(),
        policy: Policy::default(),
    }
}

pub fn start(root: &Path, identity: &Identity) -> Service {
    Service::start_loopback(config(root), identity.clone(), Arc::new(|_| {}))
        .expect("service starts")
}
