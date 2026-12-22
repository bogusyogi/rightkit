//! The neutral item, the limits and the reconciliation report.
//!
//! The report types hold names, counts, record references and booleans. There is no field in them that can hold a
//! secret value, and none of them derives anything from one except the booleans `weak` and `reused`.

use std::collections::BTreeMap;

use rightkit_password_vault::{ItemDraft, ItemKind, SecretString};
use serde::Serialize;

use crate::error::{Error, Result};

/// Bounds on every input. Exceeding one is an error that names the line or record, never a truncation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Largest input file, and the largest an archive entry may inflate to.
    pub max_bytes: usize,
    /// Most source rows or records.
    pub max_items: usize,
    /// Longest single field value, in bytes.
    pub max_field_len: usize,
    /// Most entries in a 1PUX archive.
    pub max_archive_entries: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            max_bytes: 64 * 1024 * 1024,
            max_items: 50_000,
            max_field_len: 256 * 1024,
            max_archive_entries: 20_000,
        }
    }
}

/// Which export an input is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceFormat {
    NordPassCsv,
    OnePasswordCsv,
    OnePasswordPux,
    BitwardenCsv,
    BitwardenJson,
    /// KeePass 2.x "KeePass XML (2.x)" export. A `.kdbx` database is not read; see `Error::Unsupported`.
    KeePassXml,
    /// FIDO Credential Exchange Format, JSON form (version 1.x).
    CredentialExchangeJson,
    /// This crate's own passphrase-sealed export.
    RightPassExport,
}

impl SourceFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            SourceFormat::NordPassCsv => "nordpass_csv",
            SourceFormat::OnePasswordCsv => "1password_csv",
            SourceFormat::OnePasswordPux => "1password_1pux",
            SourceFormat::BitwardenCsv => "bitwarden_csv",
            SourceFormat::BitwardenJson => "bitwarden_json",
            SourceFormat::KeePassXml => "keepass_xml",
            SourceFormat::CredentialExchangeJson => "fido_cxf_json",
            SourceFormat::RightPassExport => "rightpass_export",
        }
    }
}

/// Where in the source something came from, and what the owner called it there. Never a value of a secret field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SourceRef {
    /// `line 7` (CSV, the line the row starts on) or `item 3` / `vault 1 item 3` / `account 1 entry 3` (structured).
    pub record: String,
    /// The title the source gave the item (may be empty when the source gave none).
    pub title: String,
}

/// One item in the shape the vault stores. Secrets are `SecretString`s (zeroed on drop, no `Clone`, `Debug` prints a length).
pub struct ImportedItem {
    pub source: SourceRef,
    pub kind: ItemKind,
    pub title: String,
    pub username: Option<String>,
    /// Exact https origins only (`Origin::parse` accepted them). A URL that is not one is in `fields` as `source_url`.
    pub origins: Vec<String>,
    /// Non-secret labelled fields. Names from the source that the vault does not define are prefixed `custom.`.
    pub fields: BTreeMap<String, String>,
    /// Secret fields by vault name: `password`, `totp_seed`, `note`, `number`, `cvc`, `pin`, `private_key`, `token`, `custom.*`.
    pub secrets: BTreeMap<String, SecretString>,
    /// The source folder path (`A/B`). The owner chooses whether it becomes a tag or a collection; see `ImportReport::folders`.
    pub folder: Option<String>,
}

impl ImportedItem {
    /// The vault's `ItemDraft` for `vault.save` (a new item: `id` is `None`). Secrets move, they are not copied.
    pub fn into_draft(self, collection: &str) -> ItemDraft {
        ItemDraft {
            id: None,
            collection: collection.to_string(),
            kind: self.kind,
            title: self.title,
            username: self.username,
            origins: self.origins,
            fields: self.fields,
            secrets: self.secrets,
            meta: None,
            keep_history: true,
        }
    }
}

impl std::fmt::Debug for ImportedItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImportedItem")
            .field("source", &self.source)
            .field("kind", &self.kind)
            .field("title", &self.title)
            .field("secret_fields", &self.secrets.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// Counts for one item type. `rows == imported + rejected + merged_duplicates + register_again` always holds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct TypeCount {
    /// Items the source held of this type (a login that carries a passkey counts one login and one passkey).
    pub rows: usize,
    pub imported: usize,
    /// Not imported, each listed in `ImportReport::rejected` with its reason.
    pub rejected: usize,
    /// Exact duplicates folded into an earlier item, each listed in `duplicates`.
    pub merged_duplicates: usize,
    /// Not exportable by the source; the owner registers it again (`must_register_again`).
    pub register_again: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Rejected {
    pub item: SourceRef,
    pub reason: String,
}

/// Source fields that had no place in the vault item, by name. The values are not kept anywhere in the report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Unmapped {
    pub item: SourceRef,
    pub fields: Vec<String>,
}

/// A passkey the source cannot export. Nothing is claimed to have migrated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RegisterAgain {
    pub item: SourceRef,
    pub rp_id: Option<String>,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Flagged {
    pub item: SourceRef,
    /// `no_url`, `url_not_https`, `url_no_scheme`, `url_invalid`, `multiple_urls`, `deleted_in_source`, `archived_in_source`,
    /// `match_rule_dropped`, `passkey_unrecognised_algorithm`, `passkey_origin_unusable`.
    pub flags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DuplicateGroup {
    /// `exact_merged` (identical content: the first kept, the others dropped) or `same_origin_and_username`
    /// (the content differs, for example another password: every item is kept for the owner to choose).
    pub kind: String,
    pub origin: Option<String>,
    pub username: Option<String>,
    /// The first entry is the item that was kept (exact) or the first seen (near).
    pub items: Vec<SourceRef>,
}

/// Password health as booleans only. The password is not in the report; neither is anything derived from it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PasswordFlag {
    pub item: SourceRef,
    pub weak: bool,
    pub reused: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ImportReport {
    pub format: String,
    /// Counts by item type (`login`, `note`, `card`, `identity`, `passkey`, `ssh_key`, `api_credential`, `unknown`).
    pub counts: BTreeMap<String, TypeCount>,
    /// True when every type's rows equal the sum of its outcomes.
    pub totals_reconcile: bool,
    pub rejected: Vec<Rejected>,
    pub unmapped: Vec<Unmapped>,
    pub must_register_again: Vec<RegisterAgain>,
    pub flagged: Vec<Flagged>,
    pub duplicates: Vec<DuplicateGroup>,
    pub passwords_checked: usize,
    /// Only items that are weak or reused. `weak` is a length-and-variety heuristic, not a strength meter.
    pub password_flags: Vec<PasswordFlag>,
    /// Source folder path -> items imported into it. Nothing is assigned: the owner picks tag or collection.
    pub folders: BTreeMap<String, usize>,
    /// Source-wide remarks: keys of the file that no item owns, derived metadata deliberately not stored.
    pub notes: Vec<String>,
}

impl ImportReport {
    /// The report as JSON, for the owner to keep beside the staging vault.
    pub fn to_json(&self) -> Result<String> {
        serde_json::to_string_pretty(self).map_err(|_| Error::Crypto("report serialisation"))
    }
}

/// What a parser returns: the items to save and the report that accounts for every source row.
#[derive(Debug)]
pub struct ImportBatch {
    pub items: Vec<ImportedItem>,
    pub report: ImportReport,
}

impl ImportBatch {
    /// Turn every item into a draft for `collection`, keeping the report.
    pub fn into_drafts(self, collection: &str) -> (Vec<ItemDraft>, ImportReport) {
        let drafts = self
            .items
            .into_iter()
            .map(|item| item.into_draft(collection))
            .collect();
        (drafts, self.report)
    }
}
