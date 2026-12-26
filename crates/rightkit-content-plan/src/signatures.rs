//! Reusable caption signatures and account sets, over a host-implemented [`SignatureStore`]. Both belong to one
//! channel scope; every command checks its scope against a stored channel (`foreign_scope` otherwise). This module
//! makes NO network call and publishes nothing. Time comes only from `now` (read from the clock when absent).
//!
//! Signatures. A signature is a caption ending (an id, the text, an optional platform, how it joins the caption).
//! `signature.put` is a compare-and-swap on the revision; identical content keeps the revision.
//! `signature.apply` appends the signature to a caption and returns the finished caption only when it passes, in
//! this order: the signature's platform matches, the platform's sourced rules ([`crate::caption::check_caption`]),
//! then the scope's text gate ([`TextGate`], never recorded). A gate result other than `pass` is the error
//! `text_gate_refused` and nothing is returned. A caption that already ends with the signature text, set off by
//! whitespace or alone, is returned unchanged, so applying twice never doubles the ending.
//!
//! Account sets. A set is a name and one to ten distinct platforms of the owning scope (an account is keyed by scope
//! and platform). `account_set.targets` resolves each member through [`account_get`]: a member with no stored
//! account is reported `connected` false with the blocker `not_connected`, never dropped. A set grants nothing:
//! publishing still goes through the account's readiness, the approval gate and the publish quota.
//!
//! The tables are the host app's: the host implements [`SignatureStore`] (schema, migration and the compare-and-swap
//! writes) and [`TextGate`] (the scope's `gate.check`). The account readiness comes from [`AccountStore`].

use rightkit_platform_rules::Catalog;
use rightkit_social_publish::accounts::{account_get, AccountStore};
use rightkit_social_publish::calendar_time as time;
use rightkit_social_publish::util::{
    bad, in_txn, non_empty, parse_input, require_channel, to_value, WriteTxn,
};
use serde_json::{json, Value};

use crate::caption::check_caption;
use crate::protocol::{
    AccountSet, AccountSetDeleteInput, AccountSetGetInput, AccountSetListInput,
    AccountSetListOutput, AccountSetPutInput, AccountSetPutOutput, AccountSetTarget,
    AccountSetTargetsInput, AccountSetTargetsOutput, CaptionSignature, DeleteOutput, Scope,
    SignatureApplyInput, SignatureApplyOutput, SignatureDeleteInput, SignatureGetInput,
    SignatureListInput, SignatureListOutput, SignaturePutInput, SignaturePutOutput,
    SIGNATURE_SEPARATORS,
};
use crate::variants::{platform_ok, slug};
use crate::Fail;

/// Methods that write. A dry run reports these and writes nothing.
pub const WRITE_METHODS: &[&str] = &[
    "signature.put",
    "signature.delete",
    "account_set.put",
    "account_set.delete",
];

/// Every method this module routes.
pub const METHODS: &[&str] = &[
    "signature.put",
    "signature.get",
    "signature.list",
    "signature.delete",
    "signature.apply",
    "account_set.put",
    "account_set.get",
    "account_set.list",
    "account_set.delete",
    "account_set.targets",
];

const SIGNATURE_MAX_CHARS: usize = 500;
const CAPTION_MAX_CHARS: usize = 20_000;
const SET_NAME_MAX_CHARS: usize = 100;
const SET_MAX_PLATFORMS: usize = 10;

/// What the host app provides: the caption signature and account set tables and the platform-rule catalog.
/// Every method is one read or one write on the host's own database, on the caller's transaction. The
/// compare-and-swap writes take the revision the caller read; the host writes only where the stored revision
/// still equals it.
pub trait SignatureStore: WriteTxn {
    /// The sourced platform-rule catalog `signature.apply` checks the finished caption against.
    fn catalog(&self) -> &Catalog;
    /// One signature in scope.
    fn load_signature(
        &self,
        scope: &Scope,
        signature_id: &str,
    ) -> Result<Option<CaptionSignature>, Fail>;
    /// Stores a new signature (its revision, timestamps and separator are the signature's).
    fn insert_signature(&self, signature: &CaptionSignature) -> Result<(), Fail>;
    /// Overwrites platform, text, separator, revision and `updated_at` of the signature where the stored revision
    /// equals `expected_revision`. Returns whether a row changed.
    fn update_signature(
        &self,
        signature: &CaptionSignature,
        expected_revision: i64,
    ) -> Result<bool, Fail>;
    /// Removes one signature in scope. Returns whether a row was removed.
    fn delete_signature(&self, scope: &Scope, signature_id: &str) -> Result<bool, Fail>;
    /// Every signature in scope ordered by signature id; with `platform`, those that fit it (for that platform
    /// and those for every platform).
    fn list_signatures(
        &self,
        scope: &Scope,
        platform: Option<&str>,
    ) -> Result<Vec<CaptionSignature>, Fail>;
    /// One account set in scope.
    fn load_set(&self, scope: &Scope, set_id: &str) -> Result<Option<AccountSet>, Fail>;
    /// Stores a new account set. `platforms` is stored in the order given.
    fn insert_set(&self, set: &AccountSet) -> Result<(), Fail>;
    /// Overwrites name, platforms, revision and `updated_at` of the set where the stored revision equals
    /// `expected_revision`. Returns whether a row changed.
    fn update_set(&self, set: &AccountSet, expected_revision: i64) -> Result<bool, Fail>;
    /// Removes one account set in scope. Returns whether a row was removed.
    fn delete_set(&self, scope: &Scope, set_id: &str) -> Result<bool, Fail>;
    /// Every account set in scope ordered by set id.
    fn list_sets(&self, scope: &Scope) -> Result<Vec<AccountSet>, Fail>;
}

/// The scope's text gate, the last check `signature.apply` makes. The host runs `gate.check` with the input it
/// is given and returns the gate's result document. The gate is never recorded from here.
pub trait TextGate {
    /// `input` is `{scope, subject_id, text, policy_revision, record: false, now}`. Returns the gate's result
    /// (`disposition`, `blocking_rules`, `policy_revision`, `text_hash`).
    fn check(&self, input: Value) -> Result<Value, Fail>;
}

/// Route one method of this module. Unknown methods are `unknown_method`.
pub fn dispatch(
    store: &dyn SignatureStore,
    accounts: &dyn AccountStore,
    gate: &dyn TextGate,
    method: &str,
    input: Value,
) -> Result<Value, Fail> {
    match method {
        "signature.put" => signature_put(store, input),
        "signature.get" => signature_get(store, input),
        "signature.list" => signature_list(store, input),
        "signature.delete" => signature_delete(store, input),
        "signature.apply" => signature_apply(store, gate, input),
        "account_set.put" => set_put(store, input),
        "account_set.get" => set_get(store, input),
        "account_set.list" => set_list(store, input),
        "account_set.delete" => set_delete(store, input),
        "account_set.targets" => set_targets(store, accounts, input),
        other => Err(("unknown_method", format!("unknown method: {other}"))),
    }
}

fn conflict(msg: impl Into<String>) -> Fail {
    ("revision_conflict", msg.into())
}

fn invariant(msg: &str) -> Fail {
    ("db_error", format!("store invariant broken: {msg}"))
}

fn scope_json(scope: &Scope) -> Value {
    json!({ "venture": scope.venture, "channel": scope.channel, "account": scope.account })
}

fn signature_not_found(signature_id: &str) -> Fail {
    (
        "signature_not_found",
        format!("no signature {signature_id} for this scope"),
    )
}

fn set_not_found(set_id: &str) -> Fail {
    (
        "account_set_not_found",
        format!("no account set {set_id} for this scope"),
    )
}

/// The trimmed signature text: 1 to 500 characters, with no control character other than a line feed.
fn signature_text(raw: &str) -> Result<String, Fail> {
    let text = raw.trim();
    if text.is_empty() || text.chars().count() > SIGNATURE_MAX_CHARS {
        return Err(bad(format!(
            "text must be 1 to {SIGNATURE_MAX_CHARS} characters"
        )));
    }
    if text.chars().any(|c| c.is_control() && c != '\n') {
        return Err(bad("text must not contain control characters"));
    }
    Ok(text.to_string())
}

fn joiner(separator: &str) -> &'static str {
    match separator {
        "newline" => "\n",
        "space" => " ",
        _ => "\n\n",
    }
}

/// Whether `caption` already ends with the signature `text` as its own ending: the text is the whole caption, or
/// whitespace sits just before it. A plain suffix test is not enough: "OpenAI" ends with "AI" but is not signed
/// with it, so the signature must be appended.
pub fn ends_with_signature(caption: &str, text: &str) -> bool {
    let trimmed = caption.trim_end();
    match trimmed.strip_suffix(text) {
        Some(head) => match head.chars().last() {
            None => true,
            Some(c) => c.is_whitespace(),
        },
        None => false,
    }
}

// ---------------------------------------------------------------------------------------------------
// Signatures.
// ---------------------------------------------------------------------------------------------------

/// `signature.put`: create or replace one signature. See the module comment for the revision rule.
fn signature_put(store: &dyn SignatureStore, input: Value) -> Result<Value, Fail> {
    let req: SignaturePutInput = parse_input(input, "signature.put")?;
    slug(&req.signature_id, "signature_id")?;
    let text = signature_text(&req.text)?;
    if let Some(platform) = req.platform.as_deref() {
        platform_ok(platform)?;
    }
    let separator = match req.separator.as_deref() {
        None => SIGNATURE_SEPARATORS[0].to_string(),
        Some(s) if SIGNATURE_SEPARATORS.contains(&s) => s.to_string(),
        Some(s) => {
            return Err(bad(format!(
                "separator must be one of {}, got {s}",
                SIGNATURE_SEPARATORS.join(", ")
            )))
        }
    };
    let stamp = time::format_instant(time::now_secs(req.now.as_deref())?);

    let (signature, created, unchanged) = in_txn(store, || {
        require_channel(store, &req.scope)?;
        match store.load_signature(&req.scope, &req.signature_id)? {
            None => {
                if let Some(n) = req.expected_revision.filter(|n| *n != 0) {
                    return Err(conflict(format!(
                        "signature {} does not exist (revision 0); expected_revision {n} is stale",
                        req.signature_id
                    )));
                }
                let made = CaptionSignature {
                    scope: req.scope.clone(),
                    signature_id: req.signature_id.clone(),
                    platform: req.platform.clone(),
                    text: text.clone(),
                    separator: separator.clone(),
                    revision: 1,
                    created_at: stamp.clone(),
                    updated_at: stamp.clone(),
                };
                store.insert_signature(&made)?;
                Ok((made, true, false))
            }
            Some(cur) => {
                let expected = req.expected_revision.ok_or_else(|| {
                    (
                        "revision_required",
                        format!(
                            "signature {} exists: expected_revision is required",
                            req.signature_id
                        ),
                    )
                })?;
                if expected != cur.revision {
                    return Err(conflict(format!(
                        "signature {} is at revision {}; expected_revision {expected} is stale",
                        req.signature_id, cur.revision
                    )));
                }
                if cur.text == text && cur.platform == req.platform && cur.separator == separator {
                    return Ok((cur, false, true));
                }
                let changed = CaptionSignature {
                    platform: req.platform.clone(),
                    text: text.clone(),
                    separator: separator.clone(),
                    revision: cur.revision + 1,
                    updated_at: stamp.clone(),
                    ..cur
                };
                if !store.update_signature(&changed, expected)? {
                    return Err(conflict(format!(
                        "signature {} changed while it was being saved",
                        req.signature_id
                    )));
                }
                Ok((changed, false, false))
            }
        }
    })?;
    to_value(&SignaturePutOutput {
        signature,
        created,
        unchanged,
    })
}

/// `signature.get`: one signature of the scope.
fn signature_get(store: &dyn SignatureStore, input: Value) -> Result<Value, Fail> {
    let req: SignatureGetInput = parse_input(input, "signature.get")?;
    require_channel(store, &req.scope)?;
    let signature = store
        .load_signature(&req.scope, &req.signature_id)?
        .ok_or_else(|| signature_not_found(&req.signature_id))?;
    to_value(&signature)
}

/// `signature.list`: every signature of the scope, or those that fit one platform.
fn signature_list(store: &dyn SignatureStore, input: Value) -> Result<Value, Fail> {
    let req: SignatureListInput = parse_input(input, "signature.list")?;
    if let Some(platform) = req.platform.as_deref() {
        platform_ok(platform)?;
    }
    require_channel(store, &req.scope)?;
    let signatures = store.list_signatures(&req.scope, req.platform.as_deref())?;
    to_value(&SignatureListOutput {
        scope: req.scope,
        signatures,
    })
}

/// `signature.delete`: removes one signature. A stale `expected_revision` is `revision_conflict`.
fn signature_delete(store: &dyn SignatureStore, input: Value) -> Result<Value, Fail> {
    let req: SignatureDeleteInput = parse_input(input, "signature.delete")?;
    in_txn(store, || {
        require_channel(store, &req.scope)?;
        let cur = store
            .load_signature(&req.scope, &req.signature_id)?
            .ok_or_else(|| signature_not_found(&req.signature_id))?;
        if let Some(expected) = req.expected_revision {
            if expected != cur.revision {
                return Err(conflict(format!(
                    "signature {} is at revision {}; expected_revision {expected} is stale",
                    req.signature_id, cur.revision
                )));
            }
        }
        if !store.delete_signature(&req.scope, &req.signature_id)? {
            return Err(invariant("the signature to delete is missing"));
        }
        Ok(())
    })?;
    to_value(&DeleteOutput {
        scope: req.scope,
        id: req.signature_id,
        deleted: true,
    })
}

/// `signature.apply`: the caption with the signature appended, or an error. Writes nothing.
fn signature_apply(
    store: &dyn SignatureStore,
    gate: &dyn TextGate,
    input: Value,
) -> Result<Value, Fail> {
    let req: SignatureApplyInput = parse_input(input, "signature.apply")?;
    slug(&req.signature_id, "signature_id")?;
    platform_ok(&req.platform)?;
    non_empty(&req.subject_id, "subject_id")?;
    if req.caption.trim().is_empty() || req.caption.chars().count() > CAPTION_MAX_CHARS {
        return Err(bad(format!(
            "caption must be 1 to {CAPTION_MAX_CHARS} characters"
        )));
    }
    require_channel(store, &req.scope)?;
    let signature = store
        .load_signature(&req.scope, &req.signature_id)?
        .ok_or_else(|| signature_not_found(&req.signature_id))?;
    if let Some(fits) = signature.platform.as_deref() {
        if fits != req.platform {
            return Err((
                "platform_mismatch",
                format!(
                    "signature {} is for {fits}, not {}",
                    req.signature_id, req.platform
                ),
            ));
        }
    }
    let already_present = ends_with_signature(&req.caption, &signature.text);
    let caption = if already_present {
        req.caption.clone()
    } else {
        format!(
            "{}{}{}",
            req.caption.trim_end(),
            joiner(&signature.separator),
            signature.text
        )
    };

    check_caption(store.catalog(), &req.platform, &caption, req.now.as_deref())?;
    let gated = gate.check(json!({
        "scope": scope_json(&req.scope),
        "subject_id": req.subject_id,
        "text": caption,
        "policy_revision": req.policy_revision,
        "record": false,
        "now": req.now,
    }))?;
    let disposition = gated
        .get("disposition")
        .and_then(Value::as_str)
        .unwrap_or("block")
        .to_string();
    if disposition != "pass" {
        let rules = gated
            .get("blocking_rules")
            .and_then(Value::as_array)
            .map(|rules| {
                rules
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        return Err((
            "text_gate_refused",
            format!("the text gate returned {disposition} for the captioned text (blocking rules: {rules})"),
        ));
    }
    let policy_revision = gated
        .get("policy_revision")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let text_hash = gated
        .get("text_hash")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let characters = i64::try_from(caption.chars().count()).unwrap_or(i64::MAX);
    to_value(&SignatureApplyOutput {
        scope: req.scope,
        signature_id: req.signature_id,
        signature_revision: signature.revision,
        platform: req.platform,
        caption,
        characters,
        already_present,
        disposition,
        policy_revision,
        text_hash,
    })
}

// ---------------------------------------------------------------------------------------------------
// Account sets.
// ---------------------------------------------------------------------------------------------------

/// The trimmed set name (1 to 100 characters, no control characters) and the checked member list.
fn set_fields(name: &str, platforms: &[String]) -> Result<String, Fail> {
    let name = name.trim();
    if name.is_empty()
        || name.chars().count() > SET_NAME_MAX_CHARS
        || name.chars().any(char::is_control)
    {
        return Err(bad(format!(
            "name must be 1 to {SET_NAME_MAX_CHARS} characters with no control characters"
        )));
    }
    if platforms.is_empty() || platforms.len() > SET_MAX_PLATFORMS {
        return Err(bad(format!(
            "platforms must name 1 to {SET_MAX_PLATFORMS} platforms"
        )));
    }
    for (i, platform) in platforms.iter().enumerate() {
        platform_ok(platform)?;
        if platforms[..i].contains(platform) {
            return Err(bad(format!("platform {platform} is named twice")));
        }
    }
    Ok(name.to_string())
}

/// `account_set.put`: create or replace one set, with the same revision rule as `signature.put`.
fn set_put(store: &dyn SignatureStore, input: Value) -> Result<Value, Fail> {
    let req: AccountSetPutInput = parse_input(input, "account_set.put")?;
    slug(&req.set_id, "set_id")?;
    let name = set_fields(&req.name, &req.platforms)?;
    let stamp = time::format_instant(time::now_secs(req.now.as_deref())?);

    let (set, created, unchanged) = in_txn(store, || {
        require_channel(store, &req.scope)?;
        match store.load_set(&req.scope, &req.set_id)? {
            None => {
                if let Some(n) = req.expected_revision.filter(|n| *n != 0) {
                    return Err(conflict(format!(
                        "account set {} does not exist (revision 0); expected_revision {n} is stale",
                        req.set_id
                    )));
                }
                let made = AccountSet {
                    scope: req.scope.clone(),
                    set_id: req.set_id.clone(),
                    name: name.clone(),
                    platforms: req.platforms.clone(),
                    revision: 1,
                    created_at: stamp.clone(),
                    updated_at: stamp.clone(),
                };
                store.insert_set(&made)?;
                Ok((made, true, false))
            }
            Some(cur) => {
                let expected = req.expected_revision.ok_or_else(|| {
                    (
                        "revision_required",
                        format!(
                            "account set {} exists: expected_revision is required",
                            req.set_id
                        ),
                    )
                })?;
                if expected != cur.revision {
                    return Err(conflict(format!(
                        "account set {} is at revision {}; expected_revision {expected} is stale",
                        req.set_id, cur.revision
                    )));
                }
                if cur.name == name && cur.platforms == req.platforms {
                    return Ok((cur, false, true));
                }
                let changed = AccountSet {
                    name: name.clone(),
                    platforms: req.platforms.clone(),
                    revision: cur.revision + 1,
                    updated_at: stamp.clone(),
                    ..cur
                };
                if !store.update_set(&changed, expected)? {
                    return Err(conflict(format!(
                        "account set {} changed while it was being saved",
                        req.set_id
                    )));
                }
                Ok((changed, false, false))
            }
        }
    })?;
    to_value(&AccountSetPutOutput {
        set,
        created,
        unchanged,
    })
}

/// `account_set.get`: one set of the scope.
fn set_get(store: &dyn SignatureStore, input: Value) -> Result<Value, Fail> {
    let req: AccountSetGetInput = parse_input(input, "account_set.get")?;
    require_channel(store, &req.scope)?;
    let set = store
        .load_set(&req.scope, &req.set_id)?
        .ok_or_else(|| set_not_found(&req.set_id))?;
    to_value(&set)
}

/// `account_set.list`: every set of the scope, ordered by set id.
fn set_list(store: &dyn SignatureStore, input: Value) -> Result<Value, Fail> {
    let req: AccountSetListInput = parse_input(input, "account_set.list")?;
    require_channel(store, &req.scope)?;
    let sets = store.list_sets(&req.scope)?;
    to_value(&AccountSetListOutput {
        scope: req.scope,
        sets,
    })
}

/// `account_set.delete`: removes one set. A stale `expected_revision` is `revision_conflict`.
fn set_delete(store: &dyn SignatureStore, input: Value) -> Result<Value, Fail> {
    let req: AccountSetDeleteInput = parse_input(input, "account_set.delete")?;
    in_txn(store, || {
        require_channel(store, &req.scope)?;
        let cur = store
            .load_set(&req.scope, &req.set_id)?
            .ok_or_else(|| set_not_found(&req.set_id))?;
        if let Some(expected) = req.expected_revision {
            if expected != cur.revision {
                return Err(conflict(format!(
                    "account set {} is at revision {}; expected_revision {expected} is stale",
                    req.set_id, cur.revision
                )));
            }
        }
        if !store.delete_set(&req.scope, &req.set_id)? {
            return Err(invariant("the account set to delete is missing"));
        }
        Ok(())
    })?;
    to_value(&DeleteOutput {
        scope: req.scope,
        id: req.set_id,
        deleted: true,
    })
}

/// `account_set.targets`: every member resolved to its stored account and readiness. Reads only.
fn set_targets(
    store: &dyn SignatureStore,
    accounts: &dyn AccountStore,
    input: Value,
) -> Result<Value, Fail> {
    let req: AccountSetTargetsInput = parse_input(input, "account_set.targets")?;
    require_channel(store, &req.scope)?;
    let set = store
        .load_set(&req.scope, &req.set_id)?
        .ok_or_else(|| set_not_found(&req.set_id))?;
    let mut targets = Vec::new();
    let mut publishable = Vec::new();
    for platform in &set.platforms {
        let got = account_get(
            accounts,
            json!({ "scope": scope_json(&req.scope), "platform": platform, "now": req.now }),
        );
        let target = match got {
            Ok(account) => {
                let can_publish = account
                    .pointer("/readiness/can_publish")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let blockers: Vec<String> = account
                    .pointer("/readiness/blockers")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                let connected = account
                    .get("connection_state")
                    .and_then(Value::as_str)
                    .is_some_and(|state| state != "not_connected");
                AccountSetTarget {
                    platform: platform.clone(),
                    connected,
                    can_publish,
                    blockers,
                    handle: account
                        .get("handle")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                }
            }
            Err(("not_found", _)) => AccountSetTarget {
                platform: platform.clone(),
                connected: false,
                can_publish: false,
                blockers: vec!["not_connected".to_string()],
                handle: None,
            },
            Err(fail) => return Err(fail),
        };
        if target.can_publish {
            publishable.push(target.platform.clone());
        }
        targets.push(target);
    }
    to_value(&AccountSetTargetsOutput {
        scope: req.scope,
        set_id: req.set_id,
        revision: set.revision,
        targets,
        publishable,
    })
}

#[cfg(test)]
mod tests {
    use super::ends_with_signature;

    #[test]
    fn a_signature_inside_a_word_is_not_already_present() {
        // "AI" is the end of "OpenAI" but not the signature: the signature must be appended.
        assert!(!ends_with_signature("Built with OpenAI", "AI"));
        assert!(!ends_with_signature("Built with OpenAI\n", "AI"));
    }

    #[test]
    fn a_signature_set_off_by_whitespace_or_standing_alone_is_already_present() {
        assert!(ends_with_signature("Built with AI", "AI"));
        assert!(ends_with_signature("AI", "AI"));
        assert!(ends_with_signature("Hello\n\nAI  \n", "AI"));
    }
}
