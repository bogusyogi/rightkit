//! What the extension's pop-up does with the vault: search, show, reveal, copy, edit, generate, lock, and ask for a
//! device unlock. Each `popup.*` request arrives signed (see [`crate::pairing`]) and becomes one of the window's own
//! commands, so the vault's rules for the window apply to it unchanged. Only the parameters named here are passed on.
//!
//! | pop-up request | window command | needs a click |
//! | --- | --- | --- |
//! | `popup.status` | `vault.status` | |
//! | `popup.unlock` | `vault.unlock_device` (Touch ID or Hello, asked by the app) | |
//! | `popup.lock` | `vault.lock` (this browser's session only) | |
//! | `popup.keep_unlocked` | `vault.keep_unlocked` | |
//! | `popup.keep_unlocked.set {on}` | `vault.keep_unlocked.set` | yes |
//! | `popup.search {text}` | `vault.search` | |
//! | `popup.item {id}` | `vault.get` | |
//! | `popup.reveal {id, field}` | `vault.reveal` | yes |
//! | `popup.totp {id}` | `vault.totp` | yes |
//! | `popup.save {id, expected_revision, title?, username?, origins?, set_secrets?}` | `vault.edit` | yes |
//! | `popup.generate {length?, symbols?}` | `vault.generate` | |
//!
//! | `popup.create {title, username, origins?, password?}` | `vault.save` | yes |
//! | `popup.recent` | `vault.get` for each | |
//! | `popup.copy {id, field}` | the clipboard, cleared later | yes |
//! | `popup.offer`, `popup.keep`, `popup.never` | see [`crate::capture`] | `keep` |
//!
//! The extension has its own lock. `popup.unlock` answers a `session` token, which every later request carries as the
//! parameter `session`. With the extension kept unlocked, `popup.status` without a live token answers a new one to the
//! browser that had a session.
//!
//! There is no master password here: it is never typed into the browser. `popup.unlock_in_app` answers
//! `{state: "waiting", code, session}` and puts a request before the window, which shows the same pairing `code`;
//! asked again with that session it answers `waiting`, `refused` or `open`.
use std::sync::Arc;

use rightkit_password_vault::engine::{CommandSet, JobResult, Sink, VaultHandle};
use serde_json::{json, Map, Value};

use crate::offers::Asker;
use crate::pairing::PairingStore;
use crate::refuse;

/// The most items one search answers with.
const SEARCH_RESULTS: u64 = 20;

/// What a pop-up click token is for.
#[derive(Clone, Copy)]
pub(crate) enum Click {
    /// The item or page named by this parameter.
    Named(&'static str),
    /// Always this: there is no item yet.
    Fixed(&'static str),
}

pub(crate) struct PopupCall {
    name: &'static str,
    command: &'static str,
    /// Spends the token of a click, bound to this.
    pub(crate) click: Option<Click>,
    params: &'static [&'static str],
}

const fn call(
    name: &'static str,
    command: &'static str,
    click: Option<Click>,
    params: &'static [&'static str],
) -> PopupCall {
    PopupCall {
        name,
        command,
        click,
        params,
    }
}

const CALLS: &[PopupCall] = &[
    call("popup.status", "vault.status", None, &[]),
    call("popup.keep_unlocked", "vault.keep_unlocked", None, &[]),
    call(
        "popup.keep_unlocked.set",
        "vault.keep_unlocked.set",
        Some(Click::Fixed("keep_unlocked")),
        &["on"],
    ),
    call("popup.unlock", "vault.unlock_device", None, &[]),
    // Asks the app's window for the master password.
    call("popup.unlock_in_app", "vault.extension.ask", None, &[]),
    call("popup.lock", "vault.lock", None, &[]),
    call("popup.search", "vault.search", None, &[]),
    call("popup.item", "vault.get", None, &["id"]),
    call(
        "popup.reveal",
        "vault.reveal",
        Some(Click::Named("id")),
        &["id", "field"],
    ),
    call(
        "popup.totp",
        "vault.totp",
        Some(Click::Named("id")),
        &["id"],
    ),
    call(
        "popup.save",
        "vault.edit",
        Some(Click::Named("id")),
        &[
            "id",
            "expected_revision",
            "title",
            "username",
            "origins",
            "set_secrets",
        ],
    ),
    call(
        "popup.generate",
        "vault.generate",
        None,
        &["length", "symbols"],
    ),
    // These three are answered in `capture`, from more than one window command each.
    call("popup.offer", "", None, &[]),
    call("popup.keep", "", Some(Click::Named("origin")), &[]),
    call("popup.never", "", None, &[]),
    // A new login made in the pop-up, the recently used items, and a copy the app makes and later clears.
    call("popup.create", "", Some(Click::Fixed("new")), &[]),
    call("popup.recent", "", None, &[]),
    call("popup.copy", "", Some(Click::Named("id")), &[]),
    // Owner-approved agent fill (P6.5): single-use handoff from `AgentEngine`'s `FillSink`.
    call("popup.agent_fill", "", None, &[]),
];

/// How long a copied value stays on the clipboard.
pub const CLEAR_AFTER: std::time::Duration = std::time::Duration::from_secs(30);

/// The origin a click token of the pop-up is bound to: it is for an item, not a page.
pub const POPUP_ORIGIN: &str = "popup";

pub(crate) fn lookup(name: &str) -> Option<&'static PopupCall> {
    CALLS.iter().find(|c| c.name == name)
}

/// Puts a secret on the clipboard.
pub type Copier = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

/// The window's commands and the question whether an agent is at work.
pub struct PopupVault {
    pub commands: Arc<dyn CommandSet>,
    /// The sites the owner said never to ask about.
    pub never: Box<dyn PairingStore>,
    pub agent_at_work: Arc<dyn Fn() -> bool + Send + Sync>,
    /// The ids last used, for the pop-up's own list.
    pub recent: Box<dyn PairingStore>,
    /// Puts a secret on the clipboard and clears it after [`CLEAR_AFTER`], whether or not the pop-up is still open.
    pub copy: Copier,
    /// Single-use, short-lived fills queued by an owner-approved `vault.grant.fill` (P6.5).
    pub fill_queue: Option<Arc<crate::fill_queue::BrowserFillQueue>>,
}

impl PopupVault {
    /// One of the window's own commands.
    pub(crate) fn window(&self, command: &str, params: Value) -> JobResult<Value> {
        let sink: Sink = Arc::new(|_| {});
        self.commands.call(command, &params, false, &sink)
    }

    pub(crate) fn run(
        &self,
        vault: &VaultHandle,
        call: &PopupCall,
        params: &Value,
        asker: &Asker<'_>,
    ) -> JobResult<Value> {
        // Nothing is given to the browser while an agent is at work; locking, status, and owner-approved
        // agent fills (`popup.agent_fill`, which reads only from the single-use `FillSink` queue) are allowed.
        if call.command != "vault.lock"
            && call.command != "vault.status"
            && call.name != "popup.agent_fill"
            && (self.agent_at_work)()
        {
            return Err(refuse(
                "agent_active",
                "an agent is at work, so nothing is given to the browser",
            ));
        }
        // A fill waiting for the browser does not outlive its Lock button.
        if call.name == "popup.lock" {
            asker.offers().drop_key(asker.key);
            if let Some(queue) = &self.fill_queue {
                queue.clear();
            }
        }
        match call.name {
            "popup.offer" => return self.offer(vault, params, asker),
            "popup.keep" => return self.keep(vault, params, asker),
            "popup.never" => return self.never(params),
            "popup.create" => return self.create(params),
            "popup.recent" => return self.recent_items(),
            "popup.copy" => return self.copy_out(params),
            "popup.agent_fill" => {
                // Nothing goes to a locked extension.
                vault.access().with(|v| {
                    if v.is_unlocked() {
                        Ok(())
                    } else {
                        Err(crate::locked())
                    }
                })?;
                return self.agent_fill(params);
            }
            _ => {}
        }
        let passed: Map<String, Value> = if call.command == "vault.search" {
            let text = params.get("text").and_then(Value::as_str).unwrap_or("");
            Map::from_iter([(
                "query".to_string(),
                json!({ "text": text, "limit": SEARCH_RESULTS }),
            )])
        } else {
            call.params
                .iter()
                .filter_map(|name| Some(((*name).to_string(), params.get(*name)?.clone())))
                .collect()
        };
        let answer = self.window(call.command, Value::Object(passed))?;
        if matches!(call.name, "popup.reveal" | "popup.totp") {
            if let Some(id) = params.get("id").and_then(Value::as_str) {
                self.used(id);
            }
        }
        Ok(answer)
    }

    /// `popup.copy {id, field}`, or `{id: "generated", value}` for a password just made. The value never goes back to
    /// the browser.
    fn copy_out(&self, params: &Value) -> JobResult<Value> {
        let text = |name: &str| params.get(name).and_then(Value::as_str);
        let id = text("id").ok_or_else(|| crate::invalid("`id` must be text"))?;
        let value = if id == "generated" {
            text("value").map(str::to_string)
        } else {
            let field = text("field").ok_or_else(|| crate::invalid("`field` must be text"))?;
            let answer = if field == "username" {
                let item = self.window("vault.get", json!({ "id": id }))?;
                item.get("username").cloned()
            } else {
                let item = self.window("vault.reveal", json!({ "id": id, "field": field }))?;
                item.get("value").cloned()
            };
            self.used(id);
            answer.and_then(|v| v.as_str().map(str::to_string))
        };
        let value = zeroize::Zeroizing::new(
            value
                .filter(|v| !v.is_empty())
                .ok_or_else(|| refuse("no_secret", "there is nothing to copy"))?,
        );
        (self.copy)(&value).map_err(|e| refuse("clipboard", e))?;
        Ok(json!({ "cleared_after_seconds": CLEAR_AFTER.as_secs() }))
    }

    /// `popup.agent_fill {host, target}`: takes one pending owner-approved agent fill (P6.5).
    fn agent_fill(&self, params: &Value) -> JobResult<Value> {
        let text = |name: &str| params.get(name).and_then(Value::as_str);
        let host = text("host").ok_or_else(|| crate::invalid("`host` must be text"))?;
        let target = text("target").ok_or_else(|| crate::invalid("`target` must be text"))?;
        let queue = self
            .fill_queue
            .as_ref()
            .ok_or_else(|| refuse("no_filler", "agent fill is not enabled"))?;
        let Some((item_id, secret)) = queue.take(host, target) else {
            return Ok(json!({ "pending": false }));
        };
        Ok(json!({
            "pending": true,
            "item_id": item_id,
            "value": secret.as_str(),
        }))
    }
}
