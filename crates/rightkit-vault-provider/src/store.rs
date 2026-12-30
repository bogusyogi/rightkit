//! The vault's items as this library reads and writes them: the visible items, the passkey items and their records.
//!
//! A passkey is an item of kind `passkey` outside the reserved agent collection: the relying party and the credential id
//! as non-secret fields, and the versioned JSON record of `rightkit_passkeys::PasskeyCredential` as one secret field. The
//! field names come from the [`Layout`]. A record this build cannot read is skipped, never guessed at.

use std::collections::{BTreeMap, BTreeSet};

use base64ct::{Base64UrlUnpadded, Encoding};
use rightkit_passkeys as pk;
use rightkit_password_vault::{
    Error as VaultError, ItemDraft, ItemKind, ItemSummary, SecretString, Vault, AGENT_COLLECTION,
};
use zeroize::Zeroizing;

use crate::error::Failure;
use crate::layout::Layout;

/// A passkey item and its decoded record.
pub struct Stored {
    pub item: ItemSummary,
    pub credential: pk::PasskeyCredential,
}

/// All reserved agent collections, inspecting their names without opening item bodies.
pub(crate) fn agent_collections(vault: &Vault) -> Result<BTreeSet<String>, Failure> {
    Ok(vault
        .collection_names()?
        .into_iter()
        .filter(|(_, name)| name == AGENT_COLLECTION)
        .map(|(id, _)| id)
        .collect())
}

/// Every readable item of an unlocked vault outside the reserved agent collection.
pub fn visible_items(vault: &Vault) -> Result<Vec<ItemSummary>, Failure> {
    if !vault.is_unlocked() {
        return Err(Failure::new("locked", "the vault is locked"));
    }
    let hidden = agent_collections(vault)?;
    Ok(vault
        .list()?
        .into_iter()
        .filter(|item| !hidden.contains(&item.collection))
        .collect())
}

/// Looks up one readable item without opening any unrelated item body.
pub(crate) fn visible_item(
    vault: &Vault,
    id: &str,
    missing_detail: &'static str,
) -> Result<ItemSummary, Failure> {
    if !vault.is_unlocked() {
        return Err(Failure::new("locked", "the vault is locked"));
    }
    let missing = || Failure::new("not_found", missing_detail);
    let map_lookup_error = |error| match error {
        VaultError::Unknown(_) => missing(),
        other => Failure::from(other),
    };
    let hidden = agent_collections(vault)?;
    if !hidden.is_empty() && hidden.contains(&vault.collection_of(id).map_err(map_lookup_error)?) {
        return Err(missing());
    }
    // Unlike collection_of (metadata only), get refuses a trashed or tombstoned item.
    vault.get(id).map_err(map_lookup_error)
}

/// Every readable passkey of an unlocked vault, outside the reserved agent collection.
pub fn load_passkeys(vault: &Vault, layout: &Layout) -> Result<Vec<Stored>, Failure> {
    let mut out = Vec::new();
    for item in visible_items(vault)? {
        if item.kind != ItemKind::Passkey {
            continue;
        }
        let Ok(record) = vault.reveal(&item.id, &layout.passkey_record_field) else {
            continue;
        };
        let Ok(credential) = pk::PasskeyCredential::from_json_bytes(record.expose().as_bytes())
        else {
            continue;
        };
        out.push(Stored { item, credential });
    }
    Ok(out)
}

fn record_secret(credential: &pk::PasskeyCredential) -> Result<SecretString, Failure> {
    let json: Zeroizing<Vec<u8>> = credential.to_json_bytes()?;
    let text = String::from_utf8(json.to_vec())
        .map_err(|_| Failure::internal("the passkey record is not text"))?;
    Ok(SecretString::new(text))
}

/// The collection a new item goes into: the first one that is not the reserved agent collection.
pub fn target_collection(vault: &Vault) -> Result<String, Failure> {
    vault
        .collections()?
        .into_iter()
        .find(|c| c.name != AGENT_COLLECTION)
        .map(|c| c.id)
        .ok_or(Failure::new(
            "no_collection",
            "the vault has no collection to keep an item in",
        ))
}

/// Writes a new passkey item. The credential exists for the relying party only after this returns.
pub fn store_new(
    vault: &mut Vault,
    layout: &Layout,
    credential: &pk::PasskeyCredential,
    now: u64,
) -> Result<(), Failure> {
    let collection = target_collection(vault)?;
    let user = if credential.user_name().is_empty() {
        credential.user_display_name()
    } else {
        credential.user_name()
    };
    let mut fields = BTreeMap::new();
    fields.insert(
        layout.passkey_rp_id_field.clone(),
        credential.rp_id().to_string(),
    );
    fields.insert(
        layout.passkey_credential_id_field.clone(),
        Base64UrlUnpadded::encode_string(credential.credential_id()),
    );
    let mut secrets = BTreeMap::new();
    secrets.insert(
        layout.passkey_record_field.clone(),
        record_secret(credential)?,
    );
    vault.save(
        ItemDraft {
            id: None,
            collection,
            kind: ItemKind::Passkey,
            title: credential.rp_id().to_string(),
            username: Some(user.to_string()),
            origins: Vec::new(),
            fields,
            secrets,
            meta: None,
            keep_history: true,
        },
        now,
    )?;
    Ok(())
}

/// Writes a new revision of an existing passkey item with its record replaced (a device-bound credential's signature
/// counter moved). Every other secret field of the item is read and written back: a field left out of a save is removed.
/// History is not kept: this is state the library rewrites, and it drops the item's earlier versions.
pub fn store_update(
    vault: &mut Vault,
    layout: &Layout,
    item: &ItemSummary,
    credential: &pk::PasskeyCredential,
    now: u64,
) -> Result<(), Failure> {
    let mut secrets = BTreeMap::new();
    for name in &item.secret_fields {
        if *name != layout.passkey_record_field {
            secrets.insert(name.clone(), vault.reveal(&item.id, name)?);
        }
    }
    secrets.insert(
        layout.passkey_record_field.clone(),
        record_secret(credential)?,
    );
    vault.save(
        ItemDraft {
            id: Some(item.id.clone()),
            collection: item.collection.clone(),
            kind: item.kind,
            title: item.title.clone(),
            username: item.username.clone(),
            origins: item.origins.clone(),
            fields: item.fields.clone(),
            secrets,
            meta: Some(item.meta.clone()),
            keep_history: false,
        },
        now,
    )?;
    Ok(())
}
