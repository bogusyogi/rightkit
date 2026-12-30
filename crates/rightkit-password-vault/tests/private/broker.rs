use super::*;

#[test]
fn stdio_owner_cannot_be_selected_by_socket_label() {
    let cfg = BrokerConfig::new("vault", "1", "window", "cli", PeerPolicy::default())
        .agent_app("agent")
        .extension_app("extension")
        .stdio_owner("vault-extension".to_owned());

    let policy = cfg.allowlist();
    assert!(!policy.app_known("window"));
    for method in METHODS {
        assert!(!policy.permits("window", method), "{method}");
        assert_eq!(
            policy.permits("agent", method),
            AGENT_METHODS.contains(method),
            "{method}"
        );
    }
    for method in OWNER_LINE_METHODS.iter().copied().chain([
        "vault.owner.pending",
        "vault.owner.decide",
        "vault.unlock",
    ]) {
        for app in ["window", "cli", "agent", "extension"] {
            assert!(!policy.permits(app, method), "{app}: {method}");
        }
    }
    for method in ["vault.list", "vault.matches"] {
        assert!(!policy.permits("cli", method));
        assert!(!policy.permits("agent", method));
    }
    assert_eq!(cfg.apps_for("vault.status"), vec!["cli", "extension"]);
    assert_eq!(cfg.apps_for("vault.reveal"), vec!["extension"]);
    assert_eq!(cfg.apps_for("vault.agent.call"), vec!["agent"]);
}

#[test]
fn cli_status_and_lock_projection_exclude_all_owner_details() -> Result<(), ServiceError> {
    let public = cli_state(json!({
        "exists": true,
        "unlocked": false,
        "account": "owner-fixture",
        "device_unlock": { "enrolled": true },
        "future_private_field": "new metadata"
    }))?;
    assert_eq!(public, json!({ "exists": true, "unlocked": false }));
    assert!(cli_state(json!({ "exists": true })).is_err());
    Ok(())
}

#[test]
fn direct_window_commands_still_read_a_synthetic_owner_value() -> crate::engine::JobResult<()> {
    use crate::engine::{CommandSet, DeviceKeyStore, Sink};
    use crate::KdfParams;
    use zeroize::Zeroizing;

    #[derive(Default)]
    struct TestKey(Mutex<Option<Zeroizing<Vec<u8>>>>);
    impl DeviceKeyStore for TestKey {
        fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
            self.0
                .lock()
                .map(|key| key.clone())
                .map_err(|e| e.to_string())
        }
        fn save(&self, key: &[u8]) -> Result<(), String> {
            self.0
                .lock()
                .map(|mut slot| *slot = Some(Zeroizing::new(key.to_vec())))
                .map_err(|e| e.to_string())
        }
    }

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rk-owner-lane-{}-{nonce}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| crate::engine::JobError::new("io", e.to_string()))?;
    let path = dir.join("vault.rkpv");
    let commands = WindowCommands {
        commands: Arc::new(VaultCommands::new(
            path.clone(),
            KdfParams::minimum(),
            Box::<TestKey>::default(),
        )),
        idle: Arc::new(Mutex::new(Idle {
            last_call: Instant::now(),
            armed: false,
        })),
    };
    let sink: Sink = Arc::new(|_| {});
    let call = |method, params: Value| commands.call(method, &params, false, &sink);
    let result = (|| {
        call(
            "vault.create",
            json!({ "account_id": "acct_synthetic", "password": "owner fixture only lorem ipsum" }),
        )?;
        let cols = call("vault.collections", json!({}))?;
        let item = call(
            "vault.save",
            json!({
                "collection": cols["collections"][0]["id"],
                "kind": "login",
                "title": "Owner fixture",
                "origins": ["https://owner.example"],
                "secrets": { "password": "synthetic-window-value" }
            }),
        )?;
        assert_eq!(
            call(
                "vault.reveal",
                json!({ "id": item["id"], "field": "password" })
            )?["value"],
            "synthetic-window-value"
        );
        Ok(())
    })();
    commands.shutdown();
    let _removed = std::fs::remove_dir_all(&dir).is_ok();
    result
}

#[test]
fn only_the_window_delays_the_idle_lock() {
    assert!(delays_idle_lock(Channel::Window, "vault.list"));
    for channel in [Channel::Extension, Channel::Agent, Channel::Other] {
        for method in ["vault.generate", "vault.fill.reveal", "vault.reveal"] {
            assert!(!delays_idle_lock(channel, method));
        }
        assert!(delays_idle_lock(channel, "vault.lock"));
    }
}

#[test]
fn a_poll_never_delays_the_idle_lock() {
    let long_ago = Instant::now()
        .checked_sub(Duration::from_secs(60))
        .unwrap_or_else(Instant::now);
    let idle = Mutex::new(Idle {
        last_call: long_ago,
        armed: true,
    });
    let seen = || idle.lock().map(|i| (i.last_call, i.armed)).ok();
    for method in PASSIVE_METHODS.iter().chain(OWNER_LINE_METHODS) {
        assert!(METHODS.contains(method), "{method}");
        touch(&idle, method);
        assert_eq!(seen(), Some((long_ago, true)), "{method}");
    }
    touch(&idle, "vault.list");
    assert!(seen().is_some_and(|(at, armed)| at > long_ago && armed));
    touch(&idle, "vault.lock");
    assert!(seen().is_some_and(|(_, armed)| !armed));
}
