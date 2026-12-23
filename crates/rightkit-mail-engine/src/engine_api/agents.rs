//! Group 7, agents (Settings side): `agents.list`, `agents.pair`,
//! `agents.revoke`, `agents.audit_list`, `agents.set_profile`,
//! `agents.label_drafts` and `agents.set_label_drafts`. Each moved from the
//! command layer with the same gate, labels and error strings; the pairing
//! and audit logic stays in `crate::agent::pairing`.
//!
//! These are the user's own Settings actions. Nothing the agent service
//! (the agent service) hosts reaches this file: the agent tree never names the
//! engine facade (asserted by `agents_tests`), so an agent request cannot pair,
//! revoke, change a profile or read the audit view through it.
//!
//! Deliberately not here: the approval cards (`approvals.rs`), the export-folder
//! clear and the file hand-over to an agent (`exports.rs`). Each has its own
//! group so this file never names a decision, an export or an import.
//!
//! The pairing key goes straight from the registry's generator into the
//! installed key store and nowhere else. The OS credential store itself is
//! opened by the shell (`commands/agents.rs`) and installed here with
//! `install_key_store`; with none installed pairing fails closed.
//! UI-free.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use serde::Deserialize;
use serde_json::Value;

use super::db_timing::{report_if_slow, DbConn};
use super::{finish, parse, EngineCtx, EngineError, Handler};
use crate::agent::pairing::{self, KeyStore};

pub(crate) const LIST: &str = "agents.list";
pub(crate) const PAIR: &str = "agents.pair";
pub(crate) const REVOKE: &str = "agents.revoke";
pub(crate) const AUDIT_LIST: &str = "agents.audit_list";
pub(crate) const SET_PROFILE: &str = "agents.set_profile";
pub(crate) const LABEL_DRAFTS: &str = "agents.label_drafts";
pub(crate) const SET_LABEL_DRAFTS: &str = "agents.set_label_drafts";

/// Register every method of this group. One line in `method_table` calls it.
pub(super) fn register(table: &mut HashMap<&'static str, Handler>) {
    let methods: [(&'static str, Handler); 7] = [
        (LIST, list as Handler),
        (PAIR, pair as Handler),
        (REVOKE, revoke as Handler),
        (AUDIT_LIST, audit_list as Handler),
        (SET_PROFILE, set_profile as Handler),
        (LABEL_DRAFTS, label_drafts as Handler),
        (SET_LABEL_DRAFTS, set_label_drafts as Handler),
    ];
    super::register_methods(table, methods);
}

type Keys = Arc<dyn KeyStore + Send + Sync>;

static KEYS: OnceLock<Keys> = OnceLock::new();

/// Install the credential store the pairing key is written to. The first
/// install wins; later calls are ignored.
pub(crate) fn install_key_store(store: Keys) {
    if KEYS.set(store).is_err() {
        crate::write_perf_diag("agent key store already installed; keeping the first");
    }
}

/// Stand-in when nothing was installed: every write or delete fails, so
/// pairing refuses rather than minting a key it cannot place.
struct NoKeys;

impl KeyStore for NoKeys {
    fn store(&self, _key: &str) -> Result<(), String> {
        Err("credential store unavailable".to_string())
    }
    fn delete(&self) -> Result<(), String> {
        Err("credential store unavailable".to_string())
    }
}

fn keys() -> Keys {
    KEYS.get().cloned().unwrap_or_else(|| Arc::new(NoKeys))
}

/// Writer call with the command layer's slow-call label (`with_conn_async`).
fn write_op<T>(
    ctx: &EngineCtx,
    op: &'static str,
    f: impl FnOnce(&rightkit_db::rusqlite::Connection) -> Result<T, String>,
) -> Result<T, String> {
    let start = Instant::now();
    let mut run: Option<(Instant, Instant)> = None;
    let out = ctx.write(|c| {
        let acquired = Instant::now();
        let result = f(c);
        run = Some((acquired, Instant::now()));
        result
    });
    if let Some((acquired, done)) = run {
        report_if_slow(
            op,
            DbConn::Writer,
            acquired.duration_since(start),
            done.duration_since(acquired),
        );
    }
    out
}

#[derive(Deserialize)]
struct PairParams {
    name: String,
    accounts: Vec<String>,
}

#[derive(Deserialize)]
struct IdParams {
    id: String,
}

#[derive(Deserialize)]
struct ProfileParams {
    id: String,
    profile: String,
}

#[derive(Deserialize)]
struct AuditParams {
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    before_id: Option<i64>,
}

#[derive(Deserialize)]
struct EnabledParams {
    enabled: bool,
}

/// Every agent, oldest first. No key and no hash.
fn list(ctx: &EngineCtx, _params: Value) -> Result<Value, EngineError> {
    finish(ctx.read("agents_list", pairing::list))
}

/// Pair the local engine: create a read-only agent for `accounts`, store its
/// key in the credential store, revoke the previous engine agent. Every
/// pairing is read-only: no parameter chooses a profile.
fn pair(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: PairParams = parse(PAIR, params)?;
    let keys = keys();
    finish(write_op(ctx, "agent_pair", |conn| {
        pairing::pair(conn, keys.as_ref(), &p.name, &p.accounts)
    }))
}

/// Revoke an agent. Revoking the active engine agent also deletes the key.
fn revoke(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: IdParams = parse(REVOKE, params)?;
    let keys = keys();
    finish(write_op(ctx, "agent_revoke", |conn| {
        pairing::revoke_agent(conn, keys.as_ref(), &p.id)
    }))
}

/// Audit rows, newest first; at most 200 per page. `before_id` is the id of
/// the oldest row already shown.
fn audit_list(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: AuditParams = parse(AUDIT_LIST, params)?;
    finish(ctx.read("agent_audit_list", |conn| {
        pairing::audit_page(conn, p.limit, p.before_id)
    }))
}

/// Set an active agent's profile (read-only, draft or send-with-approval).
/// Only the Settings command changes a profile; no agent request can.
fn set_profile(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: ProfileParams = parse(SET_PROFILE, params)?;
    finish(write_op(ctx, "agent_set_profile", |conn| {
        pairing::set_profile(conn, &p.id, &p.profile)
    }))
}

/// Whether drafts made by agents get the Gmail label "Agent draft".
fn label_drafts(ctx: &EngineCtx, _params: Value) -> Result<Value, EngineError> {
    finish(ctx.read("agent_label_drafts", crate::agent::draft::label_option))
}

fn set_label_drafts(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: EnabledParams = parse(SET_LABEL_DRAFTS, params)?;
    finish(write_op(ctx, "agent_set_label_drafts", |conn| {
        crate::agent::draft::set_label_option(conn, p.enabled)
    }))
}
