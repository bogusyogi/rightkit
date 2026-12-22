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

use rightkit_password_vault::{
    Collection, ItemDraft, ItemKind, ItemMeta, ItemSummary, Vault, AGENT_COLLECTION,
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

fn collection_ids(collections: &[Collection]) -> HashMap<String, String> {
    collections
        .iter()
        .filter(|c| c.name != AGENT_COLLECTION)
        .map(|c| (c.name.clone(), c.id.clone()))
        .collect()
}

/// The folder path an item is placed by a collection, when folders are collections.
fn collection_folder(item: &ImportedItem, options: &CommitOptions) -> Option<String> {
    if options.folders != FolderMode::Collections {
        return None;
    }
    item.folder
        .as_deref()
        .map(str::trim)
        .filter(|f| !f.is_empty() && *f != AGENT_COLLECTION)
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

/// Works out what [`commit`] would do with `batch` in `vault`, without writing. Batch items that would be saved count
/// towards the later duplicate checks, as they would after a commit.
pub fn plan(vault: &Vault, batch: &ImportBatch, options: &CommitOptions) -> Result<Plan> {
    let collections = vault.collections()?;
    let default_id = resolve_collection(&collections, options.collection.as_deref())?;
    let known = collection_ids(&collections);
    let mut index = Index::default();
    for summary in vault.list()? {
        index.push(Entry::stored(&summary));
    }
    let mut plan = Plan {
        collection: default_id,
        ..Plan::default()
    };
    for item in &batch.items {
        let outcome = verdict(vault, &index, item)?;
        match outcome {
            Verdict::Present => {
                plan.already_present += 1;
                continue;
            }
            Verdict::OtherPassword => {
                plan.other_password += 1;
                if options.duplicates == DuplicateMode::Skip {
                    continue;
                }
            }
            Verdict::New => {}
        }
        plan.to_save += 1;
        if let Some(name) = collection_folder(item, options) {
            if !known.contains_key(&name) && !plan.new_collections.contains(&name) {
                plan.new_collections.push(name);
            }
        }
        index.push(Entry::planned(item));
    }
    Ok(plan)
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
    let mut ids = collection_ids(&collections);
    let mut index = Index::default();
    for summary in vault.list()? {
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
    ids: &mut HashMap<String, String>,
    default_id: &str,
    options: &CommitOptions,
    item: ImportedItem,
    now: u64,
) -> Result<ItemSummary> {
    let collection = match collection_folder(&item, options) {
        Some(name) => match ids.get(&name) {
            Some(id) => id.clone(),
            None => {
                let created = vault.add_collection(&name)?;
                ids.insert(created.name.clone(), created.id.clone());
                created.id
            }
        },
        None => default_id.to_string(),
    };
    let meta = meta_for(&item, options);
    let ImportedItem {
        kind,
        title,
        username,
        origins,
        fields,
        secrets,
        ..
    } = item;
    let draft = ItemDraft {
        id: None,
        collection,
        kind,
        title,
        username,
        origins,
        fields,
        secrets,
        meta: Some(meta),
        keep_history: true,
    };
    Ok(vault.save(draft, now)?)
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
        let (vault, _kit) = Vault::create_in_memory(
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
        let input = batch(&[
            row(
                "Acme",
                "https://acme.example",
                "alice",
                "pw-one-7",
                &long_folder,
            ),
            row("Beta", "https://beta.example", "bob", "pw-two-8", ""),
        ])?;
        let outcome = commit(&mut vault, input, &CommitOptions::default(), 100)?;
        assert_eq!(outcome.saved, 1);
        assert_eq!(outcome.failed.len(), 1);
        assert_eq!(
            outcome.failed.first().map(|f| f.source.title.clone()),
            Some("Acme".to_string())
        );
        Ok(())
    }
}
