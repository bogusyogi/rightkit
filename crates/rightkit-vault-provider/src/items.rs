//! Every item of the open vault, for a host's own vault screens: browse, read, save, trash, import, strength and check-up.
//! One request is a JSON object whose `op` names the operation; the answer is JSON in a buffer that zeroes itself. Only
//! `reveal` answers a secret value. Items of the reserved agent collection are never listed, read or changed.
//!
//! The web vault (`rightkit-vault-wasm`) has the same screens. Its limits and rules are mirrored here.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use base64ct::{Base64, Encoding};
use rightkit_password_vault::revealable::{has_totp_seed, is_revealable};
use rightkit_password_vault::{
    check_master_password, form, ItemDraft, ItemKind, ItemMeta, ItemSummary, SecretString,
    TrashedItem, Vault, TRASH_RETENTION_SECS,
};
use rightkit_vault_health::{analyze, assess, HealthInput, WeakReason};
use rightkit_vault_import::commit::{commit, plan_detailed, CommitOptions, FolderMode};
use rightkit_vault_import::{import, ImportBatch, Limits, SourceFormat};
use serde::de::{DeserializeOwned, IgnoredAny};
use serde::{Deserialize, Deserializer, Serialize};
use zeroize::Zeroizing;

use crate::error::Failure;
use crate::filelock;
use crate::layout::Layout;
use crate::reply::{json_len, secret_json};
use crate::session::Session;
use crate::store;

/// The largest export file an import reads.
const MAX_IMPORT_BYTES: usize = 32 * 1024 * 1024;
/// The largest request: an import's file as base64, with room for escaped slashes.
pub const MAX_REQUEST_BYTES: usize = MAX_IMPORT_BYTES / 2 * 3 + 4096;
const MAX_DRAFT_BYTES: usize = 4 * 1024 * 1024;
const MAX_ENVELOPE_BYTES: usize = 1024 * 1024;
/// An id, or an id and a field name.
const MAX_ACTION_BYTES: usize = 1024;
const MAX_PASSWORD_BYTES: usize = 4096;
const MAX_ID_BYTES: usize = 128;
const MAX_FIELD_BYTES: usize = 128;
const MAX_TITLE_CHARS: usize = 512;
const MAX_SECRET_CHARS: usize = 64 * 1024;
const MAX_SECRETS: usize = 64;
const MAX_QUERY_CHARS: usize = 256;
const MAX_SEARCH_HITS: usize = 200;
const DAY_SECS: u64 = 24 * 60 * 60;

/// The tabs, in the order a screen shows them.
const KINDS: [ItemKind; 9] = [
    ItemKind::Login,
    ItemKind::Passkey,
    ItemKind::Card,
    ItemKind::Identity,
    ItemKind::Note,
    ItemKind::ApiCredential,
    ItemKind::SshKey,
    ItemKind::Password,
    ItemKind::Record,
];

type Answer = Result<Zeroizing<Vec<u8>>, Failure>;

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Op {
    Browse,
    Item,
    Reveal,
    Forms,
    Form,
    Save,
    Trash,
    Restore,
    Delete,
    EmptyTrash,
    PurgeDue,
    TrashList,
    ImportPreview,
    Import,
    Strength,
    CheckUp,
}

impl Op {
    fn writes(self) -> bool {
        matches!(
            self,
            Op::Save
                | Op::Trash
                | Op::Restore
                | Op::Delete
                | Op::EmptyTrash
                | Op::PurgeDue
                | Op::Import
        )
    }

    fn max_bytes(self) -> usize {
        match self {
            Op::ImportPreview | Op::Import => MAX_REQUEST_BYTES,
            Op::Save => MAX_DRAFT_BYTES,
            Op::Strength => 6 * MAX_PASSWORD_BYTES + 8 * 4 * MAX_TITLE_CHARS + 256,
            Op::Browse => MAX_QUERY_CHARS * 4 + MAX_ID_BYTES + 256,
            _ => MAX_ACTION_BYTES,
        }
    }
}

// The request is read twice, `op` first: serde's own tagged enum would copy every value, secrets included, into buffers
// nothing zeroes.
#[derive(Deserialize)]
struct Head {
    op: Op,
}

fn unreadable() -> Failure {
    Failure::malformed("items request")
}

fn read_op(request_json: &str) -> Result<Op, Failure> {
    if request_json.len() > MAX_REQUEST_BYTES {
        return Err(Failure::malformed("the request is too large"));
    }
    let head: Head = serde_json::from_str(request_json).map_err(|_| unreadable())?;
    if request_json.len() > head.op.max_bytes() {
        return Err(Failure::malformed("the request is too large"));
    }
    Ok(head.op)
}

fn args<T: DeserializeOwned>(request_json: &str) -> Result<T, Failure> {
    serde_json::from_str(request_json).map_err(|_| unreadable())
}

/// A secret text of a request, zeroed when dropped.
struct Secret(Zeroizing<String>);

impl<'de> Deserialize<'de> for Secret {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Secret, D::Error> {
        String::deserialize(deserializer).map(|text| Secret(Zeroizing::new(text)))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoArgs {
    #[serde(rename = "op")]
    _op: IgnoredAny,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ById {
    #[serde(rename = "op")]
    _op: IgnoredAny,
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BrowseArgs {
    #[serde(rename = "op")]
    _op: IgnoredAny,
    #[serde(default)]
    text: String,
    kind: Option<ItemKind>,
    folder: Option<String>,
    #[serde(default)]
    offset: usize,
    limit: Option<usize>,
    #[serde(default)]
    trashed: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RevealArgs {
    #[serde(rename = "op")]
    _op: IgnoredAny,
    id: String,
    field: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveArgs {
    #[serde(rename = "op")]
    _op: IgnoredAny,
    draft: Draft,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    id: Option<String>,
    collection: Option<String>,
    kind: ItemKind,
    /// The record type of a new item (`form::forms`); without one, its kind's own. An item keeps its type.
    template: Option<String>,
    title: String,
    username: Option<String>,
    #[serde(default)]
    origins: Vec<String>,
    #[serde(default)]
    fields: BTreeMap<String, String>,
    /// On an edit a stored secret that is not named here stays; an empty one removes it.
    #[serde(default)]
    secrets: BTreeMap<String, Secret>,
    /// Absent keeps what the item has.
    favorite: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviewArgs {
    #[serde(rename = "op")]
    _op: IgnoredAny,
    source: String,
    content_b64: Secret,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportArgs {
    #[serde(rename = "op")]
    _op: IgnoredAny,
    source: String,
    content_b64: Secret,
    folder: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StrengthArgs {
    #[serde(rename = "op")]
    _op: IgnoredAny,
    password: Secret,
    #[serde(default)]
    about: Vec<String>,
}

#[derive(Serialize)]
struct IdReply<'a> {
    id: &'a str,
}

/// Opens the vault at `path` and runs one request. A request that writes holds the write lock from before the file is
/// read, as `ops::save_login` does.
pub fn call(path: &Path, layout: &Layout, root_key: &[u8], request_json: &str, now: u64) -> Answer {
    layout.validate()?;
    let op = read_op(request_json)?;
    let _write = if op.writes() {
        Some(filelock::hold(path)?)
    } else {
        None
    };
    let mut session = Session::open(path, layout, root_key)?;
    run(&mut session, request_json, now)
}

/// Runs one request on a session that is already open. A read-only copy is never written. A host that writes while
/// another process may write the same file uses [`call`], which takes the write lock first.
pub fn run(session: &mut Session, request_json: &str, now: u64) -> Answer {
    let op = read_op(request_json)?;
    if op.writes() && !session.holds_claim() {
        return Err(Failure::unsupported("a read-only copy is never written"));
    }
    if !session.vault.is_unlocked() {
        return Err(Failure::new("locked", "the vault is locked"));
    }
    let layout = &session.layout;
    let vault = &mut session.vault;
    match op {
        Op::Browse => browse(vault, args(request_json)?),
        Op::Item => item(vault, layout, &args::<ById>(request_json)?.id),
        Op::Reveal => reveal(vault, layout, &args(request_json)?),
        Op::Forms => {
            args::<NoArgs>(request_json)?;
            secret_json(&form::forms())
        }
        Op::Form => {
            let asked: ById = args(request_json)?;
            secret_json(&form::form_of_item(&visible(vault, &asked.id)?))
        }
        Op::Save => save(vault, layout, args::<SaveArgs>(request_json)?.draft, now),
        Op::Trash => {
            let ById { id, .. } = args(request_json)?;
            visible(vault, &id)?;
            vault.trash(&id, now)?;
            secret_json(&IdReply { id: &id })
        }
        Op::Restore => {
            let ById { id, .. } = args(request_json)?;
            require_trashed(vault, &id)?;
            vault.untrash(&id, now)?;
            secret_json(&IdReply { id: &id })
        }
        Op::Delete => {
            let ById { id, .. } = args(request_json)?;
            require_trashed(vault, &id)?;
            vault.delete_at(&id, now)?;
            secret_json(&IdReply { id: &id })
        }
        Op::EmptyTrash => {
            args::<NoArgs>(request_json)?;
            empty_trash(vault, now, false)
        }
        Op::PurgeDue => {
            args::<NoArgs>(request_json)?;
            empty_trash(vault, now, true)
        }
        Op::TrashList => {
            args::<NoArgs>(request_json)?;
            trash_list(vault, now)
        }
        Op::ImportPreview => import_preview(vault, &args(request_json)?),
        Op::Import => import_file(vault, args(request_json)?, now),
        Op::Strength => strength(&args(request_json)?),
        Op::CheckUp => {
            args::<NoArgs>(request_json)?;
            check_up(vault, layout, now)
        }
    }
}

fn check_id(id: &str) -> Result<(), Failure> {
    let formed = !id.is_empty()
        && id.len() <= MAX_ID_BYTES
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'));
    if formed {
        Ok(())
    } else {
        Err(Failure::malformed("item id"))
    }
}

fn check_field(name: &str) -> Result<(), Failure> {
    if name.is_empty() || name.len() > MAX_FIELD_BYTES || name.chars().any(char::is_control) {
        Err(Failure::malformed("field name"))
    } else {
        Ok(())
    }
}

/// One live item outside the agent collection. A trashed item is not found.
fn visible(vault: &Vault, id: &str) -> Result<ItemSummary, Failure> {
    check_id(id)?;
    store::visible_item(vault, id, "no such item")
}

fn visible_trash(vault: &Vault) -> Result<Vec<TrashedItem>, Failure> {
    let hidden = store::agent_collections(vault)?;
    Ok(vault
        .trashed()?
        .into_iter()
        .filter(|t| !hidden.contains(&t.summary.collection))
        .collect())
}

fn require_trashed(vault: &Vault, id: &str) -> Result<(), Failure> {
    check_id(id)?;
    if visible_trash(vault)?.iter().any(|t| t.summary.id == id) {
        Ok(())
    } else {
        Err(Failure::new("not_found", "no such item in the trash"))
    }
}

fn folders(vault: &Vault) -> Result<Vec<(String, String)>, Failure> {
    let hidden = store::agent_collections(vault)?;
    Ok(vault
        .collection_names()?
        .into_iter()
        .filter(|(id, _)| !hidden.contains(id))
        .collect())
}

fn require_folder(vault: &Vault, folder: &str) -> Result<(), Failure> {
    check_id(folder)?;
    if folders(vault)?.iter().any(|(id, _)| id == folder) {
        Ok(())
    } else {
        Err(Failure::new("not_found", "no such folder"))
    }
}

// ---- reading ---------------------------------------------------------------------------------------------------------

#[derive(Serialize)]
struct Tab {
    kind: Option<ItemKind>,
    count: usize,
}

#[derive(Serialize)]
struct Folder {
    id: String,
    name: String,
    count: usize,
}

#[derive(Serialize)]
struct Row {
    id: String,
    kind: ItemKind,
    title: String,
    username: Option<String>,
    origin: Option<String>,
    collection: String,
    updated_at: u64,
    favorite: bool,
}

#[derive(Serialize)]
struct Page {
    total: usize,
    trashed: usize,
    tabs: Vec<Tab>,
    folders: Vec<Folder>,
    rows: Vec<Row>,
    more: usize,
}

fn matches_text(item: &ItemSummary, terms: &[&str]) -> bool {
    if terms.is_empty() {
        return true;
    }
    let haystack = [
        item.title.as_str(),
        item.username.as_deref().unwrap_or(""),
        &item.origins.join("\n"),
    ]
    .join("\n")
    .to_lowercase();
    terms.iter().all(|t| haystack.contains(t))
}

/// As the web's `browse`. `trashed` lists what is in the trash instead of what is not.
fn browse(vault: &Vault, query: BrowseArgs) -> Answer {
    if query.text.chars().count() > MAX_QUERY_CHARS {
        return Err(Failure::malformed("the search is too long"));
    }
    let lowered = query.text.to_lowercase();
    let terms: Vec<&str> = lowered.split_whitespace().collect();
    let live = store::visible_items(vault)?;
    let total = live.len();
    let trash = visible_trash(vault)?;
    let trashed = trash.len();
    let all = if query.trashed {
        trash.into_iter().map(|t| t.summary).collect()
    } else {
        live
    };
    let folders = folders(vault)?
        .into_iter()
        .map(|(id, name)| Folder {
            count: all.iter().filter(|i| i.collection == id).count(),
            id,
            name,
        })
        .collect();
    let found: Vec<ItemSummary> = all
        .into_iter()
        .filter(|i| query.folder.as_ref().is_none_or(|f| *f == i.collection))
        .filter(|i| matches_text(i, &terms))
        .collect();
    let mut tabs = vec![Tab {
        kind: None,
        count: found.len(),
    }];
    tabs.extend(KINDS.into_iter().filter_map(|kind| {
        let count = found.iter().filter(|i| i.kind == kind).count();
        (count > 0 || query.kind == Some(kind)).then_some(Tab {
            kind: Some(kind),
            count,
        })
    }));
    let mut shown: Vec<ItemSummary> = found
        .into_iter()
        .filter(|i| query.kind.is_none_or(|k| k == i.kind))
        .collect();
    shown.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.id.cmp(&b.id))
    });
    let limit = query.limit.unwrap_or(MAX_SEARCH_HITS).min(MAX_SEARCH_HITS);
    let more = shown
        .len()
        .saturating_sub(query.offset)
        .saturating_sub(limit);
    let rows = shown
        .into_iter()
        .skip(query.offset)
        .take(limit)
        .map(|i| Row {
            origin: i.origins.first().cloned(),
            id: i.id,
            kind: i.kind,
            title: i.title,
            username: i.username,
            collection: i.collection,
            updated_at: i.updated_at,
            favorite: i.meta.favorite,
        })
        .collect();
    secret_json(&Page {
        total,
        trashed,
        tabs,
        folders,
        rows,
        more,
    })
}

/// A value the vault or this host writes under a name the vault package does not know.
fn layout_own(layout: &Layout, name: &str) -> bool {
    name == layout.passkey_record_field || name == layout.app_bindings_field
}

/// The stored names no editor shows.
fn kept_names(item: &ItemSummary, layout: &Layout) -> BTreeSet<String> {
    let mut kept: BTreeSet<String> = form::kept_out_of_form(item)
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    kept.extend(
        item.fields
            .keys()
            .chain(item.secret_fields.iter())
            .filter(|name| layout_own(layout, name))
            .cloned(),
    );
    kept
}

#[derive(Serialize)]
struct PlainField<'a> {
    name: &'a str,
    /// The owner's own label; `None` for a template field, which the screen words.
    label: Option<&'a str>,
    value: &'a str,
}

#[derive(Serialize)]
struct SecretField<'a> {
    name: &'a str,
    label: Option<&'a str>,
    revealable: bool,
}

#[derive(Serialize)]
struct ItemReply<'a> {
    id: &'a str,
    /// The record type, for the words; empty for a type this build does not know.
    template: &'a str,
    title: &'a str,
    kind: ItemKind,
    username: Option<&'a str>,
    origins: &'a [String],
    folder: &'a str,
    updated_at: u64,
    editable: bool,
    fields: Vec<PlainField<'a>>,
    secrets: Vec<SecretField<'a>>,
    favorite: bool,
}

fn item(vault: &Vault, layout: &Layout, id: &str) -> Answer {
    let item = visible(vault, id)?;
    let form = form::form_of_item(&item);
    let kept = kept_names(&item, layout);
    let mut fields = Vec::new();
    let mut secrets = Vec::new();
    for field in &form.fields {
        let label = field.label.as_deref();
        if layout_own(layout, &field.name) {
            continue;
        }
        if field.secret {
            if item.secret_fields.contains(&field.name) {
                secrets.push(SecretField {
                    name: &field.name,
                    label,
                    revealable: is_revealable(&field.name),
                });
            }
        } else if let Some(value) = item.fields.get(&field.name) {
            fields.push(PlainField {
                name: &field.name,
                label,
                value,
            });
        }
    }
    // What is neither in the form nor kept out of it: an identity's address parts.
    for (name, value) in &item.fields {
        if !kept.contains(name) && !form.fields.iter().any(|f| f.name == *name) {
            fields.push(PlainField {
                name,
                label: None,
                value,
            });
        }
    }
    secret_json(&ItemReply {
        id: &item.id,
        template: &form.template,
        title: &item.title,
        kind: item.kind,
        username: item.username.as_deref(),
        origins: &item.origins,
        folder: &item.collection,
        updated_at: item.updated_at,
        editable: form.editable,
        fields,
        secrets,
        favorite: item.meta.favorite,
    })
}

#[derive(Serialize)]
struct RevealReply<'a> {
    value: &'a str,
}

fn reveal(vault: &Vault, layout: &Layout, asked: &RevealArgs) -> Answer {
    check_field(&asked.field)?;
    if !is_revealable(&asked.field) || asked.field == layout.passkey_record_field {
        return Err(Failure::unsupported(
            "that secret is used by the vault and is never shown",
        ));
    }
    // No secret of a passkey is shown: one imported before records keeps its key under a name of its own.
    if visible(vault, &asked.id)?.kind == ItemKind::Passkey {
        return Err(Failure::unsupported("a passkey's key is never shown"));
    }
    let secret = vault.reveal(&asked.id, &asked.field)?;
    secret_json(&RevealReply {
        value: secret.expose(),
    })
}

// ---- writing ---------------------------------------------------------------------------------------------------------

fn save(vault: &mut Vault, layout: &Layout, draft: Draft, now: u64) -> Answer {
    let Draft {
        id,
        collection,
        kind,
        template,
        title,
        mut username,
        mut origins,
        mut fields,
        secrets: asked,
        favorite,
    } = draft;
    if asked.len() > MAX_SECRETS {
        return Err(Failure::malformed("too many secret fields"));
    }
    let mut secrets: BTreeMap<String, SecretString> = asked
        .into_iter()
        .map(|(name, mut value)| (name, SecretString::new(std::mem::take(&mut *value.0))))
        .collect();
    let old = match &id {
        Some(id) => Some(visible(vault, id)?),
        None => None,
    };
    let mut meta = match template {
        Some(_) if old.is_some() => {
            return Err(Failure::malformed("an item keeps its type"));
        }
        Some(template) => {
            if !form::forms()
                .iter()
                .any(|f| f.template == template && f.kind == kind)
            {
                return Err(Failure::malformed("no such record type"));
            }
            Some(ItemMeta {
                template: Some(template),
                ..ItemMeta::default()
            })
        }
        None => None,
    };
    if let Some(favorite) = favorite {
        if favorite != old.as_ref().is_some_and(|o| o.meta.favorite) {
            let mut changed = meta
                .take()
                .or_else(|| old.as_ref().map(|o| o.meta.clone()))
                .unwrap_or_default();
            changed.favorite = favorite;
            meta = Some(changed);
        }
    }
    match &old {
        Some(old) => {
            if old.kind != kind {
                return Err(Failure::malformed("an item keeps its kind"));
            }
            let form = form::form_of_item(old);
            let kept = if form.editable {
                kept_names(old, layout)
            } else {
                // Only its ceremony writes this item: it is renamed and filed, nothing else.
                secrets.clear();
                fields.clear();
                username.clone_from(&old.username);
                origins.clone_from(&old.origins);
                old.fields
                    .keys()
                    .chain(old.secret_fields.iter())
                    .cloned()
                    .collect()
            };
            secrets.retain(|name, _| !layout_own(layout, name) || old.secret_fields.contains(name));
            for name in &old.secret_fields {
                if kept.contains(name) || !secrets.contains_key(name) {
                    secrets.insert(name.clone(), vault.reveal(&old.id, name)?);
                }
            }
            secrets.retain(|name, value| kept.contains(name) || !value.expose().is_empty());
            for (name, value) in &old.fields {
                let shown = form.fields.iter().any(|f| f.name == *name);
                // An address part the draft does not name stays; an empty one removes it.
                if kept.contains(name) || (!shown && !fields.contains_key(name)) {
                    fields.insert(name.clone(), value.clone());
                }
            }
            fields.retain(|name, value| {
                kept.contains(name) || !value.is_empty() || !name.starts_with("address")
            });
        }
        None => {
            if !form::form_of(kind, &ItemMeta::default()).editable {
                return Err(Failure::unsupported(
                    "this kind of item is made only by its own ceremony",
                ));
            }
            secrets.retain(|name, value| {
                name != &layout.passkey_record_field && !value.expose().is_empty()
            });
        }
    }
    let collection = match collection.or_else(|| old.map(|o| o.collection)) {
        Some(folder) => {
            require_folder(vault, &folder)?;
            folder
        }
        None => store::target_collection(vault)?,
    };
    let draft = ItemDraft {
        id,
        collection,
        kind,
        title,
        username,
        origins,
        fields,
        secrets,
        meta,
        keep_history: true,
    };
    check_draft(&draft)?;
    let saved = vault.save(draft, now)?;
    secret_json(&IdReply { id: &saved.id })
}

/// The sealed body's shape, borrowed, to measure it without copying a secret.
#[derive(Serialize)]
struct BodyProbe<'a> {
    kind: ItemKind,
    title: &'a str,
    username: Option<&'a str>,
    origins: &'a [String],
    fields: &'a BTreeMap<String, String>,
    secrets: BTreeMap<&'a str, &'a str>,
}

/// The web's bounds on a draft, and that its sealed envelope fits what storage and sync accept.
fn check_draft(draft: &ItemDraft) -> Result<(), Failure> {
    if draft.title.chars().count() > MAX_TITLE_CHARS {
        return Err(Failure::malformed("the title is too long"));
    }
    if draft.origins.len() > 32 || draft.origins.iter().any(|o| o.len() > 2048) {
        return Err(Failure::malformed("too many or too long origins"));
    }
    if draft.fields.len() > 64 {
        return Err(Failure::malformed("too many fields"));
    }
    for (name, value) in &draft.fields {
        check_field(name)?;
        if value.len() > 8192 {
            return Err(Failure::malformed("a field is too long"));
        }
    }
    if draft.secrets.len() > MAX_SECRETS {
        return Err(Failure::malformed("too many secret fields"));
    }
    for (name, value) in &draft.secrets {
        check_field(name)?;
        let value = value.expose();
        if value.len() > MAX_SECRET_CHARS * 4 || value.chars().count() > MAX_SECRET_CHARS {
            return Err(Failure::malformed("a secret is too long"));
        }
    }
    let size = json_len(&BodyProbe {
        kind: draft.kind,
        title: &draft.title,
        username: draft.username.as_deref(),
        origins: &draft.origins,
        fields: &draft.fields,
        secrets: draft
            .secrets
            .iter()
            .map(|(name, value)| (name.as_str(), value.expose()))
            .collect(),
    })?;
    if size.saturating_mul(2).saturating_add(8192) > MAX_ENVELOPE_BYTES {
        return Err(Failure::malformed("the item is too large to store"));
    }
    Ok(())
}

#[derive(Serialize)]
struct Emptied {
    items: Vec<String>,
    /// Items left because two devices changed them at once.
    kept: usize,
}

// Not `Vault::empty_trash`: that one would delete the agent collection's trash too.
/// `overdue`: only what has been there for the time the trash keeps things. A host asks for that after a sync that
/// finished, so that a restore on another device is known here.
fn empty_trash(vault: &mut Vault, now: u64, overdue: bool) -> Answer {
    let due: Vec<String> = visible_trash(vault)?
        .into_iter()
        .filter(|t| !overdue || t.trashed_at.saturating_add(TRASH_RETENTION_SECS) <= now)
        .map(|t| t.summary.id)
        .collect();
    let asked = due.len();
    let items = vault.in_one_write(|vault| {
        let mut gone = Vec::new();
        for id in due {
            if vault.head_ids(&id)?.len() == 1 {
                vault.delete_at(&id, now)?;
                gone.push(id);
            }
        }
        Ok::<_, Failure>(gone)
    })?;
    secret_json(&Emptied {
        kept: asked.saturating_sub(items.len()),
        items,
    })
}

#[derive(Serialize)]
struct TrashRow {
    id: String,
    kind: ItemKind,
    title: String,
    username: Option<String>,
    origin: Option<String>,
    trashed_at: u64,
    /// Whole days until it is deleted for good, rounded up.
    days_left: u64,
}

#[derive(Serialize)]
struct TrashReply {
    retention_days: u64,
    rows: Vec<TrashRow>,
}

fn trash_list(vault: &Vault, now: u64) -> Answer {
    let rows = visible_trash(vault)?
        .into_iter()
        .map(|t| TrashRow {
            days_left: t
                .trashed_at
                .saturating_add(TRASH_RETENTION_SECS)
                .saturating_sub(now)
                .div_ceil(DAY_SECS),
            id: t.summary.id,
            kind: t.summary.kind,
            title: t.summary.title,
            username: t.summary.username,
            origin: t.summary.origins.into_iter().next(),
            trashed_at: t.trashed_at,
        })
        .collect();
    secret_json(&TrashReply {
        retention_days: TRASH_RETENTION_SECS / DAY_SECS,
        rows,
    })
}

// ---- import ----------------------------------------------------------------------------------------------------------

fn read_export(source: &str, content_b64: &Secret) -> Result<ImportBatch, Failure> {
    let too_large = || Failure::malformed("the export file is too large");
    let text = content_b64.0.as_bytes();
    if text.len() > MAX_IMPORT_BYTES.div_ceil(3) * 4 {
        return Err(too_large());
    }
    let mut bytes = Zeroizing::new(vec![0u8; text.len() / 4 * 3 + 3]);
    let length = Base64::decode(text, &mut bytes)
        .map_err(|_| Failure::malformed("the export file is not base64"))?
        .len();
    bytes.truncate(length);
    if bytes.len() > MAX_IMPORT_BYTES {
        return Err(too_large());
    }
    let format = SourceFormat::from_alias(source)
        .ok_or_else(|| Failure::unsupported("this kind of export is not read"))?;
    import(format, &bytes, &Limits::default())
        .map_err(|_| Failure::malformed("that file is not the export the chosen app makes"))
}

/// A source folder stays the item's folder; no collection (and so no new key) is made for it.
fn import_options(folder: Option<String>) -> CommitOptions {
    CommitOptions {
        collection: folder,
        folders: FolderMode::Folder,
        ..CommitOptions::default()
    }
}

#[derive(Serialize)]
struct KindCount {
    kind: ItemKind,
    count: usize,
}

#[derive(Serialize)]
struct Preview {
    counts: Vec<KindCount>,
    already_present: usize,
    /// Accounts the vault holds with other content; an import leaves them out.
    other_content: usize,
    unreadable: usize,
    /// Rows read that the vault would refuse.
    failed: usize,
    /// What the file holds that was left out. No secret values.
    notes: Vec<String>,
}

fn import_preview(vault: &Vault, asked: &PreviewArgs) -> Answer {
    let batch = read_export(&asked.source, &asked.content_b64)?;
    let planned = plan_detailed(vault, &batch, &import_options(None))
        .map_err(|_| Failure::new("vault_error", "the export could not be checked"))?;
    let counts = KINDS
        .into_iter()
        .filter_map(|kind| {
            let count = batch.items.iter().filter(|i| i.kind == kind).count();
            (count > 0).then_some(KindCount { kind, count })
        })
        .collect();
    secret_json(&Preview {
        counts,
        already_present: planned.plan.already_present,
        other_content: planned.plan.other_password,
        unreadable: batch.report.rejected.len(),
        failed: planned.failed.len(),
        notes: batch.report.notes.clone(),
    })
}

#[derive(Serialize)]
struct FailedRow {
    row: String,
    reason: &'static str,
}

#[derive(Serialize)]
struct Imported {
    saved: usize,
    skipped: usize,
    failed: Vec<FailedRow>,
    rejected: usize,
    notes: Vec<String>,
}

fn import_file(vault: &mut Vault, asked: ImportArgs, now: u64) -> Answer {
    if let Some(folder) = &asked.folder {
        require_folder(vault, folder)?;
    }
    let batch = read_export(&asked.source, &asked.content_b64)?;
    let rejected = batch.report.rejected.len();
    let outcome = commit(vault, batch, &import_options(asked.folder), now)
        .map_err(|_| Failure::new("vault_error", "nothing was imported"))?;
    secret_json(&Imported {
        saved: outcome.saved,
        skipped: outcome.skipped_present,
        // The title and the importer's own message are left out: only the row and a fixed reason go back.
        failed: outcome
            .failed
            .into_iter()
            .map(|f| FailedRow {
                reason: if f.reason.starts_with("the vault already holds this account") {
                    "the vault already holds this account with other content"
                } else {
                    "the vault refused this row"
                },
                row: f.source.record,
            })
            .collect(),
        rejected,
        notes: outcome.report.notes,
    })
}

// ---- strength and check-up -------------------------------------------------------------------------------------------

/// How strong a password is, as a screen draws it. Holds nothing of the password.
#[derive(Serialize)]
pub struct Strength {
    score: u8,
    weak: bool,
    reasons: Vec<WeakReason>,
    master: bool,
}

fn strength(asked: &StrengthArgs) -> Answer {
    secret_json(&password_strength(&asked.password.0, &asked.about)?)
}

/// The `strength` op's own check and scoring. It reads no vault, so a host may ask before one exists.
pub fn password_strength(password: &str, about: &[String]) -> Result<Strength, Failure> {
    if password.len() > MAX_PASSWORD_BYTES
        || about.len() > 8
        || about.iter().any(|a| a.chars().count() > MAX_TITLE_CHARS)
    {
        return Err(Failure::malformed("the password is too long"));
    }
    let found = assess(password, about);
    Ok(Strength {
        score: found.score,
        weak: found.score < 2,
        reasons: found.reasons,
        master: check_master_password(password).is_ok(),
    })
}

#[derive(Serialize)]
struct Health {
    id: String,
    weak: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    reasons: Vec<WeakReason>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reused_group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    changed_at: Option<u64>,
}

#[derive(Serialize)]
struct CheckUp {
    items: Vec<Health>,
    weak: usize,
    reused: usize,
    old: usize,
}

fn check_up(vault: &Vault, layout: &Layout, now: u64) -> Answer {
    let mut inputs = Vec::new();
    let mut changed = Vec::new();
    for item in store::visible_items(vault)? {
        if !item.secret_fields.contains(&layout.login_password_field) {
            continue;
        }
        let secret = vault.reveal(&item.id, &layout.login_password_field)?;
        changed.push((item.updated_at > 0).then_some(item.updated_at));
        inputs.push(HealthInput {
            password: Zeroizing::new(secret.expose().to_string()),
            age_secs: (item.updated_at > 0).then(|| now.saturating_sub(item.updated_at)),
            has_totp: has_totp_seed(&item.secret_fields),
            item_id: item.id,
            origins: item.origins,
            username: item.username,
        });
    }
    let report = analyze(&inputs);
    let items = report
        .items
        .into_iter()
        .zip(changed)
        .map(|(health, changed_at)| Health {
            id: health.item_id,
            weak: health.weak,
            reasons: health.weak_reasons,
            reused_group: health.reused_group,
            changed_at,
        })
        .collect();
    secret_json(&CheckUp {
        items,
        weak: report.summary.weak,
        reused: report.summary.reused_items,
        old: report.summary.old,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::synthetic;
    use rightkit_password_vault::{KdfParams, AGENT_COLLECTION};
    use serde_json::{json, Value};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const NOW: u64 = 1_700_000_000;

    struct Fixture {
        dir: tempfile::TempDir,
        key: Vec<u8>,
    }

    // Made up at run time, so no secret literal sits in the source.
    fn made_up(tag: &str) -> String {
        ["synthetic", "lantern", "orbit", tag].join("-")
    }

    impl Fixture {
        fn new() -> Result<Fixture, Box<dyn std::error::Error>> {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("v.rkpv");
            let vault = Vault::create(&path, &made_up("master"), "Personal", KdfParams::minimum())?;
            let key = vault.export_root_key()?.expose().to_vec();
            Ok(Fixture { dir, key })
        }

        fn path(&self) -> std::path::PathBuf {
            self.dir.path().join("v.rkpv")
        }

        fn text(&self, request: &Value) -> Result<String, Failure> {
            let out = call(
                &self.path(),
                &synthetic(),
                &self.key,
                &request.to_string(),
                NOW,
            )?;
            String::from_utf8(out.to_vec()).map_err(|_| Failure::internal("utf8"))
        }

        fn ask(&self, request: Value) -> Result<Value, Box<dyn std::error::Error>> {
            Ok(serde_json::from_str(&self.text(&request)?)?)
        }

        fn login(&self, title: &str) -> Result<String, Box<dyn std::error::Error>> {
            let saved = self.ask(json!({"op": "save", "draft": {
                "kind": "login", "title": title, "username": "pat@example.com",
                "origins": ["https://example.com"],
                "fields": {"app_bindings": "made up", "recovery_used": "1"},
                "secrets": {"password": made_up("pw")}}}))?;
            Ok(at(&saved, "/id").as_str().ok_or("no id")?.to_string())
        }

        fn code(&self, request: Value) -> Option<&'static str> {
            self.text(&request).err().map(|f| f.code)
        }
    }

    fn at<'v>(value: &'v Value, pointer: &str) -> &'v Value {
        static NONE: Value = Value::Null;
        value.pointer(pointer).unwrap_or(&NONE)
    }

    #[test]
    fn an_item_is_saved_read_and_edited_and_keeps_what_the_edit_does_not_name() -> TestResult {
        let f = Fixture::new()?;
        let id = f.login("Example")?;
        for request in [
            json!({"op": "browse"}),
            json!({"op": "item", "id": id}),
            json!({"op": "form", "id": id}),
            json!({"op": "forms"}),
            json!({"op": "check_up"}),
        ] {
            assert!(!f.text(&request)?.contains(&made_up("pw")), "{request}");
        }
        let item = f.ask(json!({"op": "item", "id": id}))?;
        assert_eq!(*at(&item, "/secrets/0/name"), "password");
        assert!(!item.to_string().contains("app_bindings"));
        assert_eq!(*at(&f.ask(json!({"op": "browse"}))?, "/total"), 1);

        f.ask(
            json!({"op": "save", "draft": {"id": id, "kind": "login", "title": "Example 2",
            "fields": {"recovery_used": ""}}}),
        )?;
        let shown = f.ask(json!({"op": "reveal", "id": id, "field": "password"}))?;
        assert_eq!(*at(&shown, "/value"), made_up("pw"));
        let session = Session::open(&f.path(), &synthetic(), &f.key)?;
        let stored = session.vault.get(&id)?;
        assert_eq!(stored.title, "Example 2");
        assert_eq!(
            stored.fields.get("app_bindings").map(String::as_str),
            Some("made up")
        );
        assert_eq!(
            stored.fields.get("recovery_used").map(String::as_str),
            Some("1")
        );
        assert!(!session.vault.versions(&id)?.is_empty());
        Ok(())
    }

    #[test]
    fn delete_is_only_from_the_trash() -> TestResult {
        let f = Fixture::new()?;
        let id = f.login("Example")?;
        assert_eq!(f.code(json!({"op": "delete", "id": id})), Some("not_found"));
        f.ask(json!({"op": "trash", "id": id}))?;
        let listed = f.text(&json!({"op": "trash_list"}))?;
        assert!(listed.contains("\"days_left\":30") && !listed.contains(&made_up("pw")));
        f.ask(json!({"op": "restore", "id": id}))?;
        f.ask(json!({"op": "trash", "id": id}))?;
        f.ask(json!({"op": "delete", "id": id}))?;
        let other = f.login("Other")?;
        f.ask(json!({"op": "trash", "id": other}))?;
        let emptied = f.ask(json!({"op": "empty_trash"}))?;
        assert_eq!(*at(&emptied, "/items"), json!([other]));
        assert_eq!(*at(&f.ask(json!({"op": "browse"}))?, "/trashed"), 0);
        Ok(())
    }

    #[test]
    fn the_agent_collection_is_never_seen_or_changed() -> TestResult {
        let f = Fixture::new()?;
        let draft = |title: &str, folder: &str| ItemDraft {
            id: None,
            collection: folder.to_string(),
            kind: ItemKind::Login,
            title: title.to_string(),
            username: Some("agent@example.com".to_string()),
            origins: vec!["https://agent.example.com".to_string()],
            fields: BTreeMap::new(),
            secrets: BTreeMap::from([(
                "password".to_string(),
                SecretString::new("password1".to_string()),
            )]),
            meta: None,
            keep_history: true,
        };
        let (hidden, id, gone) = {
            let mut session = Session::open(&f.path(), &synthetic(), &f.key)?;
            let hidden = session.vault.add_collection(AGENT_COLLECTION)?.id;
            let id = session.vault.save(draft("agent only", &hidden), NOW)?.id;
            let gone = session.vault.save(draft("agent gone", &hidden), NOW)?.id;
            session.vault.trash(&gone, NOW)?;
            (hidden, id, gone)
        };
        for request in [
            json!({"op": "browse"}),
            json!({"op": "trash_list"}),
            json!({"op": "check_up"}),
        ] {
            let answer = f.text(&request)?;
            for told in ["agent only", "agent gone", AGENT_COLLECTION, &id, &gone] {
                assert!(!answer.contains(told), "{request}: {told}");
            }
        }
        let refused =
            |request: Value| assert_eq!(f.code(request.clone()), Some("not_found"), "{request}");
        for op in ["item", "form", "trash"] {
            refused(json!({"op": op, "id": id}));
        }
        refused(json!({"op": "reveal", "id": id, "field": "password"}));
        for op in ["restore", "delete"] {
            refused(json!({"op": op, "id": gone}));
        }
        refused(
            json!({"op": "save", "draft": {"kind": "login", "title": "x", "collection": hidden}}),
        );
        f.ask(json!({"op": "empty_trash"}))?;
        // The same account, imported by the owner, is a new item of the owner's.
        let csv = "name,url,username,password,note,cardholdername,cardnumber,cvc,expirydate,zipcode,folder,full_name,phone_number,email,address1,address2,city,country,state\nAgent,https://agent.example.com,agent@example.com,password1,,,,,,,,,,,,,,,\n";
        let content = Base64::encode_string(csv.as_bytes());
        let request = |op: &str| json!({"op": op, "source": "nordpass", "content_b64": content});
        let preview = f.ask(request("import_preview"))?;
        assert_eq!(*at(&preview, "/already_present"), 0);
        assert_eq!(*at(&preview, "/other_content"), 0);
        assert_eq!(*at(&f.ask(request("import"))?, "/saved"), 1);
        let session = Session::open(&f.path(), &synthetic(), &f.key)?;
        assert_eq!(session.vault.get(&id)?.title, "agent only");
        assert!(session
            .vault
            .trashed()?
            .iter()
            .any(|t| t.summary.id == gone));
        Ok(())
    }

    #[test]
    fn a_passkeys_key_is_neither_offered_nor_shown() -> TestResult {
        let f = Fixture::new()?;
        let id = {
            let mut session = Session::open(&f.path(), &synthetic(), &f.key)?;
            let folder = store::target_collection(&session.vault)?;
            let imported = ItemDraft {
                id: None,
                collection: folder,
                kind: ItemKind::Passkey,
                title: "Example".to_string(),
                username: None,
                origins: Vec::new(),
                fields: BTreeMap::from([("rp_id".to_string(), "example.com".to_string())]),
                secrets: BTreeMap::from([(
                    "private_key".to_string(),
                    SecretString::new(made_up("key")),
                )]),
                meta: None,
                keep_history: true,
            };
            session.vault.save(imported, NOW)?.id
        };
        let item = f.ask(json!({"op": "item", "id": id}))?;
        assert_eq!(*at(&item, "/secrets"), json!([]));
        let reveal = json!({"op": "reveal", "id": id, "field": "private_key"});
        assert_eq!(f.code(reveal), Some("unsupported"));
        Ok(())
    }

    #[test]
    fn only_what_is_overdue_in_the_trash_is_purged() -> TestResult {
        let f = Fixture::new()?;
        let id = f.login("Example")?;
        f.ask(json!({"op": "trash", "id": id}))?;
        assert_eq!(
            *at(&f.ask(json!({"op": "purge_due"}))?, "/items"),
            json!([])
        );
        let later = call(
            &f.path(),
            &synthetic(),
            &f.key,
            &json!({"op": "purge_due"}).to_string(),
            NOW + TRASH_RETENTION_SECS,
        )?;
        assert!(String::from_utf8(later.to_vec())?.contains(&id));
        assert_eq!(*at(&f.ask(json!({"op": "browse"}))?, "/trashed"), 0);
        Ok(())
    }

    #[test]
    fn a_preview_writes_nothing_and_an_import_saves_once() -> TestResult {
        let f = Fixture::new()?;
        let csv = format!(
            "name,url,username,password,note,cardholdername,cardnumber,cvc,expirydate,zipcode,folder,full_name,phone_number,email,address1,address2,city,country,state\nAcme,https://acme.example.com,pat@example.com,{},,,,,,,,,,,,,,,\n",
            made_up("csv")
        );
        let content = Base64::encode_string(csv.as_bytes());
        let request = |op: &str| json!({"op": op, "source": "nordpass", "content_b64": content});
        let before = std::fs::read(f.path())?;
        let preview = f.ask(request("import_preview"))?;
        assert_eq!(*at(&preview, "/counts/0/count"), 1);
        assert_eq!(std::fs::read(f.path())?, before);
        let done = f.text(&request("import"))?;
        assert!(done.contains("\"saved\":1") && !done.contains(&made_up("csv")));
        assert_eq!(*at(&f.ask(request("import"))?, "/skipped"), 1);
        Ok(())
    }

    #[test]
    fn both_import_answers_tell_what_was_left_out() -> TestResult {
        let f = Fixture::new()?;
        let csv = format!(
            "name,url,username,password,note,cardholdername,cardnumber,cvc,expirydate,zipcode,folder,full_name,phone_number,email,address1,address2,city,country,state\nAcme,https://acme.example.com,pat@example.com,{},,,,,,,{},,,,,,,,\nBeta,https://beta.example.com,pat@example.com,{},,,,,,,,,,,,,,,\n",
            made_up("reserved"),
            AGENT_COLLECTION,
            made_up("kept")
        );
        let content = Base64::encode_string(csv.as_bytes());
        for op in ["import_preview", "import"] {
            let answer = f.ask(json!({"op": op, "source": "nordpass", "content_b64": content}))?;
            let notes = at(&answer, "/notes").to_string();
            assert!(notes.contains("agent records") && !notes.contains(&made_up("reserved")));
        }
        Ok(())
    }

    #[test]
    fn a_record_is_made_as_the_type_it_names_and_keeps_it() -> TestResult {
        let f = Fixture::new()?;
        let made = f.ask(json!({"op": "save", "draft": {"kind": "record", "template": "wifi",
            "title": "Home", "fields": {"network": "made up"}, "secrets": {"password": made_up("wifi")}}}))?;
        let id = at(&made, "/id").clone();
        let item = f.ask(json!({"op": "item", "id": id}))?;
        assert_eq!(*at(&item, "/template"), "wifi");
        let retyped = json!({"op": "save", "draft": {"id": id, "kind": "record", "template": "passport", "title": "Home"}});
        assert_eq!(f.code(retyped), Some("malformed"));
        for (kind, template) in [("login", "wifi"), ("record", "no_such_type")] {
            let wrong =
                json!({"op": "save", "draft": {"kind": kind, "template": template, "title": "x"}});
            assert_eq!(f.code(wrong), Some("malformed"), "{template}");
        }
        f.ask(
            json!({"op": "save", "draft": {"id": id, "kind": "record", "title": "Away",
            "fields": {"network": "made up"}}}),
        )?;
        let item = f.ask(json!({"op": "item", "id": id}))?;
        assert_eq!(*at(&item, "/template"), "wifi");
        assert_eq!(*at(&item, "/title"), "Away");
        Ok(())
    }

    #[test]
    fn a_favorite_is_set_by_a_save_shown_and_kept_until_named_again() -> TestResult {
        let f = Fixture::new()?;
        let id = f.login("Example")?;
        assert_eq!(
            *at(&f.ask(json!({"op": "browse"}))?, "/rows/0/favorite"),
            false
        );
        let edit = |favorite: Option<bool>| {
            let mut draft = json!({"id": id, "kind": "login", "title": "Example",
                "username": "pat@example.com"});
            if let (Some(favorite), Some(map)) = (favorite, draft.as_object_mut()) {
                map.insert("favorite".into(), json!(favorite));
            }
            json!({"op": "save", "draft": draft})
        };
        for (named, stored) in [(Some(true), true), (None, true), (Some(false), false)] {
            f.ask(edit(named))?;
            let item = f.ask(json!({"op": "item", "id": id}))?;
            assert_eq!(*at(&item, "/favorite"), stored);
            assert_eq!(
                *at(&f.ask(json!({"op": "browse"}))?, "/rows/0/favorite"),
                stored
            );
        }
        Ok(())
    }

    #[test]
    fn strength_is_scored_and_a_refusal_names_no_value() -> TestResult {
        let f = Fixture::new()?;
        let weak = f.ask(json!({"op": "strength", "password": "password1"}))?;
        assert_eq!(*at(&weak, "/weak"), true);
        let refused = f.text(
            &json!({"op": "save", "draft": {"kind": "login", "title": "x",
            "secrets": {"password": made_up("pw")}}, "other": 1}),
        );
        let failure = refused.err().ok_or("accepted")?;
        assert_eq!(failure.code, "malformed");
        assert!(!format!("{failure:?}").contains(&made_up("pw")));
        assert_eq!(
            f.code(json!({"op": "save", "draft": {"kind": "passkey", "title": "x"}})),
            Some("unsupported")
        );
        Ok(())
    }
}
