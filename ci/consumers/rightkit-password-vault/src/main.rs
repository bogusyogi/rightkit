// rightkit-password-vault 0.2.3 consumed by exact registry pin, outside the workspace.
//
// Proves the public API end to end on a vault file in a fresh temporary directory: create, lock, unlock
// (and its refusals), collections, save, list, reveal, exact-origin matching, a second revision, delete,
// password change, tamper detection, the Secret Key kit form, the generator, and the policy decision.
// Sync (0.2.1): an in-memory vault round trip through `to_bytes`/`open_from_bytes`, a revision moved between two
// devices of one vault as a `RevisionEnvelope`, a concurrent edit that becomes a conflict and its resolution, a
// tombstone that travels and is purged, and an envelope of another vault that is refused.
// With feature `engine`: the `vault.*` command set over an in-memory Secret Key store, the agent hook seam (a stub
// hook that is told its channel and its lock; `agent_unavailable` without one) and the reserved agent collection
// (hidden from list, collections and matches; get, reveal, delete, save and the collection name refused). The
// broker's agent label (`agent_app`) may call exactly `AGENT_METHODS` and none of the window's or the CLI's methods;
// the window and CLI labels get none of the agent endpoint's. The extension label (`extension_app`, 0.2.3) may call exactly
// `EXTENSION_METHODS` and none of the window's, the CLI's or the agent's; a colliding, empty or `*` label gets no endpoint. With feature `broker`: the
// command set hosted on rightkit-daemon under a temporary suite, refusing this unsigned process, and its host-driven lock.
// With feature `client`: the CLI client refuses a host that is not the expected executable (exit 15) and the exit code table.
// Does not prove: the `os-keystore` feature, any OS credential store, any network path, or the format against an independent review.
// State: one file under the OS temporary directory, removed at the end. No network, no process, no user data.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rightkit_password_vault::engine::{
    AgentHook, Caller, Channel, CommandSet, JobError, JobResult, SecretKeyStore, Sink, VaultAccess,
    VaultCommands, VaultHandle, AGENT_COLLECTION, AGENT_METHODS, AGENT_WINDOW_METHODS,
    EXTENSION_METHODS, EXTENSION_ONLY_METHODS, METHODS,
};
use rightkit_password_vault::policy::{
    authorize, path_matches, ApprovalMode, Decision, DenyReason, Grant, Operation, Principal,
    PrincipalStatus, PrincipalType, Request,
};
use rightkit_password_vault::{
    fills_on, generate_password, Error, ImportOutcome, ItemDraft, ItemKind, KdfParams, Origin,
    PasswordOptions, RevisionEnvelope, SecretKey, SecretString, Vault, TOMBSTONE_RETENTION_SECS,
};

const PASSWORD: &str = "correct horse battery staple";

fn login(collection: &str, id: Option<String>, password: &str) -> ItemDraft {
    let mut secrets = BTreeMap::new();
    secrets.insert(
        "password".to_string(),
        SecretString::new(password.to_string()),
    );
    ItemDraft {
        id,
        collection: collection.to_string(),
        kind: ItemKind::Login,
        title: "Example".to_string(),
        username: Some("owner@mail.example".to_string()),
        origins: vec!["https://Login.Example/sign-in?next=1".to_string()],
        fields: BTreeMap::new(),
        secrets,
    }
}

fn vault_file() {
    let dir =
        std::env::temp_dir().join(format!("rk-password-vault-consumer-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("vault.json");

    assert!(
        matches!(
            Vault::create(&path, "short", "Personal", KdfParams::minimum()),
            Err(Error::Invalid { .. })
        ),
        "a short password is refused"
    );
    let (mut vault, kit) =
        Vault::create(&path, PASSWORD, "Personal", KdfParams::minimum()).expect("create");
    assert!(vault.is_unlocked(), "a new vault is unlocked");
    assert!(
        matches!(
            Vault::create(&path, PASSWORD, "Personal", KdfParams::minimum()),
            Err(Error::AlreadyExists)
        ),
        "create never overwrites"
    );

    let personal = vault.collections().expect("collections")[0].id.clone();
    let work = vault.add_collection("Work").expect("add collection").id;
    let saved = vault
        .save(login(&personal, None, "first-secret"), 1_700_000_000)
        .expect("save");
    assert_eq!(saved.revision, 1);
    assert_eq!(
        saved.origins,
        vec!["https://login.example".to_string()],
        "the origin is stored canonical"
    );
    assert_eq!(
        saved.secret_fields,
        vec!["password".to_string()],
        "a summary names secret fields, never their values"
    );
    assert_eq!(
        vault
            .reveal(&saved.id, "password")
            .expect("reveal")
            .expose(),
        "first-secret"
    );
    assert!(
        matches!(vault.reveal(&saved.id, "token"), Err(Error::Unknown(_))),
        "an absent secret field is an error"
    );

    assert_eq!(
        vault
            .matches_for("https://login.example/any/path")
            .expect("match")
            .len(),
        1,
        "the exact origin matches"
    );
    for other in [
        "https://evil-login.example",
        "https://login.example.evil.example",
        "https://sub.login.example",
        "https://login.example:8443",
    ] {
        assert!(
            vault.matches_for(other).expect("match").is_empty(),
            "{other} must not match"
        );
    }
    assert!(
        vault.matches_for("http://login.example").is_err(),
        "a non-https page is refused"
    );

    let second = vault
        .save(
            login(&personal, Some(saved.id.clone()), "second-secret"),
            1_700_000_100,
        )
        .expect("update");
    assert_eq!(second.revision, 2, "an update is a new revision");
    assert_eq!(
        vault
            .reveal(&saved.id, "password")
            .expect("reveal")
            .expose(),
        "second-secret"
    );
    assert!(
        matches!(
            vault.save(login("col_missing", None, "x"), 1),
            Err(Error::Unknown(_))
        ),
        "an unknown collection is refused"
    );
    let in_work = vault
        .save(login(&work, None, "work-secret"), 1_700_000_200)
        .expect("save in work");

    let on_disk = std::fs::read_to_string(&path).expect("read file");
    for plain in [
        "second-secret",
        "work-secret",
        "owner@mail.example",
        "login.example",
        "Example",
        "Personal",
        "Work",
        PASSWORD,
    ] {
        assert!(
            !on_disk.contains(plain),
            "the vault file must not contain {plain:?}"
        );
    }

    vault.lock();
    assert!(
        matches!(vault.list(), Err(Error::Locked)),
        "a locked vault lists nothing"
    );
    assert!(
        matches!(vault.reveal(&saved.id, "password"), Err(Error::Locked)),
        "a locked vault reveals nothing"
    );

    let mut reopened = Vault::open(&path).expect("open");
    assert!(!reopened.is_unlocked(), "an opened vault starts locked");
    assert!(
        matches!(
            reopened.unlock("wrong password here", &kit.secret_key),
            Err(Error::UnlockFailed)
        ),
        "a wrong password fails"
    );
    let other_key = SecretKey::generate().expect("generate");
    assert!(
        matches!(
            reopened.unlock(PASSWORD, &other_key),
            Err(Error::UnlockFailed)
        ),
        "a wrong Secret Key fails"
    );
    let kit_text = kit.secret_key.to_kit_string();
    assert!(
        kit_text.starts_with("RK1-") && kit_text.len() == 3 + 52 + 11,
        "the kit form is RK1 and 52 symbols in groups of five"
    );
    let typed =
        SecretKey::parse(&kit_text.to_lowercase().replace('-', " ")).expect("parse the kit form");
    assert!(
        SecretKey::parse("RK1-AAAAA").is_err(),
        "a short kit string is refused"
    );
    reopened
        .unlock(PASSWORD, &typed)
        .expect("unlock with the typed Secret Key");
    assert_eq!(reopened.list().expect("list").len(), 2);
    assert_eq!(
        reopened
            .collections()
            .expect("collections")
            .iter()
            .map(|c| (c.name.clone(), c.items))
            .collect::<Vec<_>>(),
        vec![("Personal".to_string(), 1), ("Work".to_string(), 1)]
    );

    reopened
        .change_password("a different long password", &typed)
        .expect("change password");
    reopened.delete(&in_work.id).expect("delete");
    let mut again = Vault::open(&path).expect("open again");
    assert!(
        matches!(again.unlock(PASSWORD, &typed), Err(Error::UnlockFailed)),
        "the old password no longer unlocks"
    );
    again
        .unlock("a different long password", &typed)
        .expect("the new password unlocks");
    assert_eq!(
        again.list().expect("list").len(),
        1,
        "the deleted item is gone"
    );

    // Moving a sealed body to another item id must fail authentication, not decrypt.
    let mut doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("read")).expect("json");
    doc["items"][0]["id"] =
        serde_json::Value::String("item_00000000000000000000000000000000".to_string());
    std::fs::write(&path, serde_json::to_vec(&doc).expect("json")).expect("write");
    let mut tampered = Vault::open(&path).expect("open tampered");
    tampered
        .unlock("a different long password", &typed)
        .expect("keys still open");
    assert!(
        matches!(tampered.list(), Err(Error::Authentication)),
        "a moved record fails authentication"
    );

    doc["kdf"]["memory_kib"] = serde_json::Value::from(8);
    std::fs::write(&path, serde_json::to_vec(&doc).expect("json")).expect("write");
    assert!(
        matches!(Vault::open(&path), Err(Error::Format(_))),
        "a file asking for too little key-derivation work is refused"
    );

    std::fs::remove_dir_all(&dir).expect("clean up");
}

fn origins() {
    let saved = [Origin::parse("https://Example.COM./x").expect("parse")];
    assert_eq!(saved[0].to_string(), "https://example.com");
    assert!(fills_on(
        &saved,
        &Origin::parse("https://example.com:443").expect("parse")
    ));
    assert!(!fills_on(
        &saved,
        &Origin::parse("https://example.com:444").expect("parse")
    ));
    for bad in [
        "http://example.com",
        "https://user@example.com",
        "https://",
        "https://exa mple.com",
        "https://example.com:port",
        "https://пример.example",
        "example.com",
    ] {
        assert!(Origin::parse(bad).is_err(), "{bad} must be refused");
    }
}

fn generator() {
    let password = generate_password(PasswordOptions::default()).expect("generate");
    let text = password.expose();
    assert_eq!(text.len(), 20);
    assert!(
        text.bytes().any(|b| b.is_ascii_lowercase())
            && text.bytes().any(|b| b.is_ascii_uppercase())
            && text.bytes().any(|b| b.is_ascii_digit())
            && text.bytes().any(|b| !b.is_ascii_alphanumeric())
    );
    assert_ne!(
        text,
        generate_password(PasswordOptions::default())
            .expect("generate")
            .expose()
    );
    let digits = generate_password(PasswordOptions {
        length: 12,
        lower: false,
        upper: false,
        digits: true,
        symbols: false,
        ..PasswordOptions::default()
    })
    .expect("digits");
    assert!(digits.expose().bytes().all(|b| b.is_ascii_digit()));
    assert!(
        generate_password(PasswordOptions {
            length: 4,
            ..PasswordOptions::default()
        })
        .is_err(),
        "too short is refused"
    );
    assert!(generate_password(PasswordOptions {
        length: 20,
        lower: false,
        upper: false,
        digits: false,
        symbols: false,
        ..PasswordOptions::default()
    })
    .is_err());
    assert_eq!(
        format!("{password:?}"),
        "SecretString(20 bytes)",
        "a secret does not print"
    );
}

fn agent(status: PrincipalStatus) -> Principal {
    Principal {
        id: "agent-1".into(),
        kind: PrincipalType::LocalAgent,
        device_key: vec![1; 32],
        harness: None,
        tenant: None,
        status,
    }
}

fn request(operation: Operation, host: &str, method: Option<&str>, path: Option<&str>) -> Request {
    Request {
        request_id: "req-1".into(),
        task_id: "task-1".into(),
        principal_id: "agent-1".into(),
        operation,
        resource_alias: "github".into(),
        canonical_target: host.into(),
        method: method.map(Into::into),
        canonical_path: path.map(Into::into),
        params: BTreeMap::new(),
        reason: "list pull requests".into(),
        nonce: [0; 16],
        deadline: 2_000,
    }
}

fn grant(expires_at: u64, use_budget: u32, approval_mode: ApprovalMode) -> Grant {
    Grant {
        id: "grant-1".into(),
        principal_id: "agent-1".into(),
        resource_id: "res-github".into(),
        operation: Operation::ConnectorCall,
        audience: "api.github.example".into(),
        allowed_methods: vec!["GET".into()],
        path_templates: vec!["/repos/{owner}/{repo}/pulls".into()],
        expires_at,
        use_budget,
        approval_mode,
        policy_version: 1,
        max_response_bytes: 1 << 20,
        network_profile: "public".into(),
    }
}

fn policy() {
    let active = agent(PrincipalStatus::Active);
    let call = |host: &str, method: &str, path: &str| {
        request(Operation::ConnectorCall, host, Some(method), Some(path))
    };
    let good = call("api.github.example", "GET", "/repos/acme/app/pulls");
    let standing = [grant(5_000, 3, ApprovalMode::Standing)];
    let decide = |r: &Request, grants: &[Grant]| authorize(1_000, r, "res-github", &active, grants);

    assert_eq!(
        decide(&good, &standing),
        Decision::Allow {
            grant_id: "grant-1".into()
        }
    );
    assert_eq!(
        decide(&good, &[]),
        Decision::ApprovalRequired,
        "no grant means approval, never access"
    );
    assert_eq!(
        decide(&good, &[grant(500, 3, ApprovalMode::Standing)]),
        Decision::ApprovalRequired,
        "an expired grant does not allow"
    );
    assert_eq!(
        decide(&good, &[grant(5_000, 0, ApprovalMode::Standing)]),
        Decision::ApprovalRequired,
        "a spent grant does not allow"
    );
    assert_eq!(
        decide(&good, &[grant(5_000, 3, ApprovalMode::FreshEveryUse)]),
        Decision::ApprovalRequired,
        "fresh-every-use always asks"
    );
    assert_eq!(
        decide(
            &call("api.other.example", "GET", "/repos/acme/app/pulls"),
            &standing
        ),
        Decision::ApprovalRequired,
        "another host is not covered"
    );
    assert_eq!(
        decide(
            &call("api.github.example", "DELETE", "/repos/acme/app/pulls"),
            &standing
        ),
        Decision::ApprovalRequired,
        "another method is not covered"
    );
    assert_eq!(
        decide(
            &call("api.github.example", "GET", "/repos/acme/app/issues"),
            &standing
        ),
        Decision::ApprovalRequired,
        "another path is not covered"
    );
    assert_eq!(
        decide(
            &request(Operation::ConnectorCall, "api.github.example", None, None),
            &standing
        ),
        Decision::Deny {
            reason: DenyReason::IncompleteRequest
        }
    );
    for never in [
        Operation::RevealPlaintext,
        Operation::ManageCredential,
        Operation::RunProfile,
    ] {
        assert_eq!(
            decide(&request(never, "api.github.example", None, None), &standing),
            Decision::Deny {
                reason: DenyReason::OperationNeverAllowed
            },
            "an agent never gets {never:?}"
        );
    }
    assert_eq!(
        authorize(
            1_000,
            &good,
            "res-github",
            &agent(PrincipalStatus::Revoked),
            &standing
        ),
        Decision::Deny {
            reason: DenyReason::PrincipalRevoked
        }
    );
    assert_eq!(
        authorize(3_000, &good, "res-github", &active, &standing),
        Decision::Deny {
            reason: DenyReason::DeadlinePassed
        }
    );
    let mut other = agent(PrincipalStatus::Active);
    other.id = "agent-2".into();
    assert_eq!(
        authorize(1_000, &good, "res-github", &other, &standing),
        Decision::Deny {
            reason: DenyReason::PrincipalMismatch
        }
    );

    assert!(path_matches(
        "/repos/{owner}/{repo}/pulls",
        "/repos/acme/app/pulls"
    ));
    for bad in [
        "/repos/acme/app/pulls/1",
        "/repos/acme//pulls",
        "/repos/acme/../pulls",
        "/repos/acme/app/pulls?x=1",
        "/repos/acme%2Fapp/x/pulls",
        "repos/acme/app/pulls",
    ] {
        assert!(
            !path_matches("/repos/{owner}/{repo}/pulls", bad),
            "{bad} must not match"
        );
    }
}

#[derive(Clone, Default)]
struct MemoryKeys(Arc<Mutex<Option<Vec<u8>>>>);

impl SecretKeyStore for MemoryKeys {
    fn load(&self) -> Result<Option<zeroize::Zeroizing<Vec<u8>>>, String> {
        Ok(self
            .0
            .lock()
            .expect("lock")
            .clone()
            .map(zeroize::Zeroizing::new))
    }

    fn save(&self, key: &[u8]) -> Result<(), String> {
        *self.0.lock().expect("lock") = Some(key.to_vec());
        Ok(())
    }
}

fn engine() {
    let dir = std::env::temp_dir().join(format!("rk-password-vault-engine-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("vault.json");
    let sink: Sink = Arc::new(|_| {});
    let keys = MemoryKeys::default();
    let commands = VaultCommands::new(&path, KdfParams::minimum(), Box::new(keys.clone()));
    let call = |c: &VaultCommands, method: &str, params: serde_json::Value| {
        c.call(method, &params, false, &sink)
    };
    let code = |r: Result<serde_json::Value, rightkit_password_vault::engine::JobError>| {
        r.expect_err("must refuse").code
    };

    assert_eq!(
        call(&commands, "vault.status", serde_json::json!({})).expect("status")["exists"],
        false
    );
    assert_eq!(
        code(call(&commands, "vault.list", serde_json::json!({}))),
        "no_vault"
    );
    let created = call(
        &commands,
        "vault.create",
        serde_json::json!({ "password": PASSWORD }),
    )
    .expect("create");
    let kit = created["secret_key"]
        .as_str()
        .expect("the kit string is returned once")
        .to_string();
    let status = call(&commands, "vault.status", serde_json::json!({})).expect("status");
    assert_eq!(status["device_unlock"]["state"], "unsupported");
    assert_eq!(status["device_unlock"]["less_protected"], false);
    for method in [
        "vault.unlock_device",
        "vault.enroll_device",
        "vault.unenroll_device",
    ] {
        assert_eq!(
            code(call(&commands, method, serde_json::json!({}))),
            "device_unsupported",
            "{method} refuses when the host keeps no device key"
        );
    }
    assert!(kit.starts_with("RK1-"));
    let collection = call(&commands, "vault.collections", serde_json::json!({}))
        .expect("collections")["collections"][0]["id"]
        .as_str()
        .expect("id")
        .to_string();
    let generated = call(
        &commands,
        "vault.generate",
        serde_json::json!({ "length": 24 }),
    )
    .expect("generate")["value"]
        .as_str()
        .expect("value")
        .to_string();
    assert_eq!(generated.len(), 24);
    let saved = call(
        &commands,
        "vault.save",
        serde_json::json!({ "collection": collection, "kind": "login", "title": "Example", "username": "owner@mail.example", "origins": ["https://login.example"], "secrets": { "password": generated } }),
    )
    .expect("save");
    let id = saved["id"].as_str().expect("id").to_string();
    // The capture queue (0.2.3): the window channel cannot feed it, and the queue it may take from is empty.
    assert_eq!(
        code(call(
            &commands,
            "vault.capture",
            serde_json::json!({ "origin": "https://login.example", "username": "a", "password": "p", "title": "t" }),
        )),
        "forbidden",
        "only the extension channel may capture"
    );
    assert_eq!(
        call(&commands, "vault.capture.take", serde_json::json!({})).expect("take")["captures"],
        serde_json::json!([]),
        "nothing was queued"
    );
    assert!(
        !saved.to_string().contains(&generated),
        "a summary carries no secret value"
    );
    let listed = call(&commands, "vault.list", serde_json::json!({})).expect("list");
    assert!(
        !listed.to_string().contains(&generated)
            && listed["items"].as_array().expect("items").len() == 1
    );
    assert_eq!(
        call(
            &commands,
            "vault.reveal",
            serde_json::json!({ "id": id, "field": "password" })
        )
        .expect("reveal")["value"],
        generated
    );
    assert_eq!(
        call(
            &commands,
            "vault.matches",
            serde_json::json!({ "url": "https://login.example/x" })
        )
        .expect("matches")["items"]
            .as_array()
            .expect("items")
            .len(),
        1
    );
    assert_eq!(
        code(call(
            &commands,
            "vault.save",
            serde_json::json!({ "collection": collection, "kind": "wallet", "title": "x" })
        )),
        "invalid"
    );
    assert_eq!(
        commands
            .call(
                "vault.delete",
                &serde_json::json!({ "id": id }),
                true,
                &sink
            )
            .expect("dry run")["dry_run"],
        true,
        "a dry run changes nothing"
    );

    assert_eq!(
        call(&commands, "vault.lock", serde_json::json!({})).expect("lock")["unlocked"],
        false
    );
    assert_eq!(
        code(call(
            &commands,
            "vault.reveal",
            serde_json::json!({ "id": id, "field": "password" })
        )),
        "locked"
    );
    assert_eq!(
        code(call(
            &commands,
            "vault.unlock",
            serde_json::json!({ "password": "not the password" })
        )),
        "unlock_failed"
    );
    assert_eq!(
        call(
            &commands,
            "vault.unlock",
            serde_json::json!({ "password": PASSWORD })
        )
        .expect("unlock with the stored Secret Key")["unlocked"],
        true
    );

    // A second device: the same file, no Secret Key until the owner types it from the kit.
    let second = VaultCommands::new(&path, KdfParams::minimum(), Box::new(MemoryKeys::default()));
    assert_eq!(
        code(call(
            &second,
            "vault.unlock",
            serde_json::json!({ "password": PASSWORD })
        )),
        "secret_key_needed"
    );
    assert_eq!(
        call(
            &second,
            "vault.unlock",
            serde_json::json!({ "password": PASSWORD, "secret_key": kit })
        )
        .expect("unlock from the kit")["has_secret_key"],
        true
    );
    assert_eq!(
        call(&second, "vault.delete", serde_json::json!({ "id": id })).expect("delete")["deleted"],
        true
    );
    assert_eq!(
        code(call(&second, "vault.nothing", serde_json::json!({}))),
        "unknown_method"
    );
    std::fs::remove_dir_all(&dir).expect("clean up");
}

/// A hook that records what it is told and answers nothing secret.
#[derive(Default)]
struct StubHook {
    handle: Mutex<Option<VaultHandle>>,
    attached: AtomicUsize,
    locks: AtomicUsize,
    calls: Mutex<Vec<(Channel, u64, String)>>,
}

impl AgentHook for StubHook {
    fn call(
        &self,
        caller: &Caller<'_>,
        method: &str,
        _params: &serde_json::Value,
        _vault: &VaultAccess<'_>,
    ) -> JobResult<serde_json::Value> {
        self.calls
            .lock()
            .expect("lock")
            .push((caller.channel, caller.conn, method.to_string()));
        Ok(serde_json::json!({ "seen": method }))
    }

    fn on_lock(&self) {
        self.locks.fetch_add(1, Ordering::SeqCst);
    }

    fn attach_vault(&self, handle: VaultHandle) {
        self.attached.fetch_add(1, Ordering::SeqCst);
        *self.handle.lock().expect("lock") = Some(handle);
    }
}

fn agent_hook() {
    let dir = std::env::temp_dir().join(format!(
        "rk-password-vault-agent-seam-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("vault.json");
    let sink: Sink = Arc::new(|_| {});
    let code = |r: Result<serde_json::Value, JobError>| r.expect_err("must refuse").code;
    let agent_methods: Vec<&str> = METHODS
        .iter()
        .copied()
        .filter(|m| m.starts_with("vault.agent."))
        .collect();

    // Method lists do not drift: every agent method is in METHODS once, in exactly one of the two lists, and
    // METHODS has no other `vault.agent.` entry.
    assert_eq!(AGENT_METHODS.len(), 9);
    assert_eq!(AGENT_WINDOW_METHODS.len(), 6);
    assert_eq!(agent_methods.len(), 15);
    for method in AGENT_METHODS.iter().chain(AGENT_WINDOW_METHODS) {
        assert_eq!(
            METHODS.iter().filter(|m| *m == method).count(),
            1,
            "{method} is in METHODS once"
        );
    }
    for method in &agent_methods {
        assert!(
            AGENT_METHODS.contains(method) != AGENT_WINDOW_METHODS.contains(method),
            "{method} is in exactly one of the two lists"
        );
    }

    // No hook: every agent method answers agent_unavailable and nothing else is touched.
    let bare = VaultCommands::new(&path, KdfParams::minimum(), Box::new(MemoryKeys::default()));
    for method in &agent_methods {
        assert_eq!(
            code(bare.call(method, &serde_json::json!({}), false, &sink)),
            "agent_unavailable",
            "{method} without a hook"
        );
    }
    assert!(!path.exists(), "an agent call creates no vault file");

    // A hook is given the vault once and is told its channel; the window's stdio channel is `Window`.
    let stub = Arc::new(StubHook::default());
    let commands = VaultCommands::new(&path, KdfParams::minimum(), Box::new(MemoryKeys::default()))
        .with_agent(stub.clone());
    assert_eq!(
        stub.attached.load(Ordering::SeqCst),
        1,
        "attach_vault runs once"
    );
    for method in &agent_methods {
        assert_eq!(
            commands
                .call(method, &serde_json::json!({}), false, &sink)
                .expect("the hook answers")["seen"],
            *method
        );
    }
    assert_eq!(
        commands
            .call("vault.agent.decide", &serde_json::json!({}), true, &sink)
            .expect("dry run")["dry_run"],
        true,
        "a dry run does not reach the hook"
    );
    {
        let calls = stub.calls.lock().expect("lock");
        assert_eq!(calls.len(), 15);
        assert!(
            calls
                .iter()
                .all(|(channel, conn, _)| *channel == Channel::Window && *conn == u64::MAX),
            "the stdio channel is the window and has the reserved connection id"
        );
    }
    assert!(!path.exists(), "a hook call creates no vault file either");

    let call =
        |method: &str, params: serde_json::Value| commands.call(method, &params, false, &sink);
    call("vault.create", serde_json::json!({ "password": PASSWORD })).expect("create");
    let personal = call("vault.collections", serde_json::json!({})).expect("collections")
        ["collections"][0]["id"]
        .as_str()
        .expect("id")
        .to_string();
    let visible = call(
        "vault.save",
        serde_json::json!({ "collection": personal, "kind": "login", "title": "Visible", "origins": ["https://visible.example"], "secrets": { "password": "visible-secret" } }),
    )
    .expect("save")["id"]
        .as_str()
        .expect("id")
        .to_string();

    // The hook writes its sealed state into the reserved collection through its own handle.
    let handle = stub
        .handle
        .lock()
        .expect("lock")
        .clone()
        .expect("the hook was given the vault handle");
    let to_job = |e: Error| JobError::new("vault", e.to_string());
    let (reserved_collection, reserved_item) = handle
        .access()
        .with(|vault| {
            let collection = vault.add_collection(AGENT_COLLECTION).map_err(to_job)?;
            let mut secrets = BTreeMap::new();
            secrets.insert(
                "state".to_string(),
                SecretString::new("reserved-canary-value".to_string()),
            );
            let item = vault
                .save(
                    ItemDraft {
                        id: None,
                        collection: collection.id.clone(),
                        kind: ItemKind::Note,
                        title: "managed".to_string(),
                        username: None,
                        origins: vec!["https://reserved.example".to_string()],
                        fields: BTreeMap::new(),
                        secrets,
                    },
                    1_700_000_000,
                )
                .map_err(to_job)?;
            Ok((collection.id, item.id))
        })
        .expect("the hook can write its own collection");

    let collections = call("vault.collections", serde_json::json!({})).expect("collections");
    let names: Vec<&str> = collections["collections"]
        .as_array()
        .expect("collections")
        .iter()
        .filter_map(|c| c["name"].as_str())
        .collect();
    assert_eq!(
        names,
        vec!["Personal"],
        "the reserved collection is not listed"
    );
    let listed = call("vault.list", serde_json::json!({})).expect("list");
    assert_eq!(listed["items"].as_array().expect("items").len(), 1);
    assert!(
        !listed.to_string().contains(&reserved_item),
        "the reserved item is not listed"
    );
    let matched = |url: &str| {
        call("vault.matches", serde_json::json!({ "url": url })).expect("matches")["items"]
            .as_array()
            .expect("items")
            .len()
    };
    assert_eq!(matched("https://visible.example"), 1);
    assert_eq!(
        matched("https://reserved.example"),
        0,
        "the reserved item does not match"
    );
    assert_eq!(
        call("vault.get", serde_json::json!({ "id": visible })).expect("get")["title"],
        "Visible"
    );

    for (method, params) in [
        ("vault.get", serde_json::json!({ "id": reserved_item })),
        (
            "vault.reveal",
            serde_json::json!({ "id": reserved_item, "field": "state" }),
        ),
        ("vault.delete", serde_json::json!({ "id": reserved_item })),
        (
            "vault.save",
            serde_json::json!({ "collection": reserved_collection, "kind": "note", "title": "x" }),
        ),
        (
            "vault.save",
            serde_json::json!({ "id": reserved_item, "collection": personal, "kind": "note", "title": "moved" }),
        ),
        (
            "vault.collection.add",
            serde_json::json!({ "name": AGENT_COLLECTION }),
        ),
        (
            "vault.collection.add",
            serde_json::json!({ "name": format!("  {AGENT_COLLECTION} ") }),
        ),
    ] {
        assert_eq!(
            code(call(method, params)),
            "reserved",
            "{method} on the reserved collection"
        );
    }
    // Refused means untouched: the item is still in its collection with its value.
    handle
        .access()
        .with(|vault| {
            assert_eq!(
                vault
                    .reveal(&reserved_item, "state")
                    .map_err(to_job)?
                    .expose(),
                "reserved-canary-value"
            );
            assert_eq!(
                vault.get(&reserved_item).map_err(to_job)?.collection,
                reserved_collection
            );
            assert_eq!(vault.get(&reserved_item).map_err(to_job)?.revision, 1);
            Ok(())
        })
        .expect("the reserved item is untouched");

    // A fresh vault may not start with the reserved name either, and no file is made.
    let other = dir.join("other.json");
    let fresh = VaultCommands::new(
        &other,
        KdfParams::minimum(),
        Box::new(MemoryKeys::default()),
    );
    assert_eq!(
        code(fresh.call(
            "vault.create",
            &serde_json::json!({ "password": PASSWORD, "collection": AGENT_COLLECTION }),
            false,
            &sink
        )),
        "reserved"
    );
    assert!(!other.exists());

    // The hook is told about every lock, and a locked vault answers as before.
    assert_eq!(stub.locks.load(Ordering::SeqCst), 0);
    call("vault.lock", serde_json::json!({})).expect("lock");
    assert_eq!(
        stub.locks.load(Ordering::SeqCst),
        1,
        "vault.lock tells the hook"
    );
    assert_eq!(
        code(call("vault.get", serde_json::json!({ "id": visible }))),
        "locked"
    );
    assert_eq!(
        code(call(
            "vault.reveal",
            serde_json::json!({ "id": reserved_item, "field": "state" })
        )),
        "locked"
    );
    commands.shutdown();
    assert_eq!(
        stub.locks.load(Ordering::SeqCst),
        2,
        "shutdown tells the hook"
    );
    drop(handle);
    std::fs::remove_dir_all(&dir).expect("clean up");
}

fn broker() {
    use rightkit_daemon::{Client, PeerPolicy, Suite, ERROR_FORBIDDEN};
    use rightkit_password_vault::broker::{Broker, BrokerConfig, CLI_METHODS};

    let dir = std::env::temp_dir().join(format!("rk-password-vault-broker-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let suite = Suite::at(dir.join("suite")).expect("suite");
    let commands = VaultCommands::new(
        dir.join("vault.rkv"),
        KdfParams::minimum(),
        Box::new(MemoryKeys::default()),
    );
    // A policy that names no signer refuses every peer: this consumer is unsigned, so every call is refused.
    let cfg = BrokerConfig::new(
        "rk-vault-consumer",
        "0.2.0",
        "rk-window",
        "rk-cli",
        PeerPolicy::default(),
    )
    .agent_app("rk-agent")
    .extension_app("rk-extension");
    let broker = Broker::start(&suite, commands, cfg).expect("broker starts");
    assert!(broker.idle_lock_running(), "the idle lock runs");
    assert!(
        !CLI_METHODS.contains(&"vault.reveal"),
        "the CLI may never reveal"
    );
    assert!(
        !CLI_METHODS.contains(&"vault.unlock"),
        "the CLI may never unlock"
    );
    for method in [
        "vault.unlock_device",
        "vault.enroll_device",
        "vault.unenroll_device",
    ] {
        assert!(!CLI_METHODS.contains(&method), "the CLI may never {method}");
    }

    let cli = Client::connect(&suite, "rk-vault-consumer", "rk-cli").expect("connect as the CLI");
    let refused = cli
        .call("vault.status", serde_json::json!({}))
        .expect_err("an unsigned caller is refused");
    assert_eq!(refused.code, ERROR_FORBIDDEN);
    let not_listed = cli
        .call("vault.reveal", serde_json::json!({}))
        .expect_err("reveal is not on the CLI list");
    assert_ne!(not_listed.code, "", "a refusal carries a code");

    // The method list each label is given (the `hello` answer is the allowlist, nothing else).
    let listed = |client: &Client| -> BTreeSet<String> {
        client.hello()["methods"]
            .as_array()
            .expect("hello carries the method list")
            .iter()
            .filter_map(|m| m.as_str().map(str::to_string))
            .collect()
    };
    let owned =
        |names: &[&str]| -> BTreeSet<String> { names.iter().map(|m| m.to_string()).collect() };
    let window =
        Client::connect(&suite, "rk-vault-consumer", "rk-window").expect("connect as the window");
    let agent =
        Client::connect(&suite, "rk-vault-consumer", "rk-agent").expect("connect as the agent");
    let extension = Client::connect(&suite, "rk-vault-consumer", "rk-extension")
        .expect("connect as the extension");

    assert_eq!(
        listed(&extension),
        owned(EXTENSION_METHODS),
        "the extension label may call exactly EXTENSION_METHODS"
    );
    assert_eq!(EXTENSION_METHODS.len(), 4);
    assert_eq!(EXTENSION_ONLY_METHODS, ["vault.capture"]);
    for method in EXTENSION_METHODS {
        assert_eq!(
            METHODS.iter().filter(|m| *m == method).count(),
            1,
            "{method} is in METHODS once"
        );
        assert!(
            !AGENT_METHODS.contains(method) && !AGENT_WINDOW_METHODS.contains(method),
            "{method} is no agent method"
        );
    }
    for method in METHODS {
        if !EXTENSION_METHODS.contains(method) {
            assert!(
                !listed(&extension).contains(*method),
                "the extension label does not get {method}"
            );
        }
    }
    for never in [
        "vault.list",
        "vault.get",
        "vault.save",
        "vault.delete",
        "vault.unlock",
        "vault.unlock_device",
        "vault.lock",
        "vault.generate",
        "vault.create",
        "vault.capture.take",
    ] {
        assert!(
            !listed(&extension).contains(never),
            "the extension label never gets {never}"
        );
    }
    for method in CLI_METHODS {
        assert_eq!(
            listed(&extension).contains(*method),
            EXTENSION_METHODS.contains(method),
            "the extension shares only its own methods with the CLI: {method}"
        );
    }
    assert_eq!(
        listed(&agent),
        owned(AGENT_METHODS),
        "the agent label may call exactly AGENT_METHODS"
    );
    assert_eq!(
        listed(&cli),
        owned(CLI_METHODS),
        "the CLI list is unchanged and has no agent method"
    );
    let window_methods = listed(&window);
    for method in AGENT_METHODS {
        assert!(
            !window_methods.contains(*method),
            "the window label does not get the agent endpoint's {method}"
        );
    }
    for method in METHODS {
        assert_eq!(
            window_methods.contains(*method),
            !AGENT_METHODS.contains(method) && !EXTENSION_ONLY_METHODS.contains(method),
            "the window label gets every method but the agent endpoint's and the extension's own: {method}"
        );
    }
    for (who, methods) in [
        ("window", &window_methods),
        ("cli", &listed(&cli)),
        ("agent", &listed(&agent)),
    ] {
        assert!(
            !methods.contains("vault.capture"),
            "the {who} label does not get vault.capture"
        );
    }
    assert!(window_methods.contains("vault.capture.take"));
    assert!(!listed(&agent).contains("vault.capture.take"));
    for method in AGENT_WINDOW_METHODS {
        assert!(
            window_methods.contains(*method),
            "the window label keeps the window-only {method}"
        );
        assert!(!listed(&agent).contains(*method));
        assert!(!listed(&cli).contains(*method));
    }

    // The agent label cannot reach a window method, a CLI-only call or a window-only agent method: the daemon
    // refuses before the handler runs.
    for method in [
        "vault.agent.approvals",
        "vault.agent.decide",
        "vault.agent.principals",
        "vault.agent.pair",
        "vault.agent.revoke",
        "vault.agent.receipts",
        "vault.reveal",
        "vault.save",
        "vault.list",
        "vault.unlock",
        "vault.lock",
        "vault.status",
        "vault.generate",
        "vault.delete",
        "vault.unlock_device",
    ] {
        assert_eq!(
            agent
                .call(method, serde_json::json!({}))
                .expect_err("the agent label is refused")
                .code,
            "request_not_allowed",
            "{method} as the agent label"
        );
    }
    // The window and the CLI cannot call the agent endpoint's methods either.
    for method in AGENT_METHODS {
        for (who, client) in [("window", &window), ("cli", &cli)] {
            assert_eq!(
                client
                    .call(method, serde_json::json!({}))
                    .expect_err("refused")
                    .code,
                "request_not_allowed",
                "{method} as the {who} label"
            );
        }
    }
    // The extension label cannot reach anything off its list: the daemon refuses before the handler runs.
    for method in METHODS {
        if EXTENSION_METHODS.contains(method) {
            continue;
        }
        assert_eq!(
            extension
                .call(method, serde_json::json!({}))
                .expect_err("the extension label is refused")
                .code,
            "request_not_allowed",
            "{method} as the extension label"
        );
    }
    // The window, the CLI and the agent cannot capture.
    for (who, client) in [("window", &window), ("cli", &cli), ("agent", &agent)] {
        assert_eq!(
            client
                .call("vault.capture", serde_json::json!({}))
                .expect_err("refused")
                .code,
            "request_not_allowed",
            "vault.capture as the {who} label"
        );
    }
    // An on-list extension call reaches the handler, which refuses this unsigned process.
    for method in EXTENSION_METHODS {
        assert_eq!(
            extension
                .call(method, serde_json::json!({}))
                .expect_err("unsigned")
                .code,
            ERROR_FORBIDDEN,
            "{method} as the extension label"
        );
    }
    // An agent method is allowed to the agent label, so it reaches the handler, which refuses this unsigned process.
    assert_eq!(
        agent
            .call("vault.agent.hello", serde_json::json!({}))
            .expect_err("unsigned")
            .code,
        ERROR_FORBIDDEN
    );

    // A second broker: an agent label equal to the window's, the CLI's, empty or `*` is ignored (fail closed), and
    // with none set there is no agent endpoint at all.
    for (n, label) in [Some("rk-window"), Some("rk-cli"), Some(""), Some("*"), None]
        .into_iter()
        .enumerate()
    {
        let service = format!("rk-vault-consumer-{n}");
        let commands = VaultCommands::new(
            dir.join(format!("vault-{n}.rkv")),
            KdfParams::minimum(),
            Box::new(MemoryKeys::default()),
        );
        let mut cfg = BrokerConfig::new(
            &service,
            "0.2.0",
            "rk-window",
            "rk-cli",
            PeerPolicy::default(),
        );
        if let Some(label) = label {
            cfg = cfg.agent_app(label);
        }
        let second = Broker::start(&suite, commands, cfg).expect("second broker starts");
        let cli = Client::connect(&suite, &service, "rk-cli").expect("connect as the CLI");
        let window = Client::connect(&suite, &service, "rk-window").expect("connect as the window");
        assert_eq!(
            listed(&cli),
            owned(CLI_METHODS),
            "label {label:?}: the CLI list is unchanged"
        );
        assert!(
            AGENT_METHODS
                .iter()
                .all(|m| !listed(&window).contains(*m) && !listed(&cli).contains(*m)),
            "label {label:?}: nobody got the agent endpoint's methods"
        );
        assert!(
            Client::connect(&suite, &service, "rk-agent").is_err(),
            "label {label:?}: an app that is not on the allowlist cannot connect"
        );
        drop((cli, window));
        drop(second);
    }

    // Extension labels that must give no endpoint: the window's, the CLI's, the agent's, empty and `*`. With the agent's
    // label the agent endpoint is dropped as well, whichever call came first.
    for (n, label) in ["rk-window", "rk-cli", "rk-agent", "", "*"]
        .into_iter()
        .enumerate()
    {
        for agent_first in [true, false] {
            let service = format!("rk-vault-extension-{n}-{agent_first}");
            let commands = VaultCommands::new(
                dir.join(format!("vault-ext-{n}-{agent_first}.rkv")),
                KdfParams::minimum(),
                Box::new(MemoryKeys::default()),
            );
            let cfg = BrokerConfig::new(
                &service,
                "0.2.0",
                "rk-window",
                "rk-cli",
                PeerPolicy::default(),
            );
            let cfg = if agent_first {
                cfg.agent_app("rk-agent").extension_app(label)
            } else {
                cfg.extension_app(label).agent_app("rk-agent")
            };
            let second = Broker::start(&suite, commands, cfg).expect("extension broker starts");
            let cli = Client::connect(&suite, &service, "rk-cli").expect("connect as the CLI");
            let window =
                Client::connect(&suite, &service, "rk-window").expect("connect as the window");
            assert_eq!(
                listed(&cli),
                owned(CLI_METHODS),
                "extension label {label:?}: the CLI list is unchanged"
            );
            assert!(
                !listed(&window).contains("vault.capture"),
                "extension label {label:?}: the window got vault.capture"
            );
            assert!(
                Client::connect(&suite, &service, "rk-extension").is_err(),
                "extension label {label:?}: an unlisted app cannot connect"
            );
            assert_eq!(
                Client::connect(&suite, &service, "rk-agent").is_ok(),
                label != "rk-agent",
                "extension label {label:?}: the agent endpoint is dropped only on a collision"
            );
            drop((cli, window));
            drop(second);
        }
    }

    broker.lock_now().expect("lock on the host's signal");
    assert_eq!(broker.idle_state()["armed"], false);
    drop((cli, window, agent, extension));
    drop(broker);
    std::fs::remove_dir_all(&dir).expect("clean up");
}

fn client() {
    use rightkit_daemon::{HostExpectation, PeerPolicy, Suite};
    use rightkit_password_vault::broker::{Broker, BrokerConfig};
    use rightkit_password_vault::client::{describe, ClientOptions, Outcome, Status, VaultClient};

    for (status, code, name) in [
        (Status::Ok, 0, "ok"),
        (Status::ApprovalRequired, 10, "approval_required"),
        (Status::Denied, 11, "denied"),
        (Status::Unavailable, 12, "unavailable"),
        (Status::Expired, 13, "expired"),
        (Status::InvalidRequest, 14, "invalid_request"),
        (Status::TransportFailure, 15, "transport_failure"),
    ] {
        assert_eq!(status.exit_code(), code, "{name} exit code");
        assert_eq!(
            serde_json::to_value(status).expect("status json"),
            serde_json::json!(name),
            "{name} serialises snake_case"
        );
    }

    let ok = Outcome::ok(
        "abc".to_string(),
        serde_json::json!({ "value": "hunter2-generated" }),
    );
    assert_eq!(ok.exit_code(), 0);
    assert!(
        !format!("{ok:?}").contains("hunter2-generated"),
        "Debug hides the result"
    );
    let failed = Outcome::failure("abc".to_string(), Status::Unavailable, "locked");
    let json: serde_json::Value =
        serde_json::from_str(&failed.to_json().expect("json")).expect("parse");
    assert_eq!(json["version"], 1);
    assert_eq!(json["status"], "unavailable");
    assert_eq!(json["error_code"], "locked");
    assert!(
        json.get("result").is_none()
            && json.get("receipt_id").is_none()
            && json.get("expires_at").is_none(),
        "absent optional fields are left out"
    );
    assert_eq!(failed.description(), Some(describe("locked")));

    let dir = std::env::temp_dir().join(format!("rk-password-vault-client-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let suite = Suite::at(dir.join("suite")).expect("suite");

    // No broker is running in this suite yet: nothing to talk to is `unavailable`, not a transport fault.
    let nobody = ClientOptions::new(
        "rk-vault-client",
        "rk-cli",
        HostExpectation::executable(dir.join("engine")),
    )
    .suite(suite.clone())
    .deadline(std::time::Duration::from_secs(5));
    let absent = VaultClient::connect(&nobody)
        .err()
        .expect("no engine, no client");
    assert_eq!(absent.status, Status::Unavailable);
    assert_eq!(absent.exit_code(), 12);
    assert_eq!(absent.error_code.as_deref(), Some("service_unavailable"));

    let commands = VaultCommands::new(
        dir.join("vault.rkv"),
        KdfParams::minimum(),
        Box::new(MemoryKeys::default()),
    );
    let cfg = BrokerConfig::new(
        "rk-vault-client",
        "0.2.0",
        "rk-window",
        "rk-cli",
        PeerPolicy::default(),
    );
    let broker = Broker::start(&suite, commands, cfg).expect("broker starts");

    // The host is this very process, and the expectation names a path that is not it: the client must refuse
    // before sending a byte, report transport failure, and not panic.
    let wrong = ClientOptions::new(
        "rk-vault-client",
        "rk-cli",
        HostExpectation::executable(dir.join("not-the-engine")),
    )
    .suite(suite.clone())
    .deadline(std::time::Duration::from_secs(5));
    let refused = VaultClient::connect(&wrong)
        .err()
        .expect("a host that is not the expected program is refused");
    assert_eq!(refused.status, Status::TransportFailure);
    assert_eq!(refused.exit_code(), 15);
    assert_eq!(refused.error_code.as_deref(), Some("host_identity"));
    assert!(refused.result.is_none(), "a refusal carries no result");
    assert_eq!(
        refused.request_id.len(),
        32,
        "a request id is 128 bits of hex"
    );
    assert_eq!(refused.version, 1);

    // An expectation that names no path matches nothing and fails closed.
    let empty = ClientOptions::new(
        "rk-vault-client",
        "rk-cli",
        HostExpectation::any_of(Vec::<std::path::PathBuf>::new()),
    )
    .suite(suite.clone());
    assert_eq!(
        VaultClient::connect(&empty)
            .err()
            .expect("fails closed")
            .exit_code(),
        15
    );

    drop(broker);
    std::fs::remove_dir_all(&dir).expect("clean up");
}

/// Two devices of one vault, both in memory, exchanging revisions the way the sync layer carries them.
fn sync() {
    let (mut a, kit) = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())
        .expect("create in memory");
    let personal = a.collections().expect("collections")[0].id.clone();
    let mut b = Vault::open_from_bytes(&a.to_bytes().expect("to_bytes")).expect("open_from_bytes");
    assert!(!b.is_unlocked(), "a vault opened from bytes starts locked");
    b.unlock(PASSWORD, &kit.secret_key)
        .expect("the second device unlocks");
    assert!(
        !String::from_utf8_lossy(&a.to_bytes().expect("bytes")).contains("Personal"),
        "the bytes are sealed"
    );

    // A writes; the revision moves to B as an envelope.
    let first = a
        .save(login(&personal, None, "shared-secret"), 1_700_000_000)
        .expect("save on A");
    let rev1 = a.primary_revision(&first.id).expect("primary revision");
    let envelope = a.export_revision(&first.id, &rev1).expect("export");
    let bytes = envelope.to_bytes().expect("envelope bytes");
    assert!(
        !String::from_utf8_lossy(&bytes).contains("shared-secret"),
        "an envelope carries ciphertext only"
    );
    let carried = RevisionEnvelope::from_bytes(&bytes).expect("envelope parses");
    assert_eq!(carried.item(), first.id);
    assert_eq!(carried.revision(), rev1);
    assert!(!carried.is_tombstone());
    let report = b
        .import_revision(&carried, 1_700_000_001)
        .expect("import on B");
    assert_eq!(report.outcome, ImportOutcome::Attached);
    assert_eq!(
        b.reveal(&first.id, "password")
            .expect("reveal on B")
            .expose(),
        "shared-secret"
    );
    assert_eq!(
        b.import_revision(&carried, 1_700_000_002)
            .expect("again")
            .outcome,
        ImportOutcome::AlreadyKnown,
        "a replayed envelope changes nothing"
    );

    // Both edit the same revision offline: a conflict after the exchange.
    a.save(
        login(&personal, Some(first.id.clone()), "from-a"),
        1_700_000_100,
    )
    .expect("edit on A");
    b.save(
        login(&personal, Some(first.id.clone()), "from-b"),
        1_700_000_101,
    )
    .expect("edit on B");
    let rev_a = a.primary_revision(&first.id).expect("A head");
    let rev_b = b.primary_revision(&first.id).expect("B head");
    assert_ne!(rev_a, rev_b);
    // Export each head as it is written: a revision that gains a child keeps no sealed content to export.
    let from_a = a.export_revision(&first.id, &rev_a).expect("export A");
    let from_b = b.export_revision(&first.id, &rev_b).expect("export B");
    assert_eq!(
        b.import_revision(&from_a, 1_700_000_150)
            .expect("import A on B")
            .heads,
        2
    );
    let report = a
        .import_revision(&from_b, 1_700_000_200)
        .expect("import B on A");
    assert_eq!(report.heads, 2, "two heads after concurrent edits");
    let conflicts = a.conflicts().expect("conflicts");
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].item, first.id);
    assert_eq!(a.head_ids(&first.id).expect("head ids").len(), 2);
    assert!(
        matches!(
            a.save(
                login(&personal, Some(first.id.clone()), "blind"),
                1_700_000_201
            ),
            Err(Error::Invalid { .. })
        ),
        "a conflicted item refuses a plain save"
    );
    a.resolve(&first.id, &rev_b, 1_700_000_300)
        .expect("resolve to the head written on B");
    assert!(a.conflicts().expect("conflicts").is_empty(), "resolved");
    assert_eq!(
        a.reveal(&first.id, "password").expect("reveal").expose(),
        "from-b",
        "the chosen head's content wins"
    );

    let merge = a.primary_revision(&first.id).expect("merge head");
    let merge_env = a.export_revision(&first.id, &merge).expect("export merge");
    assert_eq!(
        merge_env.parents().len(),
        2,
        "the merge has every head as a parent"
    );
    let report = b
        .import_revision(&merge_env, 1_700_000_301)
        .expect("import merge on B");
    assert_eq!(report.outcome, ImportOutcome::Attached);
    assert!(
        b.conflicts().expect("conflicts").is_empty(),
        "the merge resolves B too"
    );

    // A deletes: the tombstone travels, the item disappears on B, and is purged after retention.
    let tomb = a.delete_at(&first.id, 1_700_000_400).expect("delete");
    assert!(
        matches!(a.primary_revision(&first.id), Err(Error::Unknown(_))),
        "a deleted item has no live head"
    );
    assert_eq!(
        a.head_ids(&first.id).expect("tombstone head"),
        vec![tomb.clone()]
    );
    let tomb_env = a
        .export_revision(&first.id, &tomb)
        .expect("export tombstone");
    assert!(tomb_env.is_tombstone());
    b.import_revision(&tomb_env, 1_700_000_402)
        .expect("import tombstone");
    assert!(
        matches!(b.get(&first.id), Err(Error::Unknown(_))),
        "the deleted item is gone on B"
    );
    assert_eq!(b.purge_tombstones(1_700_000_402).expect("early purge"), 0);
    assert_eq!(
        b.purge_tombstones(1_700_000_403 + TOMBSTONE_RETENTION_SECS)
            .expect("purge"),
        1,
        "the tombstone is purged after retention"
    );

    // root-key: a copy opened from bytes unlocks with the root key exported from an unlocked copy; a foreign one fails.
    let mut c = Vault::open_from_bytes(&a.to_bytes().expect("bytes")).expect("open copy");
    c.unlock_with_root_key(a.export_root_key().expect("export root"))
        .expect("unlock with the root key");
    assert_eq!(c.list().expect("list").len(), a.list().expect("list").len());

    // An envelope from another vault does not open here.
    let (mut other, _) =
        Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum()).expect("other vault");
    let other_col = other.collections().expect("collections")[0].id.clone();
    let foreign = other
        .save(login(&other_col, None, "foreign"), 1_700_000_500)
        .expect("save in other");
    let foreign_rev = other.primary_revision(&foreign.id).expect("rev");
    let foreign_env = other
        .export_revision(&foreign.id, &foreign_rev)
        .expect("export foreign");
    assert!(
        b.import_revision(&foreign_env, 1_700_000_501).is_err(),
        "a revision of another vault is refused"
    );
    let mut d = Vault::open_from_bytes(&a.to_bytes().expect("bytes")).expect("open copy");
    assert!(
        matches!(
            d.unlock_with_root_key(other.export_root_key().expect("export foreign root")),
            Err(Error::UnlockFailed)
        ),
        "another vault's root key is refused"
    );
    assert!(
        !d.is_unlocked(),
        "a refused root key leaves the vault locked"
    );
}

fn main() {
    rightkit_password_vault::corpus_check().expect("matcher corpus");
    vault_file();
    sync();
    origins();
    generator();
    policy();
    engine();
    agent_hook();
    broker();
    client();
    println!("rightkit-password-vault registry consumer: ok");
}
