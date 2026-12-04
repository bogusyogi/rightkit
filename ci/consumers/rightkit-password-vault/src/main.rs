// rightkit-password-vault 0.2.0 consumed by exact registry pin, outside the workspace.
//
// Proves the public API end to end on a vault file in a fresh temporary directory: create, lock, unlock
// (and its refusals), collections, save, list, reveal, exact-origin matching, a second revision, delete,
// password change, tamper detection, the Secret Key kit form, the generator, and the policy decision.
// With feature `engine`: the `vault.*` command set over an in-memory Secret Key store. With feature `broker`: the
// command set hosted on rightkit-daemon under a temporary suite, refusing this unsigned process, and its host-driven lock.
// With feature `client`: the CLI client refuses a host that is not the expected executable (exit 15) and the exit code table.
// Does not prove: the `os-keystore` feature, any OS credential store, any network path, or the format against an independent review.
// State: one file under the OS temporary directory, removed at the end. No network, no process, no user data.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use rightkit_password_vault::engine::{CommandSet, SecretKeyStore, Sink, VaultCommands};
use rightkit_password_vault::policy::{
    authorize, path_matches, ApprovalMode, Decision, DenyReason, Grant, Operation, Principal,
    PrincipalStatus, PrincipalType, Request,
};
use rightkit_password_vault::{
    fills_on, generate_password, Error, ItemDraft, ItemKind, KdfParams, Origin, PasswordOptions,
    SecretKey, SecretString, Vault,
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
        symbols: false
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
    for method in ["vault.unlock_device", "vault.enroll_device", "vault.unenroll_device"] {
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
    );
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
        assert!(
            !CLI_METHODS.contains(&method),
            "the CLI may never {method}"
        );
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

    broker.lock_now().expect("lock on the host's signal");
    assert_eq!(broker.idle_state()["armed"], false);
    drop(cli);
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

fn main() {
    rightkit_password_vault::corpus_check().expect("matcher corpus");
    vault_file();
    origins();
    generator();
    policy();
    engine();
    broker();
    client();
    println!("rightkit-password-vault registry consumer: ok");
}
