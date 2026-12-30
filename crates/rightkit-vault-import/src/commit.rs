//! Committing a parsed import into an unlocked vault: the duplicate rule, folders and tags, and what became of each
//! source record. [`plan`] reports the decisions without writing; [`commit`] makes them.
//!
//! An item is already present when the vault holds an item of the same kind, with the same username (case and
//! surrounding spaces ignored), a shared origin (or the same title when neither item has an origin), the same secrets and
//! every plain field of the imported item.
//! The same account with other content is never overwritten: it is saved beside the existing item under
//! [`DuplicateMode::KeepBoth`], or reported as a failure under [`DuplicateMode::Skip`]. Running the same batch again saves
//! only what is missing.

use std::collections::{BTreeMap, HashMap};
use std::io::Cursor;
use std::path::{Path, PathBuf};

use rightkit_password_vault::attachment::{Attachment, MAX_ATTACHMENTS};
use rightkit_password_vault::names::{PASSKEY_CREDENTIAL_ID_FIELD, PASSKEY_RP_ID_FIELD};
use rightkit_password_vault::{
    Collection, FieldKind, ItemDraft, ItemKind, ItemMeta, ItemSummary, Origin, Vault,
    AGENT_COLLECTION,
};
use serde::Serialize;

use crate::error::{Error, Result};
use crate::model::{ImportBatch, ImportReport, ImportedItem, SourceRef};

/// The vault's reserved agent collection. An import never writes into it.
const OTHER_PASSWORD: &str =
    "the vault already holds this account with other content; not saved (duplicates: skip)";

/// What becomes of an item's source folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FolderMode {
    /// The folder path is added to the item's tags.
    #[default]
    Tags,
    /// The folder path is kept as the item's folder.
    Folder,
    /// Each folder becomes a collection, created when the vault does not have it.
    Collections,
    /// The folder is not kept.
    Ignore,
}

/// What happens to an item whose account the vault already holds with other content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DuplicateMode {
    /// Not saved; listed in [`CommitOutcome::failed`] with the reason.
    #[default]
    Skip,
    /// Saved as a second item beside the existing one.
    KeepBoth,
}

/// How an import is placed in the vault.
#[derive(Debug, Clone, Default)]
pub struct CommitOptions {
    /// The target collection id. `None` takes the first collection that is not the agent's.
    pub collection: Option<String>,
    pub folders: FolderMode,
    pub duplicates: DuplicateMode,
    /// A tag added to every saved item.
    pub tag: Option<String>,
    /// Where sealed attachment files are written when imported items carry attachments (e.g. 1PUX).
    pub attachments_dir: Option<PathBuf>,
}

/// What [`commit`] would do. Counts and collection names only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Plan {
    /// The collection id that items go to unless a folder names another.
    pub collection: String,
    pub to_save: usize,
    /// Items the vault already holds unchanged.
    pub already_present: usize,
    /// Items whose account the vault holds with other content: saved under `KeepBoth`, otherwise not saved.
    pub other_password: usize,
    /// Collections that folders would create.
    pub new_collections: Vec<String>,
}

/// Preview of what [`commit`] would do, including per-item placement or metadata validation failures.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DetailedPlan {
    #[serde(flatten)]
    pub plan: Plan,
    /// Items that fail placement, collection matching, or metadata validation and would not be saved.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<Failure>,
    /// The rows counted in `already_present`.
    #[serde(skip)]
    pub present_rows: Vec<SourceRef>,
    /// The rows counted in `other_password`.
    #[serde(skip)]
    pub other_rows: Vec<SourceRef>,
}

/// An item that was not saved, with the reason. The reason carries no secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Failure {
    pub source: SourceRef,
    pub reason: String,
}

/// The result of [`commit`]. `saved + skipped_present + failed.len()` is the number of items in the batch.
#[derive(Debug)]
pub struct CommitOutcome {
    pub saved: usize,
    /// Items the vault already held unchanged; nothing was written for them.
    pub skipped_present: usize,
    pub failed: Vec<Failure>,
    /// The parser's report, returned with the outcome.
    pub report: ImportReport,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    New,
    Present,
    OtherPassword,
}

/// One item the account index knows: a vault item by id, or an item of this batch that [`plan`] has not saved.
struct Entry<'a> {
    id: Option<String>,
    pending: Option<&'a ImportedItem>,
    kind: ItemKind,
    username: String,
    title: String,
    origins: Vec<String>,
    fields: BTreeMap<String, String>,
    secret_names: Vec<String>,
}

impl<'a> Entry<'a> {
    fn stored(summary: &ItemSummary) -> Entry<'a> {
        Entry {
            id: Some(summary.id.clone()),
            pending: None,
            kind: summary.kind,
            username: fold(summary.username.as_deref().unwrap_or("")),
            title: fold(&summary.title),
            origins: summary.origins.clone(),
            fields: summary.fields.clone(),
            secret_names: summary.secret_fields.clone(),
        }
    }

    fn planned(item: &'a ImportedItem) -> Entry<'a> {
        Entry {
            id: None,
            pending: Some(item),
            kind: item.kind,
            username: fold(item.username.as_deref().unwrap_or("")),
            title: fold(&item.title),
            origins: item.origins.clone(),
            fields: item.fields.clone(),
            secret_names: item.secrets.keys().cloned().collect(),
        }
    }
}

#[derive(Default)]
struct Index<'a> {
    entries: Vec<Entry<'a>>,
    by_account: HashMap<(ItemKind, String), Vec<usize>>,
}

impl<'a> Index<'a> {
    fn push(&mut self, entry: Entry<'a>) {
        let key = (entry.kind, entry.username.clone());
        let at = self.entries.len();
        self.entries.push(entry);
        self.by_account.entry(key).or_default().push(at);
    }
}

fn fold(text: &str) -> String {
    text.trim().to_lowercase()
}

fn same_place(entry: &Entry<'_>, item: &ImportedItem) -> bool {
    if entry.origins.is_empty() && item.origins.is_empty() {
        return entry.title == fold(&item.title);
    }
    entry
        .origins
        .iter()
        .any(|origin| item.origins.contains(origin))
}

/// Whether the entry holds every plain field of `item`. An item without secrets (an address, a network) differs only here.
fn holds_fields(entry: &Entry<'_>, item: &ImportedItem) -> bool {
    item.fields
        .iter()
        .all(|(name, value)| entry.fields.get(name) == Some(value))
}

fn same_secrets(vault: &Vault, entry: &Entry<'_>, item: &ImportedItem) -> Result<bool> {
    if entry.secret_names.len() != item.secrets.len()
        || !item
            .secrets
            .keys()
            .all(|name| entry.secret_names.contains(name))
    {
        return Ok(false);
    }
    if let Some(planned) = entry.pending {
        return Ok(item.secrets.iter().all(|(name, value)| {
            planned
                .secrets
                .get(name)
                .is_some_and(|other| other.expose() == value.expose())
        }));
    }
    let Some(id) = entry.id.as_deref() else {
        return Ok(false);
    };
    for (name, value) in &item.secrets {
        if vault.reveal(id, name)?.expose() != value.expose() {
            return Ok(false);
        }
    }
    Ok(true)
}

fn verdict(vault: &Vault, index: &Index<'_>, item: &ImportedItem) -> Result<Verdict> {
    // A passkey is the one its relying party knows by credential id. One site and account can hold several, and the
    // stored record changes with use, so neither the account nor the secrets tell them apart.
    if item.kind == ItemKind::Passkey {
        if let (Some(rp), Some(id)) = (
            item.fields.get(PASSKEY_RP_ID_FIELD),
            item.fields.get(PASSKEY_CREDENTIAL_ID_FIELD),
        ) {
            let held = index.entries.iter().any(|entry| {
                entry.kind == ItemKind::Passkey
                    && entry.fields.get(PASSKEY_RP_ID_FIELD) == Some(rp)
                    && entry.fields.get(PASSKEY_CREDENTIAL_ID_FIELD) == Some(id)
            });
            return Ok(if held { Verdict::Present } else { Verdict::New });
        }
    }
    let key = (item.kind, fold(item.username.as_deref().unwrap_or("")));
    let mut other = false;
    for &at in index.by_account.get(&key).into_iter().flatten() {
        let Some(entry) = index.entries.get(at) else {
            continue;
        };
        if !same_place(entry, item) {
            continue;
        }
        let every_origin = item.origins.iter().all(|o| entry.origins.contains(o));
        if every_origin && holds_fields(entry, item) && same_secrets(vault, entry, item)? {
            return Ok(Verdict::Present);
        }
        other = true;
    }
    Ok(if other {
        Verdict::OtherPassword
    } else {
        Verdict::New
    })
}

fn resolve_collection(collections: &[Collection], requested: Option<&str>) -> Result<String> {
    match requested.map(str::trim).filter(|id| !id.is_empty()) {
        Some(id) => collections
            .iter()
            .find(|c| c.id == id && c.name != AGENT_COLLECTION)
            .map(|c| c.id.clone())
            .ok_or(Error::Invalid {
                what: "collection",
                reason: "the target collection does not exist",
            }),
        None => collections
            .iter()
            .find(|c| c.name != AGENT_COLLECTION)
            .map(|c| c.id.clone())
            .ok_or(Error::Invalid {
                what: "collection",
                reason: "the vault has no collection to import into",
            }),
    }
}

const MAX_TITLE_BYTES: usize = 300;
const MAX_COLLECTION_BYTES: usize = 120;
const MAX_TAGS: usize = 64;
const MAX_SECTIONS: usize = 32;
const MAX_CUSTOM_FIELDS: usize = 128;
const MAX_LABEL: usize = 120;

/// Case-insensitive collection name index matching [`Vault::add_collection`]'s normalization rule
/// (`trim().to_lowercase()`), preferring exact-case matches when synchronized collections share
/// names and explicitly refusing ambiguous matches.
#[derive(Default)]
struct CollectionIndex {
    by_folded: HashMap<String, Vec<(String, String)>>,
}

impl CollectionIndex {
    fn from_collections(collections: &[Collection]) -> Self {
        let mut index = Self::default();
        for collection in collections {
            if collection.name != AGENT_COLLECTION {
                index.insert(collection.name.clone(), collection.id.clone());
            }
        }
        index
    }

    fn insert(&mut self, name: String, id: String) {
        let trimmed = name.trim().to_string();
        let folded = trimmed.to_lowercase();
        self.by_folded
            .entry(folded)
            .or_default()
            .push((trimmed, id));
    }

    fn lookup(&self, raw_name: &str) -> Result<Option<String>> {
        let trimmed = raw_name.trim();
        let folded = trimmed.to_lowercase();
        let Some(matches) = self.by_folded.get(&folded) else {
            return Ok(None);
        };
        if matches.is_empty() {
            return Ok(None);
        }
        let mut exact = matches
            .iter()
            .filter(|(name, _)| name == trimmed)
            .map(|(_, id)| id.as_str());
        if let Some(first_exact) = exact.next() {
            if exact.next().is_some() {
                return Err(Error::Invalid {
                    what: "collection",
                    reason: "more than one collection matches this folder name",
                });
            }
            return Ok(Some(first_exact.to_string()));
        }
        if matches.len() == 1 {
            if let Some((_, id)) = matches.first() {
                return Ok(Some(id.clone()));
            }
        }
        Err(Error::Invalid {
            what: "collection",
            reason: "more than one collection matches this folder name",
        })
    }
}

/// The folder path an item is placed by a collection, when folders are collections.
fn collection_folder(item: &ImportedItem, options: &CommitOptions) -> Option<String> {
    if options.folders != FolderMode::Collections {
        return None;
    }
    let agent_folded = AGENT_COLLECTION.to_lowercase();
    item.folder
        .as_deref()
        .map(str::trim)
        .filter(|f| !f.is_empty() && f.to_lowercase() != agent_folded)
        .map(str::to_string)
}

fn meta_for(item: &ImportedItem, options: &CommitOptions) -> ItemMeta {
    let mut meta = item.meta.clone();
    let mut tags = Vec::new();
    let folder = item
        .folder
        .as_deref()
        .map(str::trim)
        .filter(|f| !f.is_empty());
    match (options.folders, folder) {
        (FolderMode::Tags, Some(path)) => tags.push(path.to_string()),
        (FolderMode::Folder, Some(path)) if meta.folder.is_none() => {
            meta.folder = Some(path.to_string());
        }
        _ => {}
    }
    if let Some(tag) = options
        .tag
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        tags.push(tag.to_string());
    }
    for tag in tags {
        if !meta.tags.contains(&tag) {
            meta.tags.push(tag);
        }
    }
    meta
}

fn validate_label(text: &str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > MAX_LABEL || text.chars().any(char::is_control) {
        return Err(Error::Vault(rightkit_password_vault::Error::Invalid {
            what: "item details",
            reason: "a label must be 1 to 120 printable characters",
        }));
    }
    Ok(text.to_string())
}

/// Mirrors `Vault::save`'s `ItemMeta::normalized` and `ItemMeta::check_placement` so preview and
/// commit validate placement identically before indexing or creating collections.
fn validate_meta(mut meta: ItemMeta, fields: &BTreeMap<String, String>) -> Result<ItemMeta> {
    let bad = |reason: &'static str| {
        Error::Vault(rightkit_password_vault::Error::Invalid {
            what: "item details",
            reason,
        })
    };
    let mut tags: Vec<String> = Vec::with_capacity(meta.tags.len());
    for tag in &meta.tags {
        let tag = validate_label(tag)?;
        if !tags.iter().any(|t| t.to_lowercase() == tag.to_lowercase()) {
            tags.push(tag);
        }
    }
    if tags.len() > MAX_TAGS || meta.sections.len() > MAX_SECTIONS {
        return Err(bad("too many tags or sections"));
    }
    meta.tags = tags;
    meta.folder = match meta.folder.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(folder) => Some(validate_label(folder)?),
    };
    let mut ids: Vec<&str> = Vec::new();
    for field in meta.sections.iter().flat_map(|s| &s.fields) {
        let sound = (1..=40).contains(&field.id.len())
            && field
                .id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
        if !sound || ids.contains(&field.id.as_str()) {
            return Err(bad("a custom field needs a unique, plain id"));
        }
        validate_label(&field.label)?;
        if matches!(field.kind, FieldKind::Secret | FieldKind::Otp) && !field.sensitive {
            return Err(bad("a secret or one-time-code field is always sensitive"));
        }
        if field.sensitive && fields.contains_key(&field.value_key()) {
            return Err(bad("a sensitive field's value belongs with the secrets"));
        }
        ids.push(&field.id);
    }
    if ids.len() > MAX_CUSTOM_FIELDS {
        return Err(bad("too many custom fields"));
    }
    Ok(meta)
}

enum TargetCollection {
    Existing(String),
    Create(String),
}

struct PreparedPlacement {
    collection: TargetCollection,
    meta: ItemMeta,
}

/// Validates title, origins, collection placement, and item metadata before either [`plan`] counts
/// or indexes the item or [`save_one`] creates a collection.
fn prepare_placement(
    item: &ImportedItem,
    collections: &CollectionIndex,
    default_id: &str,
    options: &CommitOptions,
) -> Result<PreparedPlacement> {
    let title = item.title.trim();
    if title.is_empty() || title.len() > MAX_TITLE_BYTES {
        return Err(Error::Vault(rightkit_password_vault::Error::Invalid {
            what: "title",
            reason: "must be 1 to 300 characters",
        }));
    }
    for origin in &item.origins {
        Origin::parse(origin)?;
    }
    let collection = match collection_folder(item, options) {
        Some(name) => {
            if name.is_empty() || name.len() > MAX_COLLECTION_BYTES {
                return Err(Error::Vault(rightkit_password_vault::Error::Invalid {
                    what: "collection name",
                    reason: "must be 1 to 120 characters",
                }));
            }
            match collections.lookup(&name)? {
                Some(id) => TargetCollection::Existing(id),
                None => TargetCollection::Create(name),
            }
        }
        None => TargetCollection::Existing(default_id.to_string()),
    };
    let meta = validate_meta(meta_for(item, options), &item.fields)?;
    Ok(PreparedPlacement { collection, meta })
}

/// Works out what [`commit`] would do with `batch` in `vault`, without writing. Batch items that would be saved count
/// towards the later duplicate checks, as they would after a commit.
pub fn plan(vault: &Vault, batch: &ImportBatch, options: &CommitOptions) -> Result<Plan> {
    Ok(plan_detailed(vault, batch, options)?.plan)
}

/// The items an import is compared with. What the reserved agent collection holds is not the owner's copy: it neither
/// stands in for an imported item nor is told of in a plan.
fn comparable(vault: &Vault) -> Result<Vec<ItemSummary>> {
    let reserved: Vec<String> = vault
        .collection_names()?
        .into_iter()
        .filter(|(_, name)| name == AGENT_COLLECTION)
        .map(|(id, _)| id)
        .collect();
    let mut items = vault.list()?;
    items.retain(|item| !reserved.contains(&item.collection));
    Ok(items)
}

/// Like [`plan`], and also returns items that fail placement or metadata validation so callers can
/// report them alongside the exact counts that [`commit`] will produce.
pub fn plan_detailed(
    vault: &Vault,
    batch: &ImportBatch,
    options: &CommitOptions,
) -> Result<DetailedPlan> {
    let collections = vault.collections()?;
    let default_id = resolve_collection(&collections, options.collection.as_deref())?;
    let mut known = CollectionIndex::from_collections(&collections);
    let mut index = Index::default();
    for summary in comparable(vault)? {
        index.push(Entry::stored(&summary));
    }
    let mut detailed = DetailedPlan {
        plan: Plan {
            collection: default_id.clone(),
            ..Plan::default()
        },
        failed: Vec::new(),
        present_rows: Vec::new(),
        other_rows: Vec::new(),
    };
    for item in &batch.items {
        let outcome = verdict(vault, &index, item)?;
        match outcome {
            Verdict::Present => {
                detailed.plan.already_present += 1;
                detailed.present_rows.push(item.source.clone());
                continue;
            }
            Verdict::OtherPassword => {
                detailed.plan.other_password += 1;
                detailed.other_rows.push(item.source.clone());
                if options.duplicates == DuplicateMode::Skip {
                    continue;
                }
            }
            Verdict::New => {}
        }
        let prepared = match prepare_placement(item, &known, &default_id, options) {
            Ok(prepared) => prepared,
            Err(error) => {
                detailed.failed.push(Failure {
                    source: item.source.clone(),
                    reason: error.to_string(),
                });
                continue;
            }
        };
        detailed.plan.to_save += 1;
        if let TargetCollection::Create(name) = prepared.collection {
            let pending_id = format!("pending:{}", detailed.plan.new_collections.len());
            known.insert(name.clone(), pending_id);
            detailed.plan.new_collections.push(name);
        }
        index.push(Entry::planned(item));
    }
    Ok(detailed)
}

/// Saves `batch` into `vault` as `plan` describes. Each item is saved or reported on its own, and the vault file is
/// written once at the end: an error means that nothing was saved. Running the same batch again saves only what is
/// missing.
pub fn commit(
    vault: &mut Vault,
    batch: ImportBatch,
    options: &CommitOptions,
    now: u64,
) -> Result<CommitOutcome> {
    vault.in_one_write(|vault| commit_items(vault, batch, options, now))
}

fn commit_items(
    vault: &mut Vault,
    batch: ImportBatch,
    options: &CommitOptions,
    now: u64,
) -> Result<CommitOutcome> {
    let ImportBatch { items, report } = batch;
    let collections = vault.collections()?;
    let default_id = resolve_collection(&collections, options.collection.as_deref())?;
    let mut ids = CollectionIndex::from_collections(&collections);
    let mut index = Index::default();
    for summary in comparable(vault)? {
        index.push(Entry::stored(&summary));
    }
    let mut outcome = CommitOutcome {
        saved: 0,
        skipped_present: 0,
        failed: Vec::new(),
        report,
    };
    for item in items {
        match verdict(vault, &index, &item)? {
            Verdict::Present => outcome.skipped_present += 1,
            Verdict::OtherPassword if options.duplicates == DuplicateMode::Skip => {
                outcome.failed.push(Failure {
                    source: item.source.clone(),
                    reason: OTHER_PASSWORD.to_string(),
                });
            }
            Verdict::New | Verdict::OtherPassword => {
                let source = item.source.clone();
                match save_one(vault, &mut ids, &default_id, options, item, now) {
                    Ok(summary) => {
                        index.push(Entry::stored(&summary));
                        outcome.saved += 1;
                    }
                    Err(error @ Error::Vault(rightkit_password_vault::Error::Locked)) => {
                        return Err(error);
                    }
                    Err(error) => outcome.failed.push(Failure {
                        source,
                        reason: error.to_string(),
                    }),
                }
            }
        }
    }
    Ok(outcome)
}

fn save_one(
    vault: &mut Vault,
    ids: &mut CollectionIndex,
    default_id: &str,
    options: &CommitOptions,
    item: ImportedItem,
    now: u64,
) -> Result<ItemSummary> {
    let prepared = prepare_placement(&item, ids, default_id, options)?;
    let collection = match prepared.collection {
        TargetCollection::Existing(id) => id,
        TargetCollection::Create(name) => {
            let created = vault.add_collection(&name)?;
            ids.insert(created.name.clone(), created.id.clone());
            created.id
        }
    };
    let ImportedItem {
        kind,
        title,
        username,
        origins,
        fields,
        mut secrets,
        attachments,
        ..
    } = item;
    if let Some(dir) = &options.attachments_dir {
        if !attachments.is_empty() {
            seal_imported_attachments(dir, &attachments, &mut secrets)?;
        }
    }
    let draft = ItemDraft {
        id: None,
        collection,
        kind,
        title,
        username,
        origins,
        fields,
        secrets,
        meta: Some(prepared.meta),
        keep_history: true,
    };
    Ok(vault.save(draft, now)?)
}

fn seal_imported_attachments(
    dir: &Path,
    attachments: &[crate::model::ImportedAttachment],
    secrets: &mut BTreeMap<String, rightkit_password_vault::SecretString>,
) -> Result<()> {
    if attachments.len() > MAX_ATTACHMENTS {
        return Err(Error::Invalid {
            what: "attachments",
            reason: "item has more attachments than the vault allows",
        });
    }
    std::fs::create_dir_all(dir).map_err(|e| Error::Io(e.kind().to_string()))?;
    for att in attachments {
        let mut sealed = Vec::new();
        let meta = Attachment::seal(&att.name, Cursor::new(att.bytes.as_slice()), &mut sealed)?;
        let path = dir.join(meta.id());
        std::fs::write(&path, &sealed).map_err(|e| Error::Io(e.kind().to_string()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        secrets.insert(meta.field(), meta.to_secret()?);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{import, Limits, SourceFormat};
    use rightkit_password_vault::KdfParams;

    const HEADER: &str = "name,url,username,password,note,cardholdername,cardnumber,cvc,expirydate,zipcode,folder,full_name,phone_number,email,address1,address2,city,country,state";

    fn row(name: &str, url: &str, user: &str, password: &str, folder: &str) -> String {
        format!("{name},{url},{user},{password},,,,,,,{folder},,,,,,,,")
    }

    fn batch(rows: &[String]) -> Result<ImportBatch> {
        let text = format!("{HEADER}\n{}\n", rows.join("\n"));
        import(
            SourceFormat::NordPassCsv,
            text.as_bytes(),
            &Limits::default(),
        )
    }

    fn one(name: &str, url: &str, user: &str, password: &str, folder: &str) -> Result<ImportBatch> {
        batch(&[row(name, url, user, password, folder)])
    }

    fn vault() -> Result<(Vault, String)> {
        let vault = Vault::create_in_memory(
            "correct horse battery staple",
            "Personal",
            KdfParams::minimum(),
        )?;
        let collection = vault.collections()?.remove(0).id;
        Ok((vault, collection))
    }

    #[test]
    fn a_rerun_after_an_interruption_saves_only_what_is_missing() -> Result<()> {
        let (mut vault, _) = vault()?;
        let rows = || {
            batch(&[
                row(
                    "Acme",
                    "https://acme.example",
                    "alice",
                    "pw-one-7",
                    "Work/Mail",
                ),
                row("Beta", "https://beta.example", "bob", "pw-two-8", ""),
            ])
        };
        let planned = plan(&vault, &rows()?, &CommitOptions::default())?;
        assert_eq!((planned.to_save, planned.already_present), (2, 0));

        let first = commit(&mut vault, rows()?, &CommitOptions::default(), 100)?;
        assert_eq!(
            (first.saved, first.skipped_present, first.failed.len()),
            (2, 0, 0)
        );
        let again = commit(&mut vault, rows()?, &CommitOptions::default(), 200)?;
        assert_eq!((again.saved, again.skipped_present), (0, 2));
        assert_eq!(vault.list()?.len(), 2);
        Ok(())
    }

    #[test]
    fn the_same_account_with_another_password_is_reported_or_kept_beside() -> Result<()> {
        let (mut vault, _) = vault()?;
        commit(
            &mut vault,
            one("Acme", "https://acme.example", "alice", "pw-one-7", "")?,
            &CommitOptions::default(),
            100,
        )?;
        let other = || one("Acme", "https://acme.example", "alice", "pw-three-9", "");

        let planned = plan(&vault, &other()?, &CommitOptions::default())?;
        assert_eq!((planned.to_save, planned.other_password), (0, 1));
        let skipped = commit(&mut vault, other()?, &CommitOptions::default(), 200)?;
        assert_eq!((skipped.saved, skipped.failed.len()), (0, 1));

        let keep = CommitOptions {
            duplicates: DuplicateMode::KeepBoth,
            ..CommitOptions::default()
        };
        let kept = commit(&mut vault, other()?, &keep, 300)?;
        assert_eq!(kept.saved, 1);
        assert_eq!(vault.list()?.len(), 2);
        Ok(())
    }

    #[test]
    fn two_addresses_with_one_title_are_not_taken_for_the_same_item() -> Result<()> {
        let (mut vault, _) = vault()?;
        let address = |city: &str| -> Result<ImportBatch> {
            let mut batch = one("Address", "", "", "pw-unused-1", "")?;
            for item in &mut batch.items {
                item.kind = ItemKind::Identity;
                item.origins.clear();
                item.secrets.clear();
                item.fields = BTreeMap::from([("city".to_string(), city.to_string())]);
            }
            Ok(batch)
        };
        let options = CommitOptions {
            duplicates: DuplicateMode::KeepBoth,
            ..CommitOptions::default()
        };
        assert_eq!(
            commit(&mut vault, address("Pune")?, &options, 100)?.saved,
            1
        );
        let second = commit(&mut vault, address("Goa")?, &options, 101)?;
        assert_eq!((second.saved, second.skipped_present), (1, 0));
        let again = commit(&mut vault, address("Goa")?, &options, 102)?;
        assert_eq!((again.saved, again.skipped_present), (0, 1));
        let refused = commit(
            &mut vault,
            address("Delhi")?,
            &CommitOptions::default(),
            103,
        )?;
        assert_eq!(refused.failed.len(), 1);
        Ok(())
    }

    #[test]
    fn folders_become_tags_or_the_folder_and_the_tag_is_added() -> Result<()> {
        let (mut vault, _) = vault()?;
        let tagged = CommitOptions {
            tag: Some("nordpass".to_string()),
            ..CommitOptions::default()
        };
        commit(
            &mut vault,
            one(
                "Acme",
                "https://acme.example",
                "alice",
                "pw-one-7",
                "Work/Mail",
            )?,
            &tagged,
            100,
        )?;
        let folder = CommitOptions {
            folders: FolderMode::Folder,
            ..CommitOptions::default()
        };
        commit(
            &mut vault,
            one(
                "Beta",
                "https://beta.example",
                "bob",
                "pw-two-8",
                "Personal",
            )?,
            &folder,
            200,
        )?;

        let items = vault.list()?;
        let acme = items.iter().find(|i| i.title == "Acme");
        assert_eq!(
            acme.map(|i| i.meta.tags.clone()),
            Some(vec!["Work/Mail".to_string(), "nordpass".to_string()])
        );
        let beta = items.iter().find(|i| i.title == "Beta");
        assert_eq!(
            beta.and_then(|i| i.meta.folder.clone()),
            Some("Personal".to_string())
        );
        Ok(())
    }

    #[test]
    fn folders_become_collections_when_asked() -> Result<()> {
        let (mut vault, _) = vault()?;
        let by_collection = CommitOptions {
            folders: FolderMode::Collections,
            ..CommitOptions::default()
        };
        let input = one(
            "Gamma",
            "https://gamma.example",
            "carl",
            "pw-four-4",
            "Travel",
        )?;
        let planned = plan(&vault, &input, &by_collection)?;
        assert_eq!(planned.new_collections, vec!["Travel".to_string()]);

        let outcome = commit(&mut vault, input, &by_collection, 100)?;
        assert_eq!(outcome.saved, 1);
        let travel = vault
            .collections()?
            .into_iter()
            .find(|c| c.name == "Travel");
        let gamma = vault.list()?.into_iter().find(|i| i.title == "Gamma");
        assert!(travel.is_some());
        assert_eq!(gamma.map(|i| i.collection), travel.map(|c| c.id));
        Ok(())
    }

    #[test]
    fn an_unknown_collection_or_a_locked_vault_is_refused_and_writes_nothing() -> Result<()> {
        let (mut vault, _) = vault()?;
        let unknown = CommitOptions {
            collection: Some("no-such-collection".to_string()),
            ..CommitOptions::default()
        };
        let input = || one("Acme", "https://acme.example", "alice", "pw-one-7", "");
        assert!(plan(&vault, &input()?, &unknown).is_err());
        assert!(commit(&mut vault, input()?, &unknown, 100).is_err());
        assert_eq!(vault.list()?.len(), 0);

        vault.lock();
        assert!(plan(&vault, &input()?, &CommitOptions::default()).is_err());
        assert!(commit(&mut vault, input()?, &CommitOptions::default(), 100).is_err());
        Ok(())
    }

    #[test]
    fn an_item_the_vault_refuses_is_reported_and_the_rest_still_saves() -> Result<()> {
        let (mut vault, _) = vault()?;
        let long_folder = "x".repeat(121);
        let make_input = || {
            batch(&[
                row(
                    "Acme",
                    "https://acme.example",
                    "alice",
                    "pw-one-7",
                    &long_folder,
                ),
                // A later valid duplicate of the invalid row must NOT be masked by the rejected row.
                row("Acme", "https://acme.example", "alice", "pw-one-7", ""),
                row("Beta", "https://beta.example", "bob", "pw-two-8", ""),
            ])
        };
        let planned = plan(&vault, &make_input()?, &CommitOptions::default())?;
        let detailed = plan_detailed(&vault, &make_input()?, &CommitOptions::default())?;
        assert_eq!(detailed.plan, planned);
        assert_eq!(planned.to_save, 2);
        assert_eq!(planned.already_present, 0);
        assert_eq!(detailed.failed.len(), 1);
        assert_eq!(
            detailed.failed.first().map(|f| f.source.title.clone()),
            Some("Acme".to_string())
        );

        let outcome = commit(&mut vault, make_input()?, &CommitOptions::default(), 100)?;
        assert_eq!(outcome.saved, planned.to_save);
        assert_eq!(outcome.skipped_present, planned.already_present);
        assert_eq!(outcome.failed.len(), detailed.failed.len());
        assert_eq!(
            outcome.failed.first().map(|f| f.source.title.clone()),
            Some("Acme".to_string())
        );
        Ok(())
    }

    #[test]
    fn folder_matching_is_case_insensitive_and_reports_ambiguous_collections() -> Result<()> {
        let (mut vault, _) = vault()?;
        let work = vault.add_collection("Work")?;
        let by_collection = CommitOptions {
            folders: FolderMode::Collections,
            ..CommitOptions::default()
        };

        // Existing `Work` matches folder `work`, and `Alpha` + `alpha` in one batch share one new collection.
        let make_input = || {
            batch(&[
                row("One", "https://one.example", "alice", "pw-one-7", "work"),
                row("Two", "https://two.example", "bob", "pw-two-8", "Alpha"),
                row(
                    "Three",
                    "https://three.example",
                    "carl",
                    "pw-three-9",
                    "alpha",
                ),
            ])
        };
        let planned = plan(&vault, &make_input()?, &by_collection)?;
        assert_eq!(planned.to_save, 3);
        assert_eq!(planned.new_collections, vec!["Alpha".to_string()]);

        let outcome = commit(&mut vault, make_input()?, &by_collection, 100)?;
        assert_eq!((outcome.saved, outcome.failed.len()), (3, 0));
        let alpha = vault
            .collections()?
            .into_iter()
            .find(|c| c.name == "Alpha")
            .map(|c| c.id);
        assert!(alpha.is_some());
        let items = vault.list()?;
        let col_of = |title: &str| {
            items
                .iter()
                .find(|i| i.title == title)
                .map(|i| i.collection.clone())
        };
        assert_eq!(col_of("One"), Some(work.id.clone()));
        assert_eq!(col_of("Two"), alpha);
        assert_eq!(col_of("Three"), alpha);

        // Synchronized collections with differing case: exact match wins, non-exact is ambiguous.
        let _adopted = vault.adopt_collection("col_sync_work", "WORK", 1, &[7u8; 32])?;
        let exact_input = || one("Four", "https://four.example", "dana", "pw-four-4", "Work");
        assert_eq!(plan(&vault, &exact_input()?, &by_collection)?.to_save, 1);
        let exact_out = commit(&mut vault, exact_input()?, &by_collection, 200)?;
        assert_eq!((exact_out.saved, exact_out.failed.len()), (1, 0));
        assert_eq!(
            vault
                .list()?
                .into_iter()
                .find(|i| i.title == "Four")
                .map(|i| i.collection),
            Some(work.id)
        );

        let ambiguous_input = || one("Five", "https://five.example", "erin", "pw-five-5", "wOrK");
        let amb_plan = plan_detailed(&vault, &ambiguous_input()?, &by_collection)?;
        assert_eq!(amb_plan.plan.to_save, 0);
        assert_eq!(amb_plan.failed.len(), 1);
        let amb_out = commit(&mut vault, ambiguous_input()?, &by_collection, 300)?;
        assert_eq!((amb_out.saved, amb_out.failed.len()), (0, 1));
        Ok(())
    }

    #[test]
    fn valid_folder_with_invalid_tag_creates_zero_collections() -> Result<()> {
        let (mut vault, _) = vault()?;
        let before = vault.collections()?.len();
        let options = CommitOptions {
            folders: FolderMode::Collections,
            tag: Some("t".repeat(121)),
            ..CommitOptions::default()
        };
        let make_input = || {
            one(
                "Gamma",
                "https://gamma.example",
                "carl",
                "pw-four-4",
                "NewProjects",
            )
        };
        let detailed = plan_detailed(&vault, &make_input()?, &options)?;
        assert_eq!(detailed.plan.to_save, 0);
        assert!(detailed.plan.new_collections.is_empty());
        assert_eq!(detailed.failed.len(), 1);

        let outcome = commit(&mut vault, make_input()?, &options, 100)?;
        assert_eq!((outcome.saved, outcome.failed.len()), (0, 1));
        assert_eq!(vault.collections()?.len(), before);
        assert!(!vault.collections()?.iter().any(|c| c.name == "NewProjects"));
        Ok(())
    }
}
