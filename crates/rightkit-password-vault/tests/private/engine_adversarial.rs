use super::*;
use std::sync::Mutex;

struct MemKeyStore(Mutex<Option<[u8; 32]>>);
impl DeviceKeyStore for MemKeyStore {
    fn load(&self) -> core::result::Result<Option<Zeroizing<Vec<u8>>>, String> {
        Ok((*self.0.lock().unwrap_or_else(|e| e.into_inner()))
            .map(|key| Zeroizing::new(key.to_vec())))
    }
    fn save(&self, key: &[u8]) -> core::result::Result<(), String> {
        let key: [u8; 32] = key
            .try_into()
            .map_err(|_| "key is not 32 bytes".to_string())?;
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(key);
        Ok(())
    }
}

pub(super) fn setup_commands(tag: &str) -> (PathBuf, VaultCommands, String) {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "rightkit-pv-ext-{tag}-{}-{seq}",
        std::process::id()
    ));
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("vault.rkpv");
    let cmds = VaultCommands::new(
        path.clone(),
        KdfParams::minimum(),
        Box::new(MemKeyStore(Mutex::new(None))),
    );
    assert!(cmds
        .dispatch(
            "vault.create",
            &json!({ "account_id": "acct_synthetic", "password": "correct-horse-battery-staple" }),
        )
        .is_ok());
    let col_id = cmds
        .dispatch("vault.collections", &json!({}))
        .ok()
        .and_then(|v| {
            v.get("collections")?
                .as_array()?
                .first()?
                .get("id")?
                .as_str()
                .map(str::to_string)
        })
        .unwrap_or_default();
    assert!(!col_id.is_empty());
    (path, cmds, col_id)
}

pub(super) fn remove_temp_vault(path: &Path) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::remove_dir_all(parent);
    }
}

fn cleanup(path: &Path) {
    remove_temp_vault(path);
}

fn refused<T>(result: JobResult<T>) -> Option<String> {
    result.err().map(|e| e.code)
}

fn open_extension(cmds: &VaultCommands) -> String {
    let session = surfaces::open_extension_for_test(cmds, "one");
    assert!(session.is_ok());
    session.unwrap_or_default()
}

#[test]
fn engine_totp_enforces_exact_origin_on_extension_channel() {
    let (path, cmds, col) = setup_commands("totp-origin");
    let saved = cmds.dispatch(
        "vault.save",
        &json!({
            "collection": col,
            "kind": "login",
            "title": "Bank",
            "username": "bob",
            "origins": ["https://bank.example"],
            "fields": {},
            "secrets": {
                "password": "pw",
                "totp_seed": "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"
            }
        }),
    );
    assert!(saved.is_ok());
    let id = saved
        .ok()
        .and_then(|v| v.get("id")?.as_str().map(str::to_string))
        .unwrap_or_default();

    // Window channel can fetch live TOTP without exposing seed.
    let win = cmds.dispatch("vault.totp", &json!({ "id": id }));
    assert!(win.is_ok());
    let win_val = win.ok().unwrap_or(Value::Null);
    assert_eq!(
        win_val.get("code").and_then(Value::as_str).map(str::len),
        Some(6)
    );
    assert!(!win_val.to_string().contains("GEZDGNBVGY3TQOJQ"));

    // Extension channel with exact matching origin succeeds once the window approved it; mismatched/subdomain origin is refused.
    let ext = Caller {
        channel: Channel::Extension,
        conn: 1,
        peer: &NoPeer,
    };
    let session = open_extension(&cmds);
    let page = json!({ "id": id, "url": "https://bank.example/login", "session": session });
    for _ in 0..2 {
        let waiting = cmds.dispatch_as(&ext, "vault.totp", &page);
        assert_eq!(
            waiting.err().map(|e| e.code),
            Some("approval_pending".into())
        );
    }
    let asked = cmds
        .dispatch("vault.owner.pending", &json!({}))
        .unwrap_or_default();
    assert_eq!(
        asked.pointer("/requests/0/wanted/0/field"),
        Some(&json!("totp"))
    );
    let request = asked.pointer("/requests/0/request").cloned();
    let decided = cmds.dispatch(
        "vault.owner.decide",
        &json!({ "request": request, "approve": true }),
    );
    assert!(decided.is_ok());
    assert!(cmds.dispatch_as(&ext, "vault.totp", &page).is_ok());
    // One approval is one code.
    let again = cmds.dispatch_as(&ext, "vault.totp", &page);
    assert_eq!(again.err().map(|e| e.code), Some("approval_pending".into()));
    let evil_ext = cmds.dispatch_as(
        &ext,
        "vault.totp",
        &json!({ "id": id, "url": "https://evil.bank.example/login", "session": session }),
    );
    assert_eq!(
        evil_ext.err().map(|e| e.code),
        Some("origin_mismatch".into())
    );
    let missing_url =
        cmds.dispatch_as(&ext, "vault.totp", &json!({ "id": id, "session": session }));
    assert_eq!(missing_url.err().map(|e| e.code), Some("invalid".into()));

    remove_temp_vault(&path);
}

#[test]
fn the_extension_gets_nothing_while_an_agent_is_at_work() -> JobResult<()> {
    struct Busy;
    impl AgentHook for Busy {
        fn call(
            &self,
            _: &Caller<'_>,
            _: &str,
            _: &Value,
            _: &VaultAccess<'_>,
        ) -> JobResult<Value> {
            Ok(Value::Null)
        }
        fn agent_at_work(&self) -> bool {
            true
        }
    }
    let (path, cmds, _) = setup_commands("agent-at-work");
    let cmds = cmds.with_agent(Arc::new(Busy));
    let ext = Caller {
        channel: Channel::Extension,
        conn: 1,
        peer: &NoPeer,
    };
    for method in LOCKED_DOWN_METHODS {
        let answer = cmds.dispatch_as(&ext, method, &json!({}));
        assert_eq!(refused(answer), Some("agent_active".to_string()));
    }
    assert!(cmds.dispatch_as(&ext, "vault.status", &json!({})).is_ok());
    cleanup(&path);
    Ok(())
}
