use rightkit_job_queue::{CommandSet, JobError, JobResult, Sink};
use rightkit_password_vault::engine::VaultCommands;
use serde_json::Value;
use std::sync::Arc;

fn refuse(code: &str, message: impl Into<String>) -> JobError {
    JobError::new(code, message)
}

trait TestDispatch {
    fn dispatch(&self, method: &str, params: &Value) -> JobResult<Value>;
}

impl TestDispatch for VaultCommands {
    fn dispatch(&self, method: &str, params: &Value) -> JobResult<Value> {
        let sink: Sink = Arc::new(|_| {});
        CommandSet::call(self, method, params, false, &sink)
    }
}

mod adversarial_tests {
    use super::{refuse, TestDispatch};
    use rightkit_job_queue::{CommandSet, JobError, JobResult};
    use rightkit_password_vault::engine::*;
    use rightkit_password_vault::*;
    use serde_json::{json, Value};
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::Ordering;
    use std::sync::Mutex;
    use std::time::{SystemTime, UNIX_EPOCH};
    use zeroize::Zeroizing;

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

    fn temp_vault_path(tag: &str) -> PathBuf {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rightkit-pv-{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        dir.join("vault.rkpv")
    }

    pub(super) fn remove_temp_vault(path: &Path) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::remove_dir_all(parent);
        }
    }

    #[test]
    fn the_engine_changes_a_password_only_with_the_current_one() {
        let (path, cmds, _) = setup_commands("change-password");
        let unasked = cmds.dispatch(
            "vault.change_password",
            &json!({ "new_password": "violet anchor pudding 41" }),
        );
        assert_eq!(unasked.err().map(|e| e.code), Some("invalid".to_string()));
        let wrong = cmds.dispatch(
            "vault.change_password",
            &json!({ "current_password": "not the password at all", "new_password": "violet anchor pudding 41" }),
        );
        assert_eq!(
            wrong.err().map(|e| e.code),
            Some("unlock_failed".to_string())
        );
        let changed = cmds.dispatch(
            "vault.change_password",
            &json!({ "current_password": "correct-horse-battery-staple", "new_password": "violet anchor pudding 41" }),
        );
        assert!(changed.is_ok());
        let _ = std::fs::remove_file(path);
    }

    /// Finding S9: the engine attaches the sealed lookup index, so a provider has one to read.
    #[cfg(all(feature = "record-store", feature = "root-key"))]
    #[test]
    fn the_engine_keeps_a_lookup_index_a_provider_can_read(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let path = temp_vault_path("index");
        let keys = Arc::new(MemKeyStore(Mutex::new(None)));
        let cmds = VaultCommands::new(
            path.clone(),
            KdfParams::minimum(),
            Box::new(SharedKeyStore(Arc::clone(&keys))),
        )
        .with_record_store();
        cmds.dispatch(
            "vault.create",
            &json!({ "account_id": "acct_synthetic", "password": "correct-horse-battery-staple" }),
        )?;
        let cols = cmds.dispatch("vault.collections", &json!({}))?;
        let saved = cmds.dispatch(
            "vault.save",
            &json!({
                "collection": cols["collections"][0]["id"],
                "kind": "login",
                "title": "Indexed",
                "origins": ["https://indexed.example.test"],
                "fields": {},
                "secrets": { "password": "synthetic-value" },
            }),
        )?;
        let key = keys
            .0
            .lock()
            .map_err(|_| "poisoned")?
            .ok_or("no index key was kept")?;
        let mut owner = Vault::open(&path)?;
        owner.unlock("correct-horse-battery-staple")?;
        let found = rightkit_password_vault::read_indexed_web_login_candidates(
            &path,
            &rightkit_password_vault::chooser_index_path(&path),
            &Zeroizing::new(key),
            &Origin::parse("https://indexed.example.test")?,
            owner.export_root_key()?,
        )?;
        assert_eq!(found.len(), 1);
        assert_eq!(Some(found[0].id.as_str()), saved["id"].as_str());
        Ok(())
    }

    /// Contract C6: every grant method is an agent endpoint method and reaches the agent hook; none is a reveal.
    #[test]
    fn grant_calls_reach_the_agent_hook_and_reveal_stays_out_of_reach() {
        struct Echo;
        impl AgentHook for Echo {
            fn call(
                &self,
                _: &Caller<'_>,
                method: &str,
                _: &Value,
                _: &VaultAccess<'_>,
            ) -> JobResult<Value> {
                Ok(json!({ "hook": method }))
            }
            fn on_lock(&self) {}
            fn connection_closed(&self, _: u64) {}
            fn attach_vault(&self, _: VaultHandle) {}
        }
        let (path, cmds, _) = setup_commands("grants");
        let cmds = cmds.with_agent(Arc::new(Echo));
        for verb in [
            "request", "list", "show", "revoke", "proxy", "token", "run", "fill", "log",
        ] {
            let method = format!("vault.grant.{verb}");
            assert!(AGENT_METHODS.contains(&method.as_str()), "{method}");
            assert!(METHODS.contains(&method.as_str()), "{method}");
            let answer = cmds.dispatch(&method, &json!({})).ok();
            assert_eq!(answer, Some(json!({ "hook": method })));
        }
        assert!(!AGENT_METHODS.contains(&"vault.reveal"));
        let _ = std::fs::remove_file(path);
    }

    pub(super) fn setup_commands(tag: &str) -> (PathBuf, VaultCommands, String) {
        let path = temp_vault_path(tag);
        let cmds = VaultCommands::new(
            path.clone(),
            KdfParams::minimum(),
            Box::new(MemKeyStore(Mutex::new(None))),
        );
        let created = cmds.dispatch(
            "vault.create",
            &json!({ "account_id": "acct_synthetic", "password": "correct-horse-battery-staple" }),
        );
        assert!(created.is_ok());
        let cols = cmds.dispatch("vault.collections", &json!({})).ok();
        let col_id = cols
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

    /// A key store two command sets share, as two runs of one host do.
    struct SharedKeyStore(Arc<MemKeyStore>);
    impl DeviceKeyStore for SharedKeyStore {
        fn load(&self) -> core::result::Result<Option<Zeroizing<Vec<u8>>>, String> {
            self.0.load()
        }
        fn save(&self, key: &[u8]) -> core::result::Result<(), String> {
            self.0.save(key)
        }
    }

    #[cfg(all(not(target_arch = "wasm32"), feature = "record-store"))]
    // rk-test: contract
    #[test]
    fn native_create_command_installs_the_record_container_and_reopens_it(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let path = temp_vault_path("records-vault-dir");
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                remove_temp_vault(&self.0);
            }
        }
        let _cleanup = Cleanup(path.clone());
        let keys = Arc::new(MemKeyStore(Mutex::new(None)));
        let commands = || {
            VaultCommands::new(
                path.clone(),
                KdfParams::minimum(),
                Box::new(SharedKeyStore(Arc::clone(&keys))),
            )
            .with_record_store()
        };
        {
            let live = commands();
            live.dispatch(
                "vault.create",
                &json!({"account_id": "acct_synthetic", "password":"synthetic record store"}),
            )?;
            let bytes = std::fs::read(&path)?;
            assert!(bytes.starts_with(b"SQLite format 3\0"));
        }
        let restored = commands();
        restored.dispatch(
            "vault.unlock",
            &json!({"password":"synthetic record store"}),
        )?;
        let collections = restored.dispatch("vault.collections", &json!({}))?;
        assert_eq!(collections["collections"].as_array().map(Vec::len), Some(1));
        Ok(())
    }

    #[cfg(all(not(target_arch = "wasm32"), feature = "record-store"))]
    // rk-test: contract
    #[test]
    fn record_store_recovers_via_unlock_after_failed_save(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use std::sync::atomic::AtomicUsize;

        struct LockCount(Arc<AtomicUsize>);
        impl AgentHook for LockCount {
            fn call(
                &self,
                _: &Caller<'_>,
                _: &str,
                _: &Value,
                _: &VaultAccess<'_>,
            ) -> JobResult<Value> {
                Ok(Value::Null)
            }
            fn on_lock(&self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }

        let path = temp_vault_path("records-recover-io");
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                remove_temp_vault(&self.0);
            }
        }
        let aside = path.with_extension("aside");
        let _cleanup = Cleanup(path.clone());

        let locks = Arc::new(AtomicUsize::new(0));
        let keys = Arc::new(MemKeyStore(Mutex::new(None)));
        let cmds = VaultCommands::new(
            path.clone(),
            KdfParams::minimum(),
            Box::new(SharedKeyStore(Arc::clone(&keys))),
        )
        .with_record_store()
        .with_agent(Arc::new(LockCount(Arc::clone(&locks))));

        cmds.dispatch(
            "vault.create",
            &json!({ "account_id": "acct_synthetic", "password": "synthetic record store" }),
        )?;
        let cols = cmds.dispatch("vault.collections", &json!({}))?;
        let col = cols["collections"][0]["id"]
            .as_str()
            .ok_or("missing collection id")?
            .to_string();
        let saved = cmds.dispatch(
            "vault.save",
            &json!({
                "collection": col,
                "kind": "login",
                "title": "Earlier saved login",
                "origins": ["https://recover.example.invalid"],
                "fields": {},
                "secrets": { "password": "synthetic-value-1" },
            }),
        )?;
        let item_id = saved["id"].as_str().ok_or("missing item id")?.to_string();

        // Force a SQLite write failure on the record store.
        std::fs::rename(&path, &aside)?;
        std::fs::create_dir(&path)?;
        let failed = cmds.dispatch(
            "vault.save",
            &json!({
                "collection": col,
                "kind": "login",
                "title": "Never saved",
                "origins": [],
                "fields": {},
                "secrets": { "password": "synthetic-value-2" },
            }),
        );
        std::fs::remove_dir(&path)?;
        std::fs::rename(&aside, &path)?;

        let err = failed.err().ok_or("expected failed save")?;
        assert_eq!(err.code, "vault_io");
        assert_eq!(locks.load(Ordering::SeqCst), 1);

        let status = cmds.dispatch("vault.status", &json!({}))?;
        assert_eq!(status["exists"], json!(true));
        assert_eq!(status["unlocked"], json!(false));

        let locked = cmds.dispatch("vault.list", &json!({}));
        assert_eq!(locked.err().map(|e| e.code), Some("locked".to_string()));

        let unlocked = cmds.dispatch(
            "vault.unlock",
            &json!({ "password": "synthetic record store" }),
        )?;
        assert_eq!(unlocked["unlocked"], json!(true));

        let listed = cmds.dispatch("vault.list", &json!({}))?;
        let items = listed["items"].as_array().ok_or("missing items")?;
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["title"], json!("Earlier saved login"));
        let revealed = cmds.dispatch(
            "vault.reveal",
            &json!({ "id": item_id, "field": "password" }),
        )?;
        assert_eq!(revealed["value"], json!("synthetic-value-1"));
        Ok(())
    }

    #[cfg(all(not(target_arch = "wasm32"), feature = "record-store"))]
    // rk-test: contract
    #[test]
    fn record_store_recovers_via_unlock_after_stale_writer_conflict(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let path = temp_vault_path("records-recover-conflict");
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                remove_temp_vault(&self.0);
            }
        }
        let _cleanup = Cleanup(path.clone());

        let keys = Arc::new(MemKeyStore(Mutex::new(None)));
        let cmds = VaultCommands::new(
            path.clone(),
            KdfParams::minimum(),
            Box::new(SharedKeyStore(Arc::clone(&keys))),
        )
        .with_record_store();

        cmds.dispatch(
            "vault.create",
            &json!({ "account_id": "acct_synthetic", "password": "synthetic record store" }),
        )?;
        let cols = cmds.dispatch("vault.collections", &json!({}))?;
        let col = cols["collections"][0]["id"]
            .as_str()
            .ok_or("missing collection id")?
            .to_string();
        cmds.dispatch(
            "vault.save",
            &json!({
                "collection": col,
                "kind": "login",
                "title": "Original item",
                "origins": ["https://original.example.invalid"],
                "fields": {},
                "secrets": { "password": "synthetic-original" },
            }),
        )?;

        // Advance the on-disk record-store generation through another handle.
        let mut external = Vault::open(&path)?;
        external.unlock("synthetic record store")?;
        external.save(
            ItemDraft {
                id: None,
                collection: col.clone(),
                kind: ItemKind::Login,
                title: "External winner".into(),
                username: None,
                origins: vec!["https://winner.example.invalid".into()],
                fields: BTreeMap::new(),
                secrets: BTreeMap::from([(
                    "password".into(),
                    SecretString::new("synthetic-winner".into()),
                )]),
                meta: None,
                keep_history: true,
            },
            2,
        )?;
        drop(external);

        let conflict = cmds.dispatch(
            "vault.save",
            &json!({
                "collection": col,
                "kind": "login",
                "title": "Stale edit",
                "origins": [],
                "fields": {},
                "secrets": { "password": "synthetic-stale" },
            }),
        );
        assert_eq!(conflict.err().map(|e| e.code), Some("conflict".to_string()));

        let status = cmds.dispatch("vault.status", &json!({}))?;
        assert_eq!(status["exists"], json!(true));
        assert_eq!(status["unlocked"], json!(false));

        let locked = cmds.dispatch("vault.list", &json!({}));
        assert_eq!(locked.err().map(|e| e.code), Some("locked".to_string()));

        let unlocked = cmds.dispatch(
            "vault.unlock",
            &json!({ "password": "synthetic record store" }),
        )?;
        assert_eq!(unlocked["unlocked"], json!(true));

        let listed = cmds.dispatch("vault.list", &json!({}))?;
        let mut titles: Vec<&str> = listed["items"]
            .as_array()
            .ok_or("missing items")?
            .iter()
            .filter_map(|item| item["title"].as_str())
            .collect();
        titles.sort_unstable();
        assert_eq!(titles, vec!["External winner", "Original item"]);
        Ok(())
    }

    #[test]
    fn a_save_is_answered_and_a_failed_one_leaves_the_vault_readable(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let path = temp_vault_path("save-io");
        let aside = path.with_extension("aside");
        let store = Arc::new(MemKeyStore(Mutex::new(None)));
        let engine = || {
            VaultCommands::new(
                path.clone(),
                KdfParams::minimum(),
                Box::new(SharedKeyStore(Arc::clone(&store))),
            )
        };
        let sink: Sink = Arc::new(|_| {});
        let run = |commands: &VaultCommands, method: &str, params: &Value| {
            commands.call(method, params, false, &sink)
        };
        let titles = |commands: &VaultCommands| -> JobResult<Vec<String>> {
            let listed = run(commands, "vault.list", &json!({}))?;
            Ok(listed["items"]
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item["title"].as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default())
        };
        let password =
            json!({ "account_id": "acct_synthetic", "password": "synthetic master password" });

        let vault = engine();
        run(&vault, "vault.create", &password)?;
        let collections = run(&vault, "vault.collections", &json!({}))?;
        let mut input = json!({
            "collection": collections["collections"][0]["id"],
            "kind": "login",
            "title": "Synthetic login",
            "username": "tester@example.invalid",
            "origins": ["https://login.example.invalid"],
            "fields": {},
            "secrets": { "password": "synthetic-value" },
        });
        let saved = run(&vault, "vault.save", &input)?;
        assert_eq!(saved["kind"], "login");
        assert_eq!(saved["title"], "Synthetic login");
        assert_eq!(saved["username"], "tester@example.invalid");
        assert_eq!(saved["revision"], 1);
        let id = json!({ "id": saved["id"], "field": "password" });
        let before = std::fs::read(&path)?;

        // A folder where the vault file belongs makes the write fail after its temporary file is written.
        std::fs::rename(&path, &aside)?;
        std::fs::create_dir(&path)?;
        input["title"] = json!("Never saved");
        let refused = run(&vault, "vault.save", &input);
        std::fs::remove_dir(&path)?;
        std::fs::rename(&aside, &path)?;

        let refused = refused.err().ok_or("the save did not fail")?;
        assert_eq!(refused.code, "vault_io");
        assert!(
            std::fs::read(&path)? == before,
            "a failed save changed the file"
        );
        assert_eq!(titles(&vault)?, ["Synthetic login"]);

        let reopened = engine();
        run(&reopened, "vault.unlock", &password)?;
        assert_eq!(titles(&reopened)?, ["Synthetic login"]);
        let read = run(&reopened, "vault.reveal", &id)?;
        assert_eq!(read["value"], "synthetic-value");

        remove_temp_vault(&path);
        Ok(())
    }

    #[test]
    fn an_attached_file_is_kept_sealed_until_no_version_refers_to_it(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let (path, cmds, col) = setup_commands("attach");
        let run = |method: &str, params: Value| {
            cmds.dispatch(method, &params)
                .map_err(|e| format!("{method}: {e:?}"))
        };
        let folder = path.with_extension("owner");
        std::fs::create_dir_all(&folder)?;
        let (source, copy) = (folder.join("scan.pdf"), folder.join("copy.pdf"));
        std::fs::write(&source, b"made-up scan")?;
        let item = run(
            "vault.save",
            json!({ "collection": col, "kind": "login", "title": "Passport", "secrets": { "password": "made-up" } }),
        )?;
        let id = item["id"].clone();
        let added = run(
            "vault.attachment.add",
            json!({ "id": id, "expected_revision": item["revision"], "path": source }),
        )?;
        let file = added["attachment"]["id"].clone();
        let sealed = attachment_dir(&path).join(file.as_str().ok_or("id")?);
        assert!(!std::fs::read(&sealed)?.windows(7).any(|w| w == b"made-up"));

        let listed = run("vault.attachments", json!({ "id": id }))?;
        assert_eq!(listed["attachments"][0]["name"], "scan.pdf");
        assert_eq!(listed["attachments"][0]["stored"], true);
        let save = json!({ "id": id, "attachment": file, "path": copy });
        run("vault.attachment.save", save.clone())?;
        assert_eq!(std::fs::read(&copy)?, b"made-up scan");
        assert!(
            run("vault.attachment.save", save).is_err(),
            "no silent overwrite"
        );
        let relative = json!({ "id": id, "attachment": file, "path": "copy.pdf" });
        assert!(run("vault.attachment.save", relative).is_err());

        let stale = json!({ "id": id, "expected_revision": item["revision"], "path": source });
        assert!(run("vault.attachment.add", stale).is_err());
        assert_eq!(std::fs::read_dir(attachment_dir(&path))?.count(), 1);

        let removed =
            json!({ "id": id, "attachment": file, "expected_revision": added["item"]["revision"] });
        run("vault.attachment.remove", removed)?;
        assert!(sealed.is_file(), "an earlier version still refers to it");
        run("vault.versions.clear", json!({ "id": id }))?;
        assert!(!sealed.exists());

        remove_temp_vault(&path);
        Ok(())
    }

    #[test]
    fn secret_preserving_cas_edit_retains_secrets_and_rejects_stale_revisions() {
        let (path, cmds, col) = setup_commands("cas-keep");
        let saved = cmds.dispatch(
            "vault.save",
            &json!({
                "collection": col,
                "kind": "login",
                "title": "Acme",
                "username": "alice",
                "origins": ["https://acme.example"],
                "fields": { "note_pub": "v1" },
                "secrets": {
                    "password": "super-secret-password-1",
                    "totp_seed": "JBSWY3DPEHPK3PXP",
                    "custom_pin": "9876"
                }
            }),
        );
        assert!(saved.is_ok());
        let item = saved.ok().unwrap_or(Value::Null);
        let id = item.get("id").and_then(Value::as_str).unwrap_or("");
        let rev1 = item.get("revision").and_then(Value::as_u64).unwrap_or(0);
        assert!(!id.is_empty() && rev1 >= 1);

        // Metadata edit with keep_secrets keeps password and totp_seed without sending plaintext; omits custom_pin to drop it.
        let edited = cmds.dispatch(
            "vault.save",
            &json!({
                "id": id,
                "collection": col,
                "kind": "login",
                "title": "Acme Renamed",
                "username": "alice",
                "origins": ["https://acme.example"],
                "fields": { "note_pub": "v2" },
                "secrets": {},
                "keep_secrets": ["password", "totp_seed"],
                "expected_revision": rev1
            }),
        );
        assert!(edited.is_ok());
        let edited_val = edited.ok().unwrap_or(Value::Null);
        let serialized = edited_val.to_string();
        assert!(!serialized.contains("super-secret-password-1"));
        assert!(!serialized.contains("JBSWY3DPEHPK3PXP"));

        // Verify untouched secrets were retained and omitted secret was deleted.
        let pw = cmds
            .dispatch("vault.reveal", &json!({ "id": id, "field": "password" }))
            .ok();
        assert_eq!(
            pw.and_then(|v| v.get("value")?.as_str().map(str::to_string)),
            Some("super-secret-password-1".into())
        );
        let dropped = cmds.dispatch("vault.reveal", &json!({ "id": id, "field": "custom_pin" }));
        assert!(dropped.is_err());

        // Adversarial CAS: reusing stale rev1 MUST refuse with "conflict" and not mutate title.
        let stale = cmds.dispatch(
            "vault.save",
            &json!({
                "id": id,
                "collection": col,
                "kind": "login",
                "title": "Stale Overwrite",
                "origins": ["https://acme.example"],
                "fields": {},
                "secrets": {},
                "keep_secrets": ["password"],
                "expected_revision": rev1
            }),
        );
        assert_eq!(stale.err().map(|e| e.code), Some("conflict".into()));
        let current = cmds.dispatch("vault.get", &json!({ "id": id })).ok();
        assert_eq!(
            current.and_then(|v| v.get("title")?.as_str().map(str::to_string)),
            Some("Acme Renamed".into())
        );

        // Adversarial: keep_secrets or expected_revision without id MUST refuse with "invalid".
        let no_id_keep = cmds.dispatch(
            "vault.save",
            &json!({
                "collection": col,
                "kind": "login",
                "title": "Bad",
                "origins": [],
                "fields": {},
                "secrets": {},
                "keep_secrets": ["password"]
            }),
        );
        assert_eq!(no_id_keep.err().map(|e| e.code), Some("invalid".into()));
        let no_id_cas = cmds.dispatch(
            "vault.save",
            &json!({
                "collection": col,
                "kind": "login",
                "title": "Bad",
                "origins": [],
                "fields": {},
                "secrets": {},
                "expected_revision": 1
            }),
        );
        assert_eq!(no_id_cas.err().map(|e| e.code), Some("invalid".into()));

        remove_temp_vault(&path);
    }
}

/// The 0.3.1 contract: hidden fields, the seeds and attachments no reveal answers, the engine's own fields and
/// `stored` validation.
mod contract_tests {
    use super::adversarial_tests::setup_commands;
    use super::{refuse, TestDispatch};
    use rightkit_job_queue::{CommandSet, JobError, JobResult};
    use rightkit_password_vault::engine::*;
    use rightkit_password_vault::*;
    use serde_json::{json, Value};
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::Ordering;
    use std::time::{SystemTime, UNIX_EPOCH};
    use zeroize::Zeroizing;

    /// An RFC 4226 test seed. It is a published test vector, not a real secret.
    const SEED: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
    const TOTP_SEED: &str = "JBSWY3DPEHPK3PXP";

    fn refused<T>(result: JobResult<T>) -> Option<String> {
        result.err().map(|e| e.code)
    }

    fn io_refusal(e: std::io::Error) -> JobError {
        refuse("io", e.to_string())
    }

    fn names(value: Option<&Value>) -> Vec<String> {
        value
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn text_of(value: &Value, name: &str) -> JobResult<String> {
        value
            .get(name)
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| refuse("invalid", format!("no text `{name}`")))
    }

    fn field_of(value: &Value, name: &str) -> JobResult<Value> {
        value
            .get(name)
            .cloned()
            .ok_or_else(|| refuse("invalid", format!("no `{name}`")))
    }

    /// The plain or secret value of a stored item's `fields`, by name.
    fn stored_field(item: &Value, name: &str) -> JobResult<String> {
        item.get("fields")
            .and_then(|fields| fields.get(name))
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| refuse("invalid", format!("no stored field `{name}`")))
    }

    /// The first entry of the array `key`.
    fn first(value: &Value, key: &str) -> JobResult<Value> {
        value
            .get(key)
            .and_then(Value::as_array)
            .and_then(|list| list.first())
            .cloned()
            .ok_or_else(|| refuse("invalid", format!("no entry in `{key}`")))
    }

    /// The entry of the array `key` whose `attr` is `want`.
    fn find<'a>(value: &'a Value, key: &str, attr: &str, want: &str) -> JobResult<&'a Value> {
        value
            .get(key)
            .and_then(Value::as_array)
            .and_then(|list| {
                list.iter()
                    .find(|entry| entry.get(attr).and_then(Value::as_str) == Some(want))
            })
            .ok_or_else(|| refuse("invalid", format!("no `{want}` in `{key}`")))
    }

    fn cleanup(path: &Path) {
        super::adversarial_tests::remove_temp_vault(path);
    }

    /// A login holding a password, a TOTP seed, an HOTP seed and recovery codes.
    fn saved_with_seeds(cmds: &VaultCommands, col: &str) -> JobResult<Value> {
        cmds.dispatch(
            "vault.save",
            &json!({
                "collection": col, "kind": "login", "title": "Seeds", "origins": [], "fields": {},
                "secrets": {
                    "password": "made up",
                    "totp_seed": TOTP_SEED,
                    "hotp_seed": SEED,
                    "recovery_codes": "made up code"
                }
            }),
        )
    }

    /// An HOTP login after one code: its id and its summary, with the counter the engine wrote.
    fn counter_item(cmds: &VaultCommands, col: &str) -> JobResult<(String, Value)> {
        let saved = cmds.dispatch(
            "vault.save",
            &json!({
                "collection": col, "kind": "login", "title": "Counter", "origins": [], "fields": {},
                "secrets": { "password": "made up", "hotp_seed": SEED }
            }),
        )?;
        let id = text_of(&saved, "id")?;
        let revision = field_of(&saved, "revision")?;
        cmds.dispatch(
            "vault.hotp",
            &json!({ "id": id, "expected_revision": revision }),
        )?;
        let stored = cmds.dispatch("vault.get", &json!({ "id": id }))?;
        Ok((id, stored))
    }

    /// A login with one attached file. Returns the vault path, commands, collection, item id and the secret
    /// that holds the file.
    fn attached(tag: &str) -> JobResult<(PathBuf, VaultCommands, String, String, String)> {
        let (path, cmds, col) = setup_commands(tag);
        let saved = cmds.dispatch(
            "vault.save",
            &json!({
                "collection": col, "kind": "login", "title": "Attached", "origins": [], "fields": {},
                "secrets": { "password": "made up" }
            }),
        )?;
        let id = text_of(&saved, "id")?;
        let revision = field_of(&saved, "revision")?;
        let folder = path.with_extension("owner");
        std::fs::create_dir_all(&folder).map_err(io_refusal)?;
        let source = folder.join("scan.pdf");
        std::fs::write(&source, b"made up scan").map_err(io_refusal)?;
        let added = cmds.dispatch(
            "vault.attachment.add",
            &json!({ "id": id, "expected_revision": revision, "path": source }),
        )?;
        let file = added
            .get("attachment")
            .and_then(|a| a.get("id"))
            .and_then(Value::as_str)
            .ok_or_else(|| refuse("invalid", "no attachment id"))?;
        let secret = format!(
            "{}{file}",
            rightkit_password_vault::attachment::FIELD_PREFIX
        );
        Ok((path, cmds, col, id, secret))
    }

    #[test]
    fn summaries_and_versions_name_the_secrets_no_row_shows() -> JobResult<()> {
        let (path, cmds, col) = setup_commands("hidden-fields");
        let saved = saved_with_seeds(&cmds, &col)?;
        assert_eq!(
            names(saved.get("hidden_fields")),
            vec!["hotp_seed", "recovery_codes", "totp_seed"]
        );
        let every = json!({ "totp": true, "hotp": true, "recovery": true });
        assert_eq!(saved.get("codes"), Some(&every));
        let id = text_of(&saved, "id")?;
        let revision = field_of(&saved, "revision")?;
        let next = cmds.dispatch(
            "vault.save",
            &json!({
                "id": id, "expected_revision": revision, "collection": col, "kind": "login",
                "title": "Seeds", "origins": [], "fields": {}, "secrets": { "password": "made up two" }
            }),
        )?;
        assert!(names(next.get("hidden_fields")).is_empty());
        let none = json!({ "totp": false, "hotp": false, "recovery": false });
        assert_eq!(next.get("codes"), Some(&none));
        let versions = cmds.dispatch("vault.versions", &json!({ "id": id }))?;
        let old = first(&versions, "versions")?;
        assert_eq!(
            names(old.get("hidden_fields")),
            vec!["hotp_seed", "recovery_codes", "totp_seed"]
        );
        cleanup(&path);
        Ok(())
    }

    #[test]
    fn reveal_refuses_the_seeds_the_engine_reads() -> JobResult<()> {
        let (path, cmds, col) = setup_commands("reveal-seeds");
        let id = text_of(&saved_with_seeds(&cmds, &col)?, "id")?;
        let shown = cmds.dispatch("vault.reveal", &json!({ "id": id, "field": "password" }))?;
        assert_eq!(shown.get("value").and_then(Value::as_str), Some("made up"));
        for field in ["totp_seed", "totp", "hotp_seed", "passkey_record"] {
            let answer = cmds.dispatch("vault.reveal", &json!({ "id": id, "field": field }));
            assert_eq!(refused(answer), Some("not_revealable".to_string()));
        }
        cleanup(&path);
        Ok(())
    }

    #[test]
    fn version_reveal_refuses_the_seeds_the_engine_reads() -> JobResult<()> {
        let (path, cmds, col) = setup_commands("version-seeds");
        let saved = saved_with_seeds(&cmds, &col)?;
        let id = text_of(&saved, "id")?;
        let revision = field_of(&saved, "revision")?;
        cmds.dispatch(
            "vault.save",
            &json!({
                "id": id, "expected_revision": revision, "collection": col, "kind": "login",
                "title": "Seeds", "origins": [], "fields": {}, "secrets": { "password": "made up two" }
            }),
        )?;
        let old = first(
            &cmds.dispatch("vault.versions", &json!({ "id": id }))?,
            "versions",
        )?;
        let earlier = text_of(&old, "revision")?;
        let answer = cmds.dispatch(
            "vault.version.reveal",
            &json!({ "id": id, "revision": earlier, "field": "totp_seed" }),
        );
        assert_eq!(refused(answer), Some("not_revealable".to_string()));
        let password = cmds.dispatch(
            "vault.version.reveal",
            &json!({ "id": id, "revision": earlier, "field": "password" }),
        )?;
        assert_eq!(
            password.get("value").and_then(Value::as_str),
            Some("made up")
        );
        cleanup(&path);
        Ok(())
    }

    #[test]
    fn reveal_refuses_an_attached_file_and_names_it_hidden() -> JobResult<()> {
        let (path, cmds, _col, id, secret) = attached("reveal-file")?;
        let item = cmds.dispatch("vault.get", &json!({ "id": id }))?;
        assert!(names(item.get("hidden_fields")).contains(&secret));
        let answer = cmds.dispatch("vault.reveal", &json!({ "id": id, "field": secret }));
        assert_eq!(refused(answer), Some("not_revealable".to_string()));
        cleanup(&path);
        Ok(())
    }

    #[test]
    fn save_refuses_an_attachment_secret() -> JobResult<()> {
        let (path, cmds, col, id, secret) = attached("save-file")?;
        let mut secrets = Map::new();
        secrets.insert(secret.clone(), json!("made up"));
        let answer = cmds.dispatch(
            "vault.save",
            &json!({
                "id": id, "collection": col, "kind": "login", "title": "Attached", "origins": [],
                "fields": {}, "secrets": secrets
            }),
        );
        assert_eq!(refused(answer), Some("invalid".to_string()));
        let item = cmds.dispatch("vault.get", &json!({ "id": id }))?;
        assert!(names(item.get("hidden_fields")).contains(&secret));
        cleanup(&path);
        Ok(())
    }

    #[test]
    fn edit_refuses_an_attachment_secret_set_or_removed() -> JobResult<()> {
        let (path, cmds, _col, id, secret) = attached("edit-file")?;
        let item = cmds.dispatch("vault.get", &json!({ "id": id }))?;
        let revision = field_of(&item, "revision")?;
        let mut secrets = Map::new();
        secrets.insert(secret.clone(), json!("made up"));
        let set = cmds.dispatch(
            "vault.edit",
            &json!({ "id": id, "expected_revision": revision, "set_secrets": secrets }),
        );
        assert_eq!(refused(set), Some("invalid".to_string()));
        let removed = cmds.dispatch(
            "vault.edit",
            &json!({ "id": id, "expected_revision": revision, "remove_secrets": [secret] }),
        );
        assert_eq!(refused(removed), Some("invalid".to_string()));
        cleanup(&path);
        Ok(())
    }

    #[test]
    fn save_refuses_a_changed_engine_field() -> JobResult<()> {
        let (path, cmds, col) = setup_commands("save-engine");
        let fresh = cmds.dispatch(
            "vault.save",
            &json!({
                "collection": col, "kind": "login", "title": "Counter", "origins": [],
                "fields": { "hotp_counter": "4" }, "secrets": { "password": "made up" }
            }),
        );
        assert_eq!(refused(fresh), Some("invalid".to_string()));
        let (id, stored) = counter_item(&cmds, &col)?;
        let counter = stored_field(&stored, "hotp_counter")?;
        let revision = field_of(&stored, "revision")?;
        let save_with = |fields: Value| {
            cmds.dispatch(
                "vault.save",
                &json!({
                    "id": id, "collection": col, "kind": "login", "title": "Counter", "origins": [],
                    "fields": fields, "secrets": { "password": "made up" },
                    "keep_secrets": ["hotp_seed"], "expected_revision": revision
                }),
            )
        };
        assert_eq!(refused(save_with(json!({}))), Some("invalid".to_string()));
        assert_eq!(
            refused(save_with(json!({ "hotp_counter": "99" }))),
            Some("invalid".to_string())
        );
        assert_eq!(
            refused(save_with(json!({ "recovery_used": "0" }))),
            Some("invalid".to_string())
        );
        save_with(json!({ "hotp_counter": counter }))?;
        cleanup(&path);
        Ok(())
    }

    #[test]
    fn edit_refuses_a_changed_engine_field() -> JobResult<()> {
        let (path, cmds, col) = setup_commands("edit-engine");
        let (id, stored) = counter_item(&cmds, &col)?;
        let counter = stored_field(&stored, "hotp_counter")?;
        let revision = field_of(&stored, "revision")?;
        let edit_with = |fields: Value| {
            cmds.dispatch(
                "vault.edit",
                &json!({ "id": id, "expected_revision": revision, "fields": fields }),
            )
        };
        assert_eq!(refused(edit_with(json!({}))), Some("invalid".to_string()));
        assert_eq!(
            refused(edit_with(json!({ "hotp_counter": "99" }))),
            Some("invalid".to_string())
        );
        assert_eq!(
            refused(edit_with(json!({ "recovery_used": "0" }))),
            Some("invalid".to_string())
        );
        let echoed = edit_with(json!({ "hotp_counter": counter }))?;
        let after = field_of(&echoed, "revision")?;
        cmds.dispatch(
            "vault.edit",
            &json!({ "id": id, "expected_revision": after, "title": "Renamed" }),
        )?;
        cleanup(&path);
        Ok(())
    }

    #[test]
    fn validate_counts_a_stored_secret_as_present() -> JobResult<()> {
        let (path, cmds, _) = setup_commands("validate-stored");
        let bare = json!({ "kind": "api_credential", "fields": {}, "secrets": {} });
        assert_eq!(
            refused(cmds.dispatch("vault.validate", &bare)),
            Some("invalid".to_string())
        );
        let kept = json!({
            "kind": "api_credential", "fields": {}, "secrets": {}, "stored": ["token"]
        });
        cmds.dispatch("vault.validate", &kept)?;
        cleanup(&path);
        Ok(())
    }

    #[test]
    fn templates_mark_generated_passwords_and_the_engine_fields() -> JobResult<()> {
        let (path, cmds, _) = setup_commands("templates");
        let all = cmds.dispatch("vault.templates", &json!({}))?;
        let login = find(&all, "templates", "id", "login")?;
        let password = find(login, "fields", "name", "password")?;
        assert_eq!(
            password.get("generate").and_then(Value::as_bool),
            Some(true)
        );
        let card = find(&all, "templates", "id", "card")?;
        let number = find(card, "fields", "name", "number")?;
        assert_eq!(number.get("generate").and_then(Value::as_bool), Some(false));
        assert_eq!(
            names(login.get("managed_fields")),
            vec!["hotp_counter", "recovery_used"]
        );
        cleanup(&path);
        Ok(())
    }
}
