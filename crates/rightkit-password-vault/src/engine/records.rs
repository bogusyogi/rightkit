//! The owner's commands on one record: safe edits, earlier versions, the trash, search and templates.

use serde::Deserialize;

use super::*;
use crate::accounts::{self, Defaults};
use crate::generated::{self, GeneratedKind};
use crate::passphrase::{self, PassphraseOptions, UsernameStyle};
use crate::search::{self, Query};
use crate::template::{self, Template};
use crate::vault::{ItemMeta, ItemPatch, VersionInfo};
use crate::{events, hotp, recovery_codes};

/// Window commands, answered by [`call`]. No other channel may call them.
pub(super) const METHODS: &[&str] = &[
    "vault.edit",
    "vault.versions",
    "vault.version.reveal",
    "vault.version.restore",
    "vault.versions.clear",
    "vault.trash",
    "vault.trash.list",
    "vault.trash.restore",
    "vault.trash.purge",
    "vault.templates",
    "vault.forms",
    "vault.form",
    "vault.item_type.new",
    "vault.search",
    "vault.hotp",
    "vault.recovery_code.status",
    "vault.recovery_code.take",
    "vault.recovery_code.replace",
    "vault.generated.keep",
    "vault.generated.list",
    "vault.generated.reveal",
    "vault.generated.forget",
    "vault.generated.clear",
    "vault.events",
    "vault.defaults.get",
    "vault.defaults.set",
    "vault.validate",
];

/// Refuses an item of the reserved agent collection, in the trash or not.
fn owner_item<'a>(vault: &Vault, params: &'a Value) -> JobResult<&'a str> {
    let id = text(params, "id")?;
    let collection = vault.collection_of(id).map_err(vault_error)?;
    if agent_collection_id(vault)?.as_deref() == Some(collection.as_str()) {
        return Err(reserved_item());
    }
    Ok(id)
}

pub(super) fn optional_text(params: &Value, name: &str) -> JobResult<Option<String>> {
    match params.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(refuse("invalid", format!("`{name}` must be text"))),
    }
}

pub(super) fn optional_list(params: &Value, name: &str) -> JobResult<Option<Vec<String>>> {
    match params.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(list)) => list
            .iter()
            .map(|entry| {
                entry
                    .as_str()
                    .map(str::to_string)
                    .ok_or_else(|| refuse("invalid", format!("`{name}` values must be text")))
            })
            .collect::<JobResult<_>>()
            .map(Some),
        Some(_) => Err(refuse("invalid", format!("`{name}` must be a list"))),
    }
}

pub(super) fn parse_meta(params: &Value) -> JobResult<Option<ItemMeta>> {
    match params.get("meta") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => ItemMeta::deserialize(value)
            .map(Some)
            .map_err(|_| refuse("invalid", "`meta` is not an item's details")),
    }
}

pub(super) fn expected_revision(params: &Value) -> JobResult<u64> {
    params
        .get("expected_revision")
        .and_then(Value::as_u64)
        .ok_or_else(|| refuse("invalid", "`expected_revision` must be an integer"))
}

/// A whole number from 0 to 255; 0 when absent.
pub(super) fn small(params: &Value, name: &str) -> JobResult<u8> {
    match params.get(name) {
        None | Some(Value::Null) => Ok(0),
        Some(value) => value
            .as_u64()
            .and_then(|n| u8::try_from(n).ok())
            .ok_or_else(|| refuse("invalid", format!("`{name}` must be a small number"))),
    }
}

pub(super) fn passphrase(params: &Value) -> JobResult<Value> {
    let defaults = PassphraseOptions::default();
    let flag = |name: &str| params.get(name).and_then(Value::as_bool).unwrap_or(false);
    let options = PassphraseOptions {
        words: match small(params, "words")? {
            0 => defaults.words,
            words => words,
        },
        separator: optional_text(params, "separator")?.unwrap_or(defaults.separator),
        capitalize: flag("capitalize"),
        number: flag("number"),
    };
    let value = passphrase::generate_passphrase(&options).map_err(vault_error)?;
    let bits = passphrase::passphrase_entropy_bits(&options);
    Ok(json!({ "value": value.expose(), "entropy_bits": bits }))
}

pub(super) fn username(params: &Value) -> JobResult<Value> {
    let style = match optional_text(params, "style")?.as_deref() {
        None | Some("words") => UsernameStyle::Words,
        Some("random") => UsernameStyle::Random,
        Some(_) => return Err(refuse("invalid", "`style` must be `words` or `random`")),
    };
    let value = passphrase::generate_username(style).map_err(vault_error)?;
    Ok(json!({ "value": value }))
}

pub(super) fn pin(params: &Value) -> JobResult<Value> {
    let length = match params.get("length") {
        None | Some(Value::Null) => 6usize,
        Some(v) => v
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| refuse("invalid", "`length` must be a small integer"))?,
    };
    let value = crate::pin::generate_pin(length).map_err(vault_error)?;
    Ok(json!({ "value": value.expose() }))
}

fn patch(vault: &Vault, params: &Value) -> JobResult<ItemPatch> {
    let collection = optional_text(params, "collection")?;
    if collection.is_some() && collection == agent_collection_id(vault)? {
        return Err(reserved_item());
    }
    Ok(ItemPatch {
        collection,
        kind: optional_text(params, "kind")?
            .map(|name| parse_kind(&name))
            .transpose()?,
        title: optional_text(params, "title")?,
        username: optional_text(params, "username")?,
        origins: optional_list(params, "origins")?,
        fields: match params.get("fields") {
            None | Some(Value::Null) => None,
            Some(_) => Some(text_map(params, "fields")?),
        },
        set_secrets: text_map(params, "set_secrets")?
            .into_iter()
            .map(|(name, value)| (name, SecretString::new(value)))
            .collect(),
        remove_secrets: optional_list(params, "remove_secrets")?.unwrap_or_default(),
        meta: parse_meta(params)?,
    })
}

fn version_json(version: &VersionInfo) -> Value {
    json!({
        "revision": version.revision,
        "replaced_at": version.replaced_at,
        "title": version.title,
        "username": version.username,
        "origins": version.origins,
        "fields": version.fields,
        "secret_fields": version.secret_fields,
        "hidden_fields": hidden_fields_of(&version.secret_fields),
    })
}

fn template_json(template: &Template) -> Value {
    json!({
        "id": template.id,
        "kind": kind_name(template.kind),
        "fields": template.fields.iter().map(|field| json!({
            "name": field.name,
            "kind": field.kind,
            "secret": field.secret,
            "required": field.required,
            "generate": template::generates(field),
        })).collect::<Vec<_>>(),
        "managed_fields": template::MANAGED_FIELDS,
    })
}

pub(super) fn call(vault: &mut Vault, method: &str, params: &Value) -> JobResult<Value> {
    match method {
        "vault.edit" => {
            let id = owner_item(vault, params)?;
            let expected = expected_revision(params)?;
            let patch = patch(vault, params)?;
            refuse_attachment_names(
                patch
                    .set_secrets
                    .keys()
                    .chain(patch.remove_secrets.iter())
                    .map(String::as_str),
            )?;
            if let Some(fields) = &patch.fields {
                let stored = vault.get(id).map_err(vault_error)?.fields;
                refuse_managed_change(&stored, fields)?;
            }
            let saved = vault
                .edit(id, expected, patch, now())
                .map_err(vault_error)?;
            Ok(summary_json(&saved))
        }
        "vault.versions" => {
            let id = owner_item(vault, params)?;
            let versions = vault.versions(id).map_err(vault_error)?;
            Ok(json!({ "versions": versions.iter().map(version_json).collect::<Vec<_>>() }))
        }
        "vault.version.reveal" => {
            let id = owner_item(vault, params)?;
            let field = text(params, "field")?;
            refuse_unrevealable(field)?;
            let secret = vault
                .reveal_version(id, text(params, "revision")?, field)
                .map_err(vault_error)?;
            Ok(json!({ "value": secret.expose() }))
        }
        "vault.version.restore" => {
            let id = owner_item(vault, params)?;
            let restored = vault
                .restore_version(id, text(params, "revision")?, now())
                .map_err(vault_error)?;
            Ok(summary_json(&restored))
        }
        "vault.versions.clear" => {
            let id = owner_item(vault, params)?;
            let cleared = vault.clear_history(id, now()).map_err(vault_error)?;
            Ok(summary_json(&cleared))
        }
        "vault.trash" => {
            let id = owner_item(vault, params)?;
            vault.trash(id, now()).map_err(vault_error)?;
            Ok(json!({ "trashed": true }))
        }
        "vault.trash.list" => {
            let hidden = agent_collection_id(vault)?;
            let trashed = vault.trashed().map_err(vault_error)?;
            Ok(json!({
                "items": trashed
                    .iter()
                    .filter(|t| hidden.as_deref() != Some(t.summary.collection.as_str()))
                    .map(|t| json!({ "item": summary_json(&t.summary), "trashed_at": t.trashed_at }))
                    .collect::<Vec<_>>()
            }))
        }
        "vault.trash.restore" => {
            let id = owner_item(vault, params)?;
            let restored = vault.untrash(id, now()).map_err(vault_error)?;
            Ok(summary_json(&restored))
        }
        "vault.trash.purge" => {
            let purged = vault.purge_trash(now()).map_err(vault_error)?;
            Ok(json!({ "purged": purged.len() }))
        }
        "vault.templates" => {
            let all = template::templates();
            Ok(json!({ "templates": all.iter().map(template_json).collect::<Vec<_>>() }))
        }
        "vault.forms" => Ok(json!({ "forms": crate::form::forms() })),
        "vault.form" => {
            let id = owner_item(vault, params)?;
            let summary = vault.get(id).map_err(vault_error)?;
            Ok(json!(crate::form::form_of(summary.kind, &summary.meta)))
        }
        "vault.item_type.new" => {
            let id = owner_item(vault, params)?;
            let summary = vault.get(id).map_err(vault_error)?;
            let meta =
                crate::form::from_definition(&summary.id, &summary.meta).map_err(vault_error)?;
            let form = crate::form::form_of(crate::ItemKind::Record, &meta);
            Ok(json!({ "meta": meta, "form": form }))
        }
        "vault.search" => {
            let query = match params.get("query") {
                None | Some(Value::Null) => Query::default(),
                Some(query) => Query::deserialize(query)
                    .map_err(|_| refuse("invalid", "`query` is not a search"))?,
            };
            let hidden = agent_collection_id(vault)?;
            let mut items = vault.list().map_err(vault_error)?;
            items.retain(|item| hidden.as_deref() != Some(item.collection.as_str()));
            let found = search::search(&items, &query);
            Ok(json!({
                "items": found
                    .iter()
                    .filter_map(|hit| items.get(hit.index))
                    .map(summary_json)
                    .collect::<Vec<_>>()
            }))
        }
        "vault.validate" => {
            let kind = parse_kind(text(params, "kind")?)?;
            let meta = parse_meta(params)?.unwrap_or_default();
            let secrets: BTreeMap<String, SecretString> = text_map(params, "secrets")?
                .into_iter()
                .map(|(name, value)| (name, SecretString::new(value)))
                .collect();
            let stored = optional_list(params, "stored")?.unwrap_or_default();
            template::validate_with_stored(
                kind,
                &meta,
                &text_map(params, "fields")?,
                &secrets,
                &stored,
            )
            .map_err(vault_error)?;
            Ok(json!({ "valid": true }))
        }
        "vault.hotp" => {
            let id = owner_item(vault, params)?;
            let code =
                hotp::next(vault, id, expected_revision(params)?, now()).map_err(vault_error)?;
            Ok(json!({ "code": code.code, "counter": code.counter, "revision": code.revision }))
        }
        "vault.recovery_code.status" => {
            let id = owner_item(vault, params)?;
            let status = recovery_codes::status(vault, id).map_err(vault_error)?;
            Ok(json!({ "total": status.total, "left": status.left }))
        }
        "vault.recovery_code.take" => {
            let id = owner_item(vault, params)?;
            let code = recovery_codes::take_next(vault, id, expected_revision(params)?, now())
                .map_err(vault_error)?;
            Ok(json!({ "value": code.expose() }))
        }
        "vault.recovery_code.replace" => {
            let id = owner_item(vault, params)?;
            let expected = expected_revision(params)?;
            let status =
                recovery_codes::replace(vault, id, expected, text(params, "codes")?, now())
                    .map_err(vault_error)?;
            Ok(json!({ "total": status.total, "left": status.left }))
        }
        "vault.generated.keep" => {
            let kind = GeneratedKind::deserialize(params.get("kind").unwrap_or(&Value::Null))
                .map_err(|_| refuse("invalid", "`kind` is not a kind of generated value"))?;
            let value = SecretString::new(text(params, "value")?.to_string());
            let id = generated::remember(vault, kind, value, now()).map_err(vault_error)?;
            Ok(json!({ "id": id }))
        }
        "vault.generated.list" => {
            let kept = generated::list(vault, now()).map_err(vault_error)?;
            Ok(json!({
                "values": kept
                    .iter()
                    .map(|v| json!({ "id": v.id, "kind": v.kind, "at": v.at, "length": v.length }))
                    .collect::<Vec<_>>()
            }))
        }
        "vault.generated.reveal" => {
            let value =
                generated::reveal(vault, text(params, "id")?, now()).map_err(vault_error)?;
            Ok(json!({ "value": value.expose() }))
        }
        "vault.generated.forget" => {
            generated::forget(vault, text(params, "id")?, now()).map_err(vault_error)?;
            Ok(json!({ "forgotten": true }))
        }
        "vault.generated.clear" => {
            generated::clear(vault).map_err(vault_error)?;
            Ok(json!({ "cleared": true }))
        }
        "vault.events" => {
            let events = events::list(vault, now()).map_err(vault_error)?;
            Ok(json!({ "events": events }))
        }
        "vault.defaults.get" => {
            let defaults = accounts::defaults(vault).map_err(vault_error)?;
            Ok(json!(defaults))
        }
        "vault.defaults.set" => {
            let defaults = Defaults::deserialize(params)
                .map_err(|_| refuse("invalid", "the defaults are not readable"))?;
            for id in [&defaults.card, &defaults.identity].into_iter().flatten() {
                if in_agent_collection(vault, id)? {
                    return Err(reserved_item());
                }
            }
            if defaults.collection.is_some() && defaults.collection == agent_collection_id(vault)? {
                return Err(reserved_collection());
            }
            accounts::set_defaults(vault, &defaults).map_err(vault_error)?;
            Ok(json!(defaults))
        }
        other => Err(refuse("unknown_method", format!("unknown method: {other}"))),
    }
}
