//! Agents (Settings side) group. A fake key store and a temp database. Nothing touches the OS
//! credential store, the real data folder or the network.

use super::agents::{
    install_key_store, register, AUDIT_LIST, LABEL_DRAFTS, LIST, PAIR, REVOKE, SET_LABEL_DRAFTS,
    SET_PROFILE,
};
use super::*;
use crate::agent::pairing::KeyStore;
use crate::test_support::{engine_ctx, locked_label, open_db};
use rightkit_app_lock::AppLockRuntime;
use serde_json::json;
use std::cell::{Cell, RefCell};

// The key store is installed once per process and called on the handler's own thread, so what it
// records is kept per thread.
thread_local! {
    static STORED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static DELETES: Cell<usize> = const { Cell::new(0) };
    static FAIL_STORE: Cell<bool> = const { Cell::new(false) };
}

struct FakeKeys;

impl KeyStore for FakeKeys {
    fn store(&self, key: &str) -> Result<(), String> {
        if FAIL_STORE.get() {
            return Err("nope".into());
        }
        STORED.with_borrow_mut(|stored| stored.push(key.to_string()));
        Ok(())
    }
    fn delete(&self) -> Result<(), String> {
        DELETES.set(DELETES.get() + 1);
        Ok(())
    }
}

fn stored() -> Vec<String> {
    STORED.with_borrow(Clone::clone)
}

/// An engine over a database with one account. Keep the folder while the engine is in use.
fn setup(lock: AppLockRuntime, fail_store: bool) -> (tempfile::TempDir, EngineCtx) {
    install_key_store(Arc::new(FakeKeys));
    STORED.with_borrow_mut(Vec::clear);
    DELETES.set(0);
    FAIL_STORE.set(fail_store);
    // Pairing grants access to accounts that exist.
    let (dir, conn, _) = open_db();
    crate::agent::migrate_grants(&conn);
    crate::db::upsert_account(&conn, "a@example.com").unwrap();
    (dir, engine_ctx(lock, Some(conn)))
}

fn call(ctx: &EngineCtx, method: &str, params: Value) -> Result<Value, EngineError> {
    let mut table = HashMap::new();
    register(&mut table);
    let handler = table.get(method).expect("method registered");
    handler(ctx, params)
}

fn failed(msg: &str) -> EngineError {
    EngineError::Failed(msg.into())
}

fn pair(ctx: &EngineCtx) -> Value {
    call(
        ctx,
        PAIR,
        json!({ "name": "Claude", "accounts": ["a@example.com"] }),
    )
    .unwrap()
}

#[test]
fn the_group_registers_exactly_its_seven_methods_and_no_decision_or_file_method() {
    let mut table = HashMap::new();
    register(&mut table);
    let mut names: Vec<&str> = table.keys().copied().collect();
    names.sort();
    let mut want = [
        AUDIT_LIST,
        LABEL_DRAFTS,
        LIST,
        PAIR,
        REVOKE,
        SET_LABEL_DRAFTS,
        SET_PROFILE,
    ];
    want.sort();
    assert_eq!(names, want);
    for name in names {
        for banned in ["approv", "deny", "import", "export", "send"] {
            assert!(!name.contains(banned), "{name}");
        }
    }
}

#[test]
fn pairing_makes_a_read_only_agent_stores_one_key_and_never_returns_it() {
    let (_dir, ctx) = setup(AppLockRuntime::unlocked(), false);
    assert_eq!(call(&ctx, LIST, json!({})), Ok(json!([])));
    let view = pair(&ctx);
    assert_eq!(view["name"], "Claude");
    assert_eq!(view["profile"], "read_only");
    assert_eq!(view["accounts"], json!(["a@example.com"]));
    assert!(view["revoked_at"].is_null());
    let stored = stored();
    assert_eq!(stored.len(), 1);
    assert!(!stored[0].is_empty());
    assert!(
        !view.to_string().contains(&stored[0]),
        "the key is never returned"
    );
    assert_eq!(call(&ctx, LIST, json!({})), Ok(json!([view])));
}

#[test]
fn pairing_refuses_without_accounts_or_when_the_key_cannot_be_stored() {
    let (_dir, ctx) = setup(AppLockRuntime::unlocked(), false);
    assert_eq!(
        call(&ctx, PAIR, json!({ "name": "Claude", "accounts": [] })),
        Err(failed("Choose at least one account for the agent."))
    );
    assert!(stored().is_empty());
    assert_eq!(call(&ctx, LIST, json!({})), Ok(json!([])));

    let (_dir, ctx) = setup(AppLockRuntime::unlocked(), true);
    assert_eq!(
        call(
            &ctx,
            PAIR,
            json!({ "name": "Claude", "accounts": ["a@example.com"] })
        ),
        Err(failed(
            "Could not save the pairing key to this computer's credential store."
        ))
    );
    let rows = call(&ctx, LIST, json!({})).unwrap();
    assert!(
        rows[0]["revoked_at"].is_number(),
        "the half-made agent is revoked"
    );
}

#[test]
fn pairing_again_revokes_the_previous_agent() {
    let (_dir, ctx) = setup(AppLockRuntime::unlocked(), false);
    let first = pair(&ctx);
    let second = pair(&ctx);
    assert_ne!(first["id"], second["id"]);
    assert_eq!(stored().len(), 2);
    let rows = call(&ctx, LIST, json!({})).unwrap();
    let revoked = rows
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["revoked_at"].is_number())
        .count();
    assert_eq!(revoked, 1, "only the previous agent is revoked");
}

#[test]
fn revoking_the_active_agent_deletes_the_key_once() {
    let (_dir, ctx) = setup(AppLockRuntime::unlocked(), false);
    let id = pair(&ctx)["id"].clone();
    assert_eq!(call(&ctx, REVOKE, json!({ "id": id })), Ok(Value::Null));
    assert_eq!(DELETES.get(), 1);
    // Already revoked: succeeds, no second delete.
    assert_eq!(call(&ctx, REVOKE, json!({ "id": id })), Ok(Value::Null));
    assert_eq!(DELETES.get(), 1);
    assert_eq!(
        call(&ctx, REVOKE, json!({ "id": "nobody" })),
        Err(failed("No such agent."))
    );
}

#[test]
fn only_settings_can_set_a_profile_and_a_bad_or_revoked_one_is_refused() {
    let (_dir, ctx) = setup(AppLockRuntime::unlocked(), false);
    let id = pair(&ctx)["id"].clone();
    let up = call(&ctx, SET_PROFILE, json!({ "id": id, "profile": "draft" })).unwrap();
    assert_eq!(up["profile"], "draft");
    assert_eq!(
        call(&ctx, SET_PROFILE, json!({ "id": id, "profile": "admin" })),
        Err(failed("Choose read-only, draft or send with approval."))
    );
    assert_eq!(
        call(
            &ctx,
            SET_PROFILE,
            json!({ "id": "nobody", "profile": "draft" })
        ),
        Err(failed("No such agent."))
    );
    call(&ctx, REVOKE, json!({ "id": id })).unwrap();
    assert_eq!(
        call(&ctx, SET_PROFILE, json!({ "id": id, "profile": "draft" })),
        Err(failed("A revoked agent cannot be changed."))
    );
}

#[test]
fn the_audit_view_pages_and_the_label_option_defaults_off() {
    let (_dir, ctx) = setup(AppLockRuntime::unlocked(), false);
    assert_eq!(call(&ctx, AUDIT_LIST, json!({})), Ok(json!([])));
    assert_eq!(
        call(
            &ctx,
            AUDIT_LIST,
            json!({ "limit": null, "before_id": null })
        ),
        Ok(json!([]))
    );
    assert_eq!(call(&ctx, LABEL_DRAFTS, json!({})), Ok(json!(false)));
    call(&ctx, SET_LABEL_DRAFTS, json!({ "enabled": true })).unwrap();
    assert_eq!(call(&ctx, LABEL_DRAFTS, json!({})), Ok(json!(true)));
    call(&ctx, SET_LABEL_DRAFTS, json!({ "enabled": false })).unwrap();
    assert_eq!(call(&ctx, LABEL_DRAFTS, json!({})), Ok(json!(false)));
}

#[test]
fn a_locked_app_refuses_every_method_and_touches_no_key() {
    let (_dir, ctx) = setup(AppLockRuntime::locked(None), false);
    let calls = [
        (LIST, json!({})),
        (
            PAIR,
            json!({ "name": "Claude", "accounts": ["a@example.com"] }),
        ),
        (REVOKE, json!({ "id": "x" })),
        (AUDIT_LIST, json!({})),
        (SET_PROFILE, json!({ "id": "x", "profile": "draft" })),
        (LABEL_DRAFTS, json!({})),
        (SET_LABEL_DRAFTS, json!({ "enabled": true })),
    ];
    for (method, params) in calls {
        assert_eq!(
            call(&ctx, method, params),
            Err(failed(locked_label())),
            "{method}"
        );
    }
    assert!(stored().is_empty());
    assert_eq!(DELETES.get(), 0);
}

// Trust boundary: the agent service has no path to these methods.

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let p = entry.unwrap().path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|e| e == "rs") {
            out.push(p);
        }
    }
}

/// Non-test sources under `root`, as (path relative to `root`, text).
fn sources(root: &Path) -> Vec<(String, String)> {
    let mut files = Vec::new();
    rust_files(root, &mut files);
    files
        .into_iter()
        .map(|f| {
            let rel = f
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            (rel, f)
        })
        .filter(|(rel, _)| !rel.contains("tests"))
        .map(|(rel, f)| (rel, std::fs::read_to_string(&f).unwrap()))
        .collect()
}

#[test]
fn agent_and_service_code_never_reference_the_engine_facade() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let agent = sources(&manifest.join("src").join("agent"));
    assert!(
        agent.iter().any(|(n, _)| n == "send_gmail.rs"),
        "the scan found the sender"
    );
    assert!(agent.iter().any(|(n, _)| n == "service.rs"));
    // The Gmail adapters take the database-state handle, the engine's blocking runtime and the
    // credential read; nothing else of the facade. The method table, the transports, `Engine` and
    // every handler group stay out of reach.
    const PLUMBING: [&str; 3] = [
        "engine_api::StateRef",
        "engine_api::run_blocking",
        "engine_api::creds::workspace_creds_for_state",
    ];
    for (name, text) in &agent {
        let mut rest = text.clone();
        for allowed in PLUMBING {
            rest = rest.replace(allowed, "");
        }
        assert!(
            !rest.contains("engine_api"),
            "agent/{name} names the engine facade"
        );
    }
}
