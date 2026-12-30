//! A command-line send reports its own result, never a neighbour's (bogusyogi/prana#1009): the real
//! supervisor publishing its real state file, two real local-network services and the real reader.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::*;
use crate::hub_client::{Hub, SendEnd, send_command};
use crate::route_choice_tests::{Host, LanOfB, Scratch, config, files_under, router, wait_for};
use crate::{Device, Identity, Policy, Seen, Service, TrustState, lock};

struct Share {
    mesh: &'static Mesh<Host>,
    home: PathBuf,
}

impl ShareHost for Share {
    type Mesh = Host;

    fn mesh(&self) -> &'static Mesh<Host> {
        self.mesh
    }
    fn text(&self, text: Text<'_>) -> String {
        match text {
            Text::NotRunning => "not running".into(),
            _ => "failed".into(),
        }
    }
    fn error_words(&self, error: &crate::Error) -> String {
        format!("{error:?}")
    }
    fn port_in_use_marker(&self) -> &'static str {
        "port in use"
    }
    fn identity_entries(&self) -> EntryNames<'static> {
        EntryNames {
            cert: "cert",
            key: "key",
        }
    }
    fn settings(&self) -> Value {
        json!({})
    }
    fn setting_keys(&self) -> SettingKeys {
        SettingKeys {
            enabled: "enabled",
            alias: "alias",
            save_folder: "saveFolder",
        }
    }
    fn config(&self, _: String, _: PathBuf) -> Config {
        config(&self.home, Policy::default())
    }
    fn home(&self) -> PathBuf {
        self.home.clone()
    }
    fn emit(&self, _: &str, _: Value) {}
    fn error(&self, _: &str, _: Value) {}
    fn line(&self, _: &str) {}
    fn finished(&self, _: &Transfer) {}
    fn settings_changed(&self) {}
    fn notifications(&self) -> Notifications {
        Notifications {
            state: "test.send-result.state",
            command: "test.send-result.command",
            control: "test.send-result.control",
        }
    }
    fn chat_load(&self) {}
    fn chat_sync(&self) {}
    fn chat_start(&self) {}
    fn chat_state(&self) -> Value {
        Value::Null
    }
    fn control_requested(&self) {}
}

#[test]
fn another_sends_failure_never_answers_for_this_send() {
    let _turn = lock(&crate::owner_standing_tests::SERVICES);
    let scratch = Scratch::new();
    let (a_home, b_home) = (scratch.0.join("a"), scratch.0.join("b"));
    std::fs::create_dir_all(&b_home).expect("b");
    let b_id = Identity::generate("b").expect("identity");
    let a_id = Identity::generate("a").expect("identity");
    let b = Service::start_loopback(config(&b_home, Policy::default()), b_id, Arc::new(|_| {}))
        .expect("B starts");
    b.set_trust(&a_id.fingerprint, TrustState::Allow)
        .expect("allow");
    // A starts last: its identity is the one presented.
    let a = Arc::new(
        Service::start_loopback(config(&a_home, Policy::default()), a_id, Arc::new(|_| {}))
            .expect("A starts"),
    );
    lock(&a.inner.devices).push(Seen {
        device: Device {
            fingerprint: b.fingerprint(),
            alias: "B".into(),
            device_model: None,
            device_type: None,
            ip: "127.0.0.1".into(),
            port: b.bound_port(),
            protocol: "https".into(),
            px: false,
        },
        last_seen: Instant::now(),
        misses: 0,
    });

    static SUPERVISOR: OnceLock<Supervisor<Share>> = OnceLock::new();
    let (mesh, _) = router(a_home.clone(), Box::leak(Box::new(LanOfB)));
    let supervisor = SUPERVISOR.get_or_init(|| {
        Supervisor::new(Share {
            mesh,
            home: a_home.clone(),
        })
    });
    *lock(&supervisor.service) = Some(a.clone());
    *lock(&supervisor.running) = Some(config(&a_home, Policy::default()));
    supervisor.write_state();

    let hub = Hub {
        state_dir: a_home.join("state"),
    };
    let before = hub.state().expect("published");
    let report = scratch.0.join("report.bin");
    std::fs::write(&report, vec![5u8; 4096]).expect("file");
    let send = |to: String, request: &str| {
        let paths = [report.to_string_lossy().into_owned()];
        hub.command("cli", &send_command(&to, &paths, request, json!({})))
            .expect("handed over");
        supervisor.drain_commands();
        supervisor.write_state();
    };

    let (mine, theirs) = std::thread::scope(|scope| {
        let mine = scope.spawn(|| hub.follow(&before, "mine", &b.fingerprint(), "", |_| {}));
        // Another program's send fails while this one has no transfer yet.
        std::thread::sleep(Duration::from_millis(500));
        send("00".repeat(32), "theirs");
        std::thread::sleep(Duration::from_millis(1500));
        let theirs = hub.follow(&before, "theirs", &"00".repeat(32), "", |_| {});
        send(b.fingerprint(), "mine");
        wait_for("my send to end", || {
            supervisor.write_state();
            mine.is_finished()
        });
        (mine.join().expect("follow"), theirs)
    });

    assert!(
        matches!(&theirs, Err(SendEnd::Notice(Some(text))) if text.contains("DeviceNotNearby")),
        "the failed send is told why: {theirs:?}"
    );
    assert_eq!(mine, Ok(()), "another send's failure is not mine");
    let mut saved = Vec::new();
    files_under(&b_home.join("lan-save"), &mut saved);
    assert_eq!(saved.len(), 1, "{saved:?}");
    a.stop();
    b.stop();
}
