//! The agent browser: this computer's own sessions, and approving another computer's logins.

use std::sync::Arc;
use std::time::Duration;

use rightkit_mesh::devicelink::policy;
use rightkit_owner_approvals::{admin_sig, approval_sig};
use rightkit_web_session::LOCAL_APPROVER;
use serde_json::{Value, json};

use crate::consts::MESH_CALL_WAIT;
use crate::error::{HostError, str_param};
use crate::shared::Shared;

impl Shared {
    pub(crate) fn browser_local(&self, method: &str, params: &Value) -> Result<Value, HostError> {
        let browser = rightkit_web_session::global();
        let wait = || {
            Duration::from_millis(
                params
                    .get("waitMs")
                    .and_then(Value::as_u64)
                    .unwrap_or(15_000)
                    .min(25_000),
            )
        };
        fn text<'a>(params: &'a Value, key: &str, max: usize) -> Result<&'a str, HostError> {
            params
                .get(key)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty() && s.len() <= max)
                .ok_or_else(|| HostError::params(format!("missing param `{key}`")))
        }
        let op = params.get("op").and_then(Value::as_str);
        let acts = match method {
            "browser.request" => matches!(op, None | Some("submit")),
            "browser.login" => matches!(op, None | Some("start")),
            "browser.open" | "browser.observe" | "browser.act" => true,
            _ => false,
        };
        if acts {
            self.p.app.require_not_stopped()?;
        }
        let answer = match method {
            "browser.request" => match op {
                None | Some("submit") => {
                    let sites: Vec<String> = params
                        .get("sites")
                        .and_then(Value::as_array)
                        .map(|list| {
                            list.iter()
                                .filter_map(|v| v.as_str().map(str::to_string))
                                .collect()
                        })
                        .ok_or_else(|| HostError::params("missing param `sites`"))?;
                    browser.submit(
                        &sites,
                        text(params, "reason", 2048)?,
                        params.get("chat").and_then(Value::as_str).unwrap_or(""),
                        &self.p.phone.admin_machine(),
                    )
                }
                Some("wait") => browser.wait_request(text(params, "id", 64)?, wait()),
                Some("withdraw") => Ok(browser.withdraw(text(params, "id", 64)?)),
                _ => return Err(HostError::params("`op` is submit, wait or withdraw")),
            },
            "browser.open" => {
                browser.open(text(params, "session", 64)?, text(params, "url", 2048)?)
            }
            "browser.observe" => browser.observe(text(params, "session", 64)?),
            "browser.act" => browser.act(
                text(params, "session", 64)?,
                params.get("action").unwrap_or(&Value::Null),
            ),
            "browser.login" => match op {
                None | Some("start") => browser.login_start(
                    text(params, "session", 64)?,
                    params
                        .get("url")
                        .and_then(Value::as_str)
                        .filter(|u| !u.is_empty() && u.len() <= 2048),
                ),
                Some("wait") => browser.login_wait(text(params, "session", 64)?, wait()),
                _ => return Err(HostError::params("`op` is start or wait")),
            },
            "browser.end" => browser.end(text(params, "session", 64)?),
            _ => return Err(HostError::new("unknown_method", "unknown browser method")),
        };
        answer.map_err(HostError::from)
    }

    pub(crate) fn browser_remote(
        self: &Arc<Self>,
        method: &str,
        params: &Value,
    ) -> Result<Value, HostError> {
        let device = str_param(params, "device")?;
        if device == "local" || self.p.app.local_device_id().as_deref() == Some(device) {
            return Self::browser_remote_local(method, params);
        }
        let core = self.core()?;
        let record = core
            .link
            .device(device)?
            .filter(|d| d.is_active())
            .ok_or_else(|| HostError::new("unknown_device", "that computer is not paired"))?;
        if policy::is_phone(&record) {
            return Err(HostError::new(
                "unknown_device",
                "agent browser logins are held by a computer, not a phone",
            ));
        }
        let call = |wire: &str, args: Value| self.mesh_call(&record, wire, args, MESH_CALL_WAIT);
        let session = || str_param(params, "session");
        let pending = |id: &str| -> Result<(Value, Vec<String>, String), HostError> {
            let list = call("browser.pending", json!({}))?;
            let request = list
                .as_array()
                .and_then(|l| l.iter().find(|r| r["id"].as_str() == Some(id)))
                .cloned()
                .ok_or_else(|| HostError::new("expired", "that request is gone or ran out"))?;
            let sites = request["sites"]
                .as_array()
                .map(|l| {
                    l.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let chat = request["chat"].as_str().unwrap_or("").to_string();
            Ok((request, sites, chat))
        };
        match method {
            "browser.remote.pending" => call("browser.pending", json!({})),
            "browser.remote.sessions" => call("browser.sessions", json!({})),
            "browser.remote.deny" => {
                call("browser.deny", json!({ "id": str_param(params, "id")? }))
            }
            "browser.remote.frame" => call(
                "browser.frame",
                json!({
                    "session": session()?,
                    "after_seq": params.get("after_seq").and_then(Value::as_u64).unwrap_or(0),
                }),
            ),
            "browser.remote.input" => call(
                "browser.input",
                json!({
                    "session": session()?,
                    "events": params.get("events").cloned().unwrap_or(Value::Null),
                }),
            ),
            "browser.remote.done" => call("browser.done", json!({ "session": session()? })),
            "browser.remote.challenge" => {
                let id = str_param(params, "id")?;
                let (request, sites, chat) = pending(id)?;
                let nonce = call("browser.challenge", json!({ "id": id }))?["nonce"]
                    .as_str()
                    .map(str::to_string)
                    .ok_or_else(|| {
                        HostError::retry("request_failed", "the computer sent no challenge")
                    })?;
                let action = admin_sig::browser_action(id, &sites, &chat, &nonce);
                Ok(json!({
                    "nonce": nonce,
                    "request": request,
                    "sign": {
                        "kind": "browser",
                        "request": id,
                        "action": action,
                        "client": "",
                        "device": approval_sig::OWNER_DEVICE,
                        "nonce": nonce,
                    },
                }))
            }
            "browser.remote.approve" => {
                let id = str_param(params, "id")?;
                let nonce = str_param(params, "nonce")?.to_ascii_lowercase();
                let sig = params
                    .get("sig")
                    .filter(|s| s.is_object())
                    .ok_or_else(|| HostError::params("missing `sig`"))?;
                let signed = approval_sig::Signed::from_value(sig)
                    .map_err(|r| HostError::new(r.code, r.message))?;
                if !signed.nonce.eq_ignore_ascii_case(&nonce) {
                    return Err(HostError::new(
                        "sig_invalid",
                        "the signature names another challenge",
                    ));
                }
                let (_, sites, chat) = pending(id)?;
                let action = admin_sig::browser_action(id, &sites, &chat, &nonce);
                approval_sig::verify_owner_check_kind("browser", id, &action, "", &signed)
                    .map_err(|r| HostError::new(r.code, r.message))?;
                call(
                    "browser.approve",
                    json!({
                        "id": id,
                        "nonce": nonce,
                        "key_id": signed.key_id,
                        "sig": sig["signature"],
                        "issued": signed.issued,
                        "expires": signed.expires,
                    }),
                )
            }
            _ => Err(HostError::new("unknown_method", "unknown browser method")),
        }
    }

    fn browser_remote_local(method: &str, params: &Value) -> Result<Value, HostError> {
        let browser = rightkit_web_session::global();
        let session = || str_param(params, "session");
        let answer = match method {
            "browser.remote.pending" => browser.pending(),
            "browser.remote.sessions" => browser.sessions(LOCAL_APPROVER),
            "browser.remote.deny" => browser.deny(LOCAL_APPROVER, str_param(params, "id")?),
            "browser.remote.frame" => browser.frame(
                LOCAL_APPROVER,
                session()?,
                params.get("after_seq").and_then(Value::as_u64).unwrap_or(0),
            ),
            "browser.remote.input" => browser.input(
                LOCAL_APPROVER,
                session()?,
                params.get("events").unwrap_or(&Value::Null),
            ),
            "browser.remote.done" => browser.done(LOCAL_APPROVER, session()?),
            "browser.remote.challenge" => browser.challenge_local(
                str_param(params, "id")?,
                params.get("share_content").and_then(Value::as_bool) == Some(true),
            ),
            "browser.remote.approve" => browser.approve_local(&json!({
                "id": str_param(params, "id")?,
                "nonce": str_param(params, "nonce")?,
                "sig": params.get("sig").cloned().unwrap_or(Value::Null),
                "share_content": params.get("share_content").and_then(Value::as_bool) == Some(true),
            })),
            _ => return Err(HostError::new("unknown_method", "unknown browser method")),
        };
        answer.map_err(HostError::from)
    }
}
