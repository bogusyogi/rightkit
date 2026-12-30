//! Vault health for the window, over `rightkit-vault-health`.
//!
//! ```text
//! vault.health.report        {old_after_days?}                 -> {items: [.. advice], summary}   no network
//! vault.health.breach_check  {old_after_days?, confirm: true}  -> the same, with `breached` filled
//! vault.health.dev_files     {folders: [path], confirm: true}  -> {findings: [{path, kind}]}      no network
//! ```
//!
//! Passwords are read under the vault lock into buffers that are zeroed when the call ends; analysis and requests run
//! without the lock. No password, hash or hash prefix is in an answer. `breached: null` means unknown, never safe.
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rightkit_password_vault::engine::{JobResult, VaultHandle};
use rightkit_password_vault::Vault;
use rightkit_vault_health::check_up;
use rightkit_vault_health::pwned::PwnedPasswords;
use rightkit_vault_health::{
    advise, analyze_with, apply_breach_check, scan, BreachChecker, BreachScanner, Consent,
    HealthInput, HealthReport, Limits, Options,
};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::{flag, invalid, lock, now_secs, refuse, vault_error, Slot, WindowModule};

pub const METHODS: &[&str] = &[
    "vault.health.report",
    "vault.health.breach_check",
    "vault.health.dev_files",
];

const DAY_SECS: u64 = 24 * 60 * 60;
const MAX_OLD_DAYS: u64 = 3650;
const MAX_FOLDERS: usize = 16;

pub struct HealthHost {
    vault: Slot,
    turn: Mutex<()>,
    checker: Box<dyn BreachChecker>,
}

impl Default for HealthHost {
    fn default() -> Self {
        HealthHost::with_checker(Box::new(PwnedPasswords::new()))
    }
}

impl HealthHost {
    pub fn new() -> Arc<HealthHost> {
        Arc::new(HealthHost::default())
    }

    /// Another source of breached password ranges.
    pub fn with_checker(checker: Box<dyn BreachChecker>) -> HealthHost {
        HealthHost {
            vault: Slot::default(),
            turn: Mutex::new(()),
            checker,
        }
    }

    fn inputs(&self) -> JobResult<Vec<HealthInput>> {
        self.vault.get()?.access().with(|vault| inputs(vault))
    }
}

fn inputs(vault: &Vault) -> JobResult<Vec<HealthInput>> {
    let now = now_secs();
    let mut found = Vec::new();
    for item in vault.list().map_err(vault_error)? {
        let has = |name: &str| item.secret_fields.iter().any(|field| field == name);
        if !has("password") {
            continue;
        }
        let secret = vault.reveal(&item.id, "password").map_err(vault_error)?;
        let has_totp = has("totp_seed");
        found.push(HealthInput {
            password: Zeroizing::new(secret.expose().to_string()),
            age_secs: (item.updated_at > 0).then(|| now.saturating_sub(item.updated_at)),
            has_totp,
            item_id: item.id,
            origins: item.origins,
            username: item.username,
        });
    }
    Ok(found)
}

fn options(params: &Value) -> JobResult<Options> {
    match params.get("old_after_days") {
        None | Some(Value::Null) => Ok(Options::default()),
        Some(days) => days
            .as_u64()
            .filter(|days| (1..=MAX_OLD_DAYS).contains(days))
            .map(|days| Options {
                old_after_secs: days * DAY_SECS,
            })
            .ok_or_else(|| {
                invalid(format!(
                    "`old_after_days` must be a number from 1 to {MAX_OLD_DAYS}"
                ))
            }),
    }
}

/// The report with one `advice` for each item.
fn answer(report: &HealthReport, inputs: &[HealthInput]) -> JobResult<Value> {
    let unreadable = |_| refuse("error", "the health report could not be encoded");
    let mut value = serde_json::to_value(report).map_err(unreadable)?;
    if let Some(rows) = value.get_mut("items").and_then(Value::as_array_mut) {
        for ((row, item), input) in rows.iter_mut().zip(&report.items).zip(inputs) {
            if let Some(row) = row.as_object_mut() {
                let advice = serde_json::to_value(advise(item, &input.origins));
                row.insert("advice".into(), advice.map_err(unreadable)?);
            }
        }
    }
    // The check-up screen, laid out here so a surface only draws it.
    let screen = serde_json::to_value(check_up(report, inputs)).map_err(unreadable)?;
    if let Some(map) = value.as_object_mut() {
        map.insert("checkup".into(), screen);
    }
    Ok(value)
}

fn folders(params: &Value) -> JobResult<Vec<PathBuf>> {
    let list = params.get("folders").and_then(Value::as_array);
    let list = list
        .filter(|list| (1..=MAX_FOLDERS).contains(&list.len()))
        .ok_or_else(|| invalid(format!("`folders` must name 1 to {MAX_FOLDERS} folders")))?;
    list.iter()
        .map(|folder| {
            folder
                .as_str()
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .ok_or_else(|| invalid("each folder must be a full path"))
        })
        .collect()
}

impl WindowModule for HealthHost {
    fn methods(&self) -> &'static [&'static str] {
        METHODS
    }

    fn attach(&self, handle: VaultHandle) {
        self.vault.set(handle);
    }

    fn call(&self, method: &str, params: &Value) -> JobResult<Value> {
        let _turn = lock(&self.turn);
        if method != "vault.health.report" && !flag(params, "confirm")? {
            return Err(refuse(
                "confirmation_required",
                "this check runs only after the owner said yes to it",
            ));
        }
        match method {
            "vault.health.report" => {
                let options = options(params)?;
                let inputs = self.inputs()?;
                answer(&analyze_with(&inputs, &options), &inputs)
            }
            "vault.health.breach_check" => {
                let options = options(params)?;
                let inputs = self.inputs()?;
                let mut report = analyze_with(&inputs, &options);
                apply_breach_check(
                    &mut report,
                    &inputs,
                    &BreachScanner::new(self.checker.as_ref()),
                );
                answer(&report, &inputs)
            }
            "vault.health.dev_files" => {
                let consent = Consent::new(folders(params)?).map_err(|e| invalid(e.to_string()))?;
                let findings = scan(&consent, &Limits::default())
                    .map_err(|e| refuse("scan", e.to_string()))?;
                Ok(json!({ "findings": findings }))
            }
            other => Err(refuse("unknown_method", format!("unknown method: {other}"))),
        }
    }
}
