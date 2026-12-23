//! Group 13, BYOK AI (engine-split Move 8): `ai.run`, `ai.set_config` and `ai.set_key`. They
//! moved from `commands/pro.rs`, whose commands now only forward: the base URL and model are
//! settings in the core's database, and the key is written and read in the core, the one process
//! that makes the request, so it is never read back across IPC. Writing it in the core too (not
//! in the shell) keeps that item in one binary's keychain access group (plan risk 2). Same SSRF
//! rule, same error text. UI-free.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::Value;

use super::settings::block_on;
use super::{finish, parse, EngineCtx, EngineError, Handler};
use crate::db;
use crate::host::host;

pub(crate) const RUN: &str = "ai.run";
pub(crate) const SET_CONFIG: &str = "ai.set_config";
pub(crate) const SET_KEY: &str = "ai.set_key";

/// Register every method of this group. One line in `method_table` calls it.
pub(super) fn register(table: &mut HashMap<&'static str, Handler>) {
    let methods: [(&'static str, Handler); 3] = [
        (RUN, run as Handler),
        (SET_CONFIG, set_config as Handler),
        (SET_KEY, set_key as Handler),
    ];
    super::register_methods(table, methods);
}

/// Validate that a BYOK AI base URL is safe to use: rightkit-http's `validate_public_https_url`
/// (https, no userinfo, a public IP literal or a multi-label public name; no `localhost`, `.local`
/// or `.internal`). The check reads the string only. A name that resolves to a private address is
/// refused at request time: the AI client carries rightkit-http's public-web address policy, which
/// vets every resolved address.
pub(crate) fn validate_provider_url(url: &str) -> Result<(), String> {
    rightkit_http::validate_public_https_url(url).map_err(|e| match e {
        rightkit_http::UrlPolicyError::NotHttps => {
            "AI base URL must start with https://".to_string()
        }
        other => format!("AI base URL is not allowed: {other}"),
    })
}

#[derive(Deserialize)]
struct RunParams {
    action: String,
    text: String,
}

/// Run a BYOK AI action ("proofread"|"shorter"|"warmer"|"more_direct"|
/// "summarize_thread"|"draft_reply") over text. base_url/model from settings,
/// key from the credential store. The key never crosses IPC.
fn run(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: RunParams = parse(RUN, params)?;
    finish(run_action(ctx, p))
}

/// Base URL and model, defaulted only when unset. A failed read is an error: defaulting then
/// would send the text and the user's key to a provider they did not choose.
fn provider_settings(conn: &rightkit_db::rusqlite::Connection) -> Result<(String, String), String> {
    let base_url = db::get_setting(conn, "ai_base_url")?
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| host().ai.default_base_url.to_string());
    let model = db::get_setting(conn, "ai_model")?
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| host().ai.default_model.to_string());
    Ok((base_url, model))
}

fn run_action(ctx: &EngineCtx, p: RunParams) -> Result<String, String> {
    let (base_url, model) = ctx.read("ai_settings", provider_settings)?;
    // Guard against a persisted URL that was saved before validation was added,
    // or one that bypassed set_config via direct DB write.
    validate_provider_url(&base_url)?;
    let key = crate::ai::read_key()?;
    let act: crate::ai::AiAction = serde_json::from_value(Value::String(p.action))
        .map_err(|_| "unknown AI action".to_string())?;
    block_on(crate::ai::chat(
        &base_url,
        &key,
        &model,
        (host().ai.prompt)(act),
        &p.text,
    ))
}

#[derive(Deserialize)]
struct KeyParams {
    key: String,
}

/// Store the BYOK AI key in the OS credential store.
fn set_key(_ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    // The parse error text can quote the value it rejected, so it is replaced.
    let p: KeyParams = parse(SET_KEY, params).map_err(|_| EngineError::BadParams {
        method: SET_KEY.to_string(),
        detail: "expected a string `key`".to_string(),
    })?;
    finish(crate::ai::write_key(&p.key))
}

#[derive(Deserialize)]
struct ConfigParams {
    base_url: String,
    model: String,
}

/// Set the AI base URL + model (settings).
fn set_config(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: ConfigParams = parse(SET_CONFIG, params)?;
    finish(store_config(ctx, p))
}

fn store_config(ctx: &EngineCtx, p: ConfigParams) -> Result<(), String> {
    // Reject SSRF-risky URLs before persisting.
    if !p.base_url.is_empty() {
        validate_provider_url(&p.base_url)?;
    }
    ctx.write(|c| {
        db::set_setting(c, "ai_base_url", &p.base_url)?;
        db::set_setting(c, "ai_model", &p.model)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_public_https_hosts_pass() {
        assert!(validate_provider_url("https://api.openai.com/v1").is_ok());
        assert!(validate_provider_url("https://example.com:8443/v1").is_ok());
        for bad in [
            "http://api.openai.com/v1",
            "https://",
            "https://localhost/v1",
            "https://127.0.0.1/v1",
            "https://10.1.2.3/v1",
            "https://192.168.0.9/v1",
            "https://169.254.169.254/latest",
            "https://172.16.0.1/v1",
            "https://172.31.255.1/v1",
            "https://127.1/v1",
            "https://0x7f.0.0.1/v1",
            "https://2130706433/v1",
            "https://[::1]/v1",
            "https://[::ffff:10.0.0.1]:8443/v1",
            "https://user@127.0.0.1/v1",
            "https://100.64.0.1/v1",
            "https://app.localhost/v1",
            "https://LOCALHOST:8443/v1",
            "https://not a url",
        ] {
            assert!(validate_provider_url(bad).is_err(), "{bad}");
        }
        assert!(validate_provider_url("https://172.32.0.1/v1").is_ok());
        assert!(validate_provider_url("https://8.8.8.8:8443/v1").is_ok());
    }
}
