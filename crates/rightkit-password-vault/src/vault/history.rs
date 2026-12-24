//! Earlier versions, the trash and edits that never hand a secret back.
//!
//! An item's earlier versions are kept inside its sealed body, newest first, so they travel and are protected exactly like
//! the item. They are bounded by [`MAX_VERSIONS`] and by size: the oldest go first. [`Vault::clear_history`] drops them;
//! until then an overwritten secret is recoverable by whoever can unlock the vault.
//!
//! Trashing marks the sealed body. A trashed item reads as absent everywhere except here, so nothing fills it, lists it or
//! hands it to an agent, and [`Vault::untrash`] brings it back whole. `delete` stays the permanent removal.

use zeroize::Zeroize;

use super::*;
use crate::{hotp, recovery_codes};

/// Most earlier versions an item keeps.
pub const MAX_VERSIONS: usize = 10;
/// How long an item stays in the trash before `purge_trash` may delete it.
pub const TRASH_RETENTION_SECS: u64 = 30 * 24 * 60 * 60;

/// An earlier version of an item, sealed inside the item's own body.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct PastVersion {
    /// The revision id this content had.
    revision: String,
    replaced_at: u64,
    title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    username: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    origins: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    fields: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    secrets: BTreeMap<String, String>,
}

impl Drop for PastVersion {
    fn drop(&mut self) {
        for value in self.secrets.values_mut() {
            value.zeroize();
        }
    }
}

/// The non-secret view of an earlier version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionInfo {
    pub revision: String,
    pub replaced_at: u64,
    pub title: String,
    pub username: Option<String>,
    pub origins: Vec<String>,
    pub fields: BTreeMap<String, String>,
    pub secret_fields: Vec<String>,
}

/// An item in the trash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrashedItem {
    pub summary: ItemSummary,
    pub trashed_at: u64,
}

/// Changes to one item. `None` keeps what is there; a secret that is not named is kept and never leaves the vault.
#[derive(Default)]
pub struct ItemPatch {
    pub collection: Option<String>,
    pub kind: Option<ItemKind>,
    pub title: Option<String>,
    /// `Some("")` clears it.
    pub username: Option<String>,
    pub origins: Option<Vec<String>>,
    pub fields: Option<BTreeMap<String, String>>,
    pub set_secrets: BTreeMap<String, SecretString>,
    pub remove_secrets: Vec<String>,
    pub meta: Option<ItemMeta>,
}

/// Puts `old`'s content at the front of `new`'s history, if anything but the non-secret fields changed.
pub(super) fn remember(new: &mut Body, old: &Body, revision: &str, now: u64) {
    new.history = old.history.clone();
    let changed = new.secrets != old.secrets
        || new.title != old.title
        || new.username != old.username
        || new.origins != old.origins;
    if changed {
        new.history.insert(
            0,
            PastVersion {
                revision: revision.to_string(),
                replaced_at: now,
                title: old.title.clone(),
                username: old.username.clone(),
                origins: old.origins.clone(),
                fields: old.fields.clone(),
                secrets: old.secrets.clone(),
            },
        );
        new.history.truncate(MAX_VERSIONS);
    }
}

pub(super) fn too_large() -> Error {
    Error::Invalid {
        what: "item",
        reason: "is too large to store",
    }
}

/// What a restored version must not take back: a spent one-time code stays spent, and a file added since stays attached.
fn carry_forward(
    fields: &mut BTreeMap<String, String>,
    secrets: &mut BTreeMap<String, String>,
    body: &Body,
) {
    carry_counter(fields, secrets, body);
    carry_used(fields, secrets, body);
    for (name, value) in &body.secrets {
        if name.starts_with(crate::attachment::FIELD_PREFIX) {
            secrets.entry(name.clone()).or_insert_with(|| value.clone());
        }
    }
}

/// The HOTP counter and the used marks belong to the key and the codes they were counted for. When
/// `next` has another seed text or code list than `old`, they are worked out anew from every version
/// there is, unless the caller set them itself.
pub(super) fn renew_marks_of_changed_secrets(next: &mut Body, old: &Body) {
    let set_by_caller = |next: &Body, mark: &str| next.fields.get(mark) != old.fields.get(mark);
    let changed = |next: &Body, secret: &str| next.secrets.get(secret) != old.secrets.get(secret);
    if changed(next, hotp::SEED_FIELD) && !set_by_caller(next, hotp::COUNTER_FIELD) {
        next.fields.remove(hotp::COUNTER_FIELD);
        carry_counter(&mut next.fields, &next.secrets, old);
    }
    if changed(next, recovery_codes::SECRET_FIELD)
        && !set_by_caller(next, recovery_codes::USED_FIELD)
    {
        next.fields.remove(recovery_codes::USED_FIELD);
        carry_used(&mut next.fields, &next.secrets, old);
    }
}

/// `secret` and `mark` of the item and of each earlier version that has both.
fn marked<'a>(
    body: &'a Body,
    secret: &'a str,
    mark: &'a str,
) -> impl Iterator<Item = (&'a str, &'a str)> {
    body.history
        .iter()
        .map(|v| (&v.secrets, &v.fields))
        .chain([(&body.secrets, &body.fields)])
        .filter_map(move |(secrets, fields)| {
            Some((secrets.get(secret)?.as_str(), fields.get(mark)?.as_str()))
        })
}

fn carry_counter(
    fields: &mut BTreeMap<String, String>,
    secrets: &BTreeMap<String, String>,
    body: &Body,
) {
    let Some(seed) = secrets.get(hotp::SEED_FIELD) else {
        return;
    };
    let states = marked(body, hotp::SEED_FIELD, hotp::COUNTER_FIELD);
    if let Some(counter) = hotp::highest_counter(seed, states) {
        fields.insert(hotp::COUNTER_FIELD.into(), counter.to_string());
    }
}

fn carry_used(
    fields: &mut BTreeMap<String, String>,
    secrets: &BTreeMap<String, String>,
    body: &Body,
) {
    let Some(codes) = secrets.get(recovery_codes::SECRET_FIELD) else {
        return;
    };
    let states = marked(
        body,
        recovery_codes::SECRET_FIELD,
        recovery_codes::USED_FIELD,
    );
    let used = recovery_codes::used_among(codes, states);
    if !used.is_empty() {
        fields.insert(recovery_codes::USED_FIELD.into(), used);
    }
}

/// The body's bytes, with the oldest versions dropped until it fits.
pub(super) fn encode_body(body: &mut Body) -> Result<Zeroizing<Vec<u8>>> {
    loop {
        let bytes =
            Zeroizing::new(serde_json::to_vec(body).map_err(|_| Error::Format("item body"))?);
        if bytes.len() <= MAX_SYNCED_BODY_BYTES || body.history.pop().is_none() {
            if bytes.len() > MAX_BODY_BYTES {
                return Err(too_large());
            }
            return Ok(bytes);
        }
    }
}

impl Vault {
    /// Changes one item without giving any of its secrets to the caller. `expected_revision` is the
    /// `ItemSummary::revision` the change was made against; `Conflict` if the item has moved on.
    pub fn edit(
        &mut self,
        id: &str,
        expected_revision: u64,
        patch: ItemPatch,
        now: u64,
    ) -> Result<ItemSummary> {
        let draft = {
            let (item, revision) = self.readable(id)?;
            if revision.n != expected_revision {
                return Err(Error::Conflict);
            }
            let mut body = self.body(item, revision)?;
            let mut secrets: BTreeMap<String, SecretString> = std::mem::take(&mut body.secrets)
                .into_iter()
                .map(|(name, value)| (name, SecretString::new(value)))
                .collect();
            for name in &patch.remove_secrets {
                secrets.remove(name);
            }
            secrets.extend(patch.set_secrets);
            ItemDraft {
                id: Some(id.to_string()),
                collection: patch.collection.unwrap_or_else(|| item.collection.clone()),
                kind: patch.kind.unwrap_or(body.kind),
                title: patch.title.unwrap_or_else(|| body.title.clone()),
                username: patch.username.or_else(|| body.username.clone()),
                origins: patch.origins.unwrap_or_else(|| body.origins.clone()),
                fields: patch.fields.unwrap_or_else(|| body.fields.clone()),
                secrets,
                meta: patch.meta,
                keep_history: true,
            }
        };
        self.save(draft, now)
    }

    /// The item's earlier versions, newest first.
    pub fn versions(&self, id: &str) -> Result<Vec<VersionInfo>> {
        let (item, revision) = self.readable(id)?;
        let body = self.body(item, revision)?;
        Ok(body
            .history
            .iter()
            .map(|v| VersionInfo {
                revision: v.revision.clone(),
                replaced_at: v.replaced_at,
                title: v.title.clone(),
                username: v.username.clone(),
                origins: v.origins.clone(),
                fields: v.fields.clone(),
                secret_fields: v.secrets.keys().cloned().collect(),
            })
            .collect())
    }

    /// One secret of one earlier version.
    pub fn reveal_version(&self, id: &str, revision: &str, field: &str) -> Result<SecretString> {
        let (item, current) = self.readable(id)?;
        let mut body = self.body(item, current)?;
        body.history
            .iter_mut()
            .find(|v| v.revision == revision)
            .ok_or(Error::Unknown("version"))?
            .secrets
            .remove(field)
            .map(SecretString::new)
            .ok_or(Error::Unknown("secret field"))
    }

    /// Writes an earlier version as a new revision. What it replaces becomes a version itself, so this can be undone. Spent
    /// recovery codes and the HOTP counter are not rolled back, and files attached since stay attached.
    pub fn restore_version(&mut self, id: &str, revision: &str, now: u64) -> Result<ItemSummary> {
        let draft = {
            let (item, current) = self.readable(id)?;
            let body = self.body(item, current)?;
            let version = body
                .history
                .iter()
                .find(|v| v.revision == revision)
                .ok_or(Error::Unknown("version"))?;
            let mut fields = version.fields.clone();
            let mut secrets = version.secrets.clone();
            carry_forward(&mut fields, &mut secrets, &body);
            ItemDraft {
                id: Some(id.to_string()),
                collection: item.collection.clone(),
                title: version.title.clone(),
                username: version.username.clone(),
                origins: version.origins.clone(),
                fields,
                secrets: secrets
                    .into_iter()
                    .map(|(name, value)| (name, SecretString::new(value)))
                    .collect(),
                kind: body.kind,
                meta: None,
                keep_history: true,
            }
        };
        self.save(draft, now)
    }

    /// Drops every earlier version of an item. Copies already on other devices go when they take this revision.
    pub fn clear_history(&mut self, id: &str, now: u64) -> Result<ItemSummary> {
        self.readable(id)?;
        self.rewrite(id, now, |body| body.history.clear())?;
        self.get(id)
    }

    /// Moves an item to the trash.
    pub fn trash(&mut self, id: &str, now: u64) -> Result<()> {
        self.readable(id)?;
        self.rewrite(id, now, |body| body.trashed_at = Some(now))
    }

    /// Takes an item out of the trash.
    pub fn untrash(&mut self, id: &str, now: u64) -> Result<ItemSummary> {
        let (item, revision) = self.visible(id)?;
        if self.body(item, revision)?.trashed_at.is_none() {
            return Err(Error::Unknown("trashed item"));
        }
        self.rewrite(id, now, |body| body.trashed_at = None)?;
        self.get(id)
    }

    /// Everything in the trash, most recently trashed first.
    pub fn trashed(&self) -> Result<Vec<TrashedItem>> {
        let mut out = Vec::new();
        for item in &self.file.items {
            let Some(revision) = primary_live(item) else {
                continue;
            };
            let body = self.body(item, revision)?;
            if let Some(trashed_at) = body.trashed_at {
                out.push(TrashedItem {
                    summary: summary_from(item, revision, &body),
                    trashed_at,
                });
            }
        }
        out.sort_by_key(|t| std::cmp::Reverse(t.trashed_at));
        Ok(out)
    }

    /// Permanently deletes what has been in the trash for `TRASH_RETENTION_SECS`. Returns the deleted items' ids; an
    /// item in conflict is left for its owner to resolve.
    pub fn purge_trash(&mut self, now: u64) -> Result<Vec<String>> {
        let due: Vec<String> = self
            .trashed()?
            .into_iter()
            .filter(|t| t.trashed_at.saturating_add(TRASH_RETENTION_SECS) <= now)
            .map(|t| t.summary.id)
            .collect();
        let mut gone = Vec::new();
        for id in due {
            if self.head_ids(&id)?.len() == 1 {
                self.delete_at(&id, now)?;
                gone.push(id);
            }
        }
        Ok(gone)
    }

    /// The ids of the attachments that one item, or every item, refers to: in any head, in the trash or in an earlier
    /// version. An error, not a shorter list, when one of them cannot be read.
    pub fn attachment_ids(&self, item: Option<&str>) -> Result<BTreeSet<String>> {
        let mut out = BTreeSet::new();
        let mut keep = |secrets: &BTreeMap<String, String>| {
            let ids = secrets
                .keys()
                .filter_map(|name| name.strip_prefix(crate::attachment::FIELD_PREFIX));
            out.extend(ids.map(str::to_string));
        };
        for stored in &self.file.items {
            if item.is_some_and(|id| id != stored.id) {
                continue;
            }
            for head in heads_of(stored).into_iter().filter(|r| !r.tombstone) {
                let body = self.body(stored, head)?;
                keep(&body.secrets);
                body.history.iter().for_each(|past| keep(&past.secrets));
            }
        }
        Ok(out)
    }

    /// The attachments every item refers to, as [`Vault::attachment_ids`] finds them: id to the SHA-256 (hex) and length of
    /// the sealed bytes, which is what a store needs to carry them. An error when one of them cannot be read.
    pub fn attachment_seals(&self) -> Result<BTreeMap<String, (String, u64)>> {
        let mut out = BTreeMap::new();
        let mut keep = |secrets: &BTreeMap<String, String>| -> Result<()> {
            for (name, value) in secrets {
                if name.starts_with(crate::attachment::FIELD_PREFIX) {
                    let secret = SecretString::new(value.clone());
                    let found = crate::attachment::Attachment::from_secret(&secret)?;
                    out.insert(
                        found.id().to_string(),
                        (found.sealed_sha256().to_string(), found.sealed_size()),
                    );
                }
            }
            Ok(())
        };
        for stored in &self.file.items {
            for head in heads_of(stored).into_iter().filter(|r| !r.tombstone) {
                let body = self.body(stored, head)?;
                keep(&body.secrets)?;
                for past in &body.history {
                    keep(&past.secrets)?;
                }
            }
        }
        Ok(out)
    }

    /// The item and head that `get`, `list` and every use of the item go through: live and not in the trash.
    pub(super) fn readable(&self, id: &str) -> Result<(&StoredItem, &StoredRevision)> {
        let (item, revision) = self.visible(id)?;
        if self.body(item, revision)?.trashed_at.is_some() {
            return Err(Error::Unknown("item"));
        }
        Ok((item, revision))
    }

    /// Writes a new revision whose body is the current one after `change`, with no new history entry.
    pub(super) fn rewrite(
        &mut self,
        id: &str,
        now: u64,
        change: impl FnOnce(&mut Body),
    ) -> Result<()> {
        let at = self.item_at(id)?;
        let (mut body, parent, n, collection) = {
            let (item, head) = self.visible(id)?;
            if heads_of(item).len() > 1 {
                return Err(conflict_error());
            }
            (
                self.body(item, head)?,
                head.id.clone(),
                head.n.saturating_add(1),
                item.collection.clone(),
            )
        };
        change(&mut body);
        self.push_revision(
            NextRevision {
                existing: Some(at),
                item_id: id,
                collection: &collection,
                parents: vec![parent],
                n,
                now,
            },
            &mut body,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vault() -> Result<(Vault, String)> {
        let (vault, _) =
            Vault::create_in_memory("correct horse", "Personal", KdfParams::minimum())?;
        let collection = vault.collections()?.remove(0).id;
        Ok((vault, collection))
    }

    fn login(collection: &str, password: &str) -> ItemDraft {
        ItemDraft {
            id: None,
            collection: collection.to_string(),
            kind: ItemKind::Login,
            title: "Example".into(),
            username: Some("ada".into()),
            origins: vec!["https://example.com".into()],
            fields: BTreeMap::new(),
            secrets: BTreeMap::from([("password".to_string(), SecretString::new(password.into()))]),
            meta: None,
            keep_history: true,
        }
    }

    #[test]
    fn two_edits_between_syncs_replace_the_other_devices_revision() -> Result<()> {
        let (mut here, kit) =
            Vault::create_in_memory("correct horse", "Personal", KdfParams::minimum())?;
        let collection = here.collections()?.remove(0).id;
        let mut there = Vault::open_from_bytes(&here.to_bytes()?)?;
        there.unlock("correct horse", &kit.secret_key)?;
        let item = here.save(login(&collection, "first"), 1)?.id;
        let shared = here.primary_revision(&item)?;
        let first = here.export_revision(&item, &shared)?;
        there.import_revision(&first, 2)?;

        for (at, password) in [(3, "second"), (4, "third")] {
            let mut draft = login(&collection, password);
            draft.id = Some(item.clone());
            here.save(draft, at)?;
        }
        let head = here.primary_revision(&item)?;
        assert!(here.export_superseding(&item, &[head]).is_err());
        let newest = here.export_superseding(&item, std::slice::from_ref(&shared))?;
        assert_eq!(newest.parents(), [shared]);
        there.import_revision(&newest, 5)?;
        assert!(there.conflicts()?.is_empty());
        assert!(there.reveal(&item, "password")?.expose() == "third");
        Ok(())
    }

    #[test]
    fn an_edit_keeps_untouched_secrets_and_refuses_a_stale_revision() -> Result<()> {
        let (mut vault, collection) = vault()?;
        let item = vault.save(login(&collection, "one"), 10)?;
        let patch = || ItemPatch {
            title: Some("Renamed".into()),
            ..ItemPatch::default()
        };
        let edited = vault.edit(&item.id, item.revision, patch(), 20)?;
        assert_eq!(edited.title, "Renamed");
        assert_eq!(vault.reveal(&item.id, "password")?.expose(), "one");
        assert!(matches!(
            vault.edit(&item.id, item.revision, patch(), 30),
            Err(Error::Conflict)
        ));
        Ok(())
    }

    #[test]
    fn a_version_can_be_revealed_restored_and_cleared() -> Result<()> {
        let (mut vault, collection) = vault()?;
        let item = vault.save(login(&collection, "one"), 10)?;
        let mut patch = ItemPatch::default();
        patch
            .set_secrets
            .insert("password".into(), SecretString::new("two".into()));
        vault.edit(&item.id, item.revision, patch, 20)?;
        let versions = vault.versions(&item.id)?;
        assert_eq!(versions.len(), 1);
        let old = versions.first().ok_or(Error::Unknown("version"))?;
        assert_eq!(
            vault
                .reveal_version(&item.id, &old.revision, "password")?
                .expose(),
            "one"
        );
        vault.restore_version(&item.id, &old.revision.clone(), 30)?;
        assert_eq!(vault.reveal(&item.id, "password")?.expose(), "one");
        assert_eq!(vault.versions(&item.id)?.len(), 2);
        vault.clear_history(&item.id, 40)?;
        assert!(vault.versions(&item.id)?.is_empty());
        assert_eq!(vault.reveal(&item.id, "password")?.expose(), "one");
        Ok(())
    }

    #[test]
    fn a_restore_never_brings_back_spent_codes_or_drops_a_file() -> Result<()> {
        let (mut vault, collection) = vault()?;
        let mut first = login(&collection, "one");
        let codes = SecretString::new("aaaa\nbbbb\ncccc".into());
        first.secrets.insert("recovery_codes".into(), codes);
        let seed = SecretString::new("JBSWY3DPEHPK3PXP".into());
        first.secrets.insert("hotp_seed".into(), seed);
        first.fields.insert("hotp_counter".into(), "4".into());
        first.fields.insert("recovery_used".into(), "0".into());
        let item = vault.save(first, 10)?;
        let mut patch = ItemPatch {
            fields: Some(BTreeMap::from([
                ("hotp_counter".to_string(), "9".to_string()),
                ("recovery_used".to_string(), "0,1".to_string()),
            ])),
            ..ItemPatch::default()
        };
        for (name, value) in [("password", "two"), ("attachment.new", "sealed-key")] {
            let value = SecretString::new(value.into());
            patch.set_secrets.insert(name.into(), value);
        }
        vault.edit(&item.id, item.revision, patch, 20)?;
        let old = vault.versions(&item.id)?.remove(0).revision;
        let restored = vault.restore_version(&item.id, &old, 30)?;
        assert_eq!(vault.reveal(&item.id, "password")?.expose(), "one");
        assert_eq!(
            restored.fields.get("hotp_counter").map(String::as_str),
            Some("9")
        );
        assert_eq!(
            restored.fields.get("recovery_used").map(String::as_str),
            Some("0,1")
        );
        assert_eq!(
            vault.reveal(&item.id, "attachment.new")?.expose(),
            "sealed-key"
        );
        Ok(())
    }

    #[test]
    fn a_new_seed_and_new_codes_start_unused() -> Result<()> {
        let (mut vault, collection) = vault()?;
        let mut first = login(&collection, "one");
        for (name, value) in [
            ("hotp_seed", "JBSWY3DPEHPK3PXP"),
            ("recovery_codes", "a1\nb2"),
        ] {
            let value = SecretString::new(value.into());
            first.secrets.insert(name.into(), value);
        }
        first.fields.insert("hotp_counter".into(), "57".into());
        first.fields.insert("recovery_used".into(), "0".into());
        let item = vault.save(first, 10)?;
        let codes = |text: &str| {
            let mut patch = ItemPatch::default();
            let text = SecretString::new(text.into());
            patch.set_secrets.insert("recovery_codes".into(), text);
            patch
        };
        let mut patch = codes("c3\nd4");
        let seed = SecretString::new("GEZDGNBVGY3TQOJQ".into());
        patch.set_secrets.insert("hotp_seed".into(), seed);
        let changed = vault.edit(&item.id, item.revision, patch, 20)?;
        assert_eq!(changed.fields.get("hotp_counter"), None);
        assert_eq!(changed.fields.get("recovery_used"), None);
        // The old codes again, in another order and with a new one: the spent one stays spent.
        let mut patch = codes("c3\nb2\na1");
        let seed = SecretString::new("jbsw y3dp ehpk 3pxp".into());
        patch.set_secrets.insert("hotp_seed".into(), seed);
        let back = vault.edit(&item.id, changed.revision, patch, 30)?;
        let field = |name: &str| back.fields.get(name).map(String::as_str);
        assert_eq!(field("recovery_used"), Some("2"));
        assert_eq!(field("hotp_counter"), Some("57"));
        Ok(())
    }

    #[test]
    fn a_saved_item_always_fits_a_synced_revision() -> Result<()> {
        let (mut vault, collection) = vault()?;
        let mut draft = login(&collection, "one");
        let note = SecretString::new("n".repeat(MAX_SYNCED_BODY_BYTES - 1024));
        draft.secrets.insert("note".into(), note);
        let item = vault.save(draft, 10)?;
        let head = vault.head_ids(&item.id)?.remove(0);
        let sent = vault.export_revision(&item.id, &head)?.to_bytes()?;
        assert!(sent.len() <= 512 * 1024, "{}", sent.len());
        let mut over = login(&collection, "one");
        let note = SecretString::new("n".repeat(MAX_SYNCED_BODY_BYTES));
        over.secrets.insert("note".into(), note);
        assert!(vault.save(over, 10).is_err());
        Ok(())
    }

    #[test]
    fn history_is_bounded() -> Result<()> {
        let (mut vault, collection) = vault()?;
        let mut item = vault.save(login(&collection, "0"), 1)?;
        for i in 1..30u64 {
            let mut patch = ItemPatch::default();
            patch
                .set_secrets
                .insert("password".into(), SecretString::new(i.to_string()));
            item = vault.edit(&item.id, item.revision, patch, i)?;
        }
        assert_eq!(vault.versions(&item.id)?.len(), MAX_VERSIONS);
        Ok(())
    }

    #[test]
    fn a_trashed_item_is_absent_until_restored_and_purged_only_when_due() -> Result<()> {
        let (mut vault, collection) = vault()?;
        let item = vault.save(login(&collection, "one"), 10)?;
        vault.trash(&item.id, 20)?;
        assert!(vault.list()?.is_empty());
        assert!(vault.matches_for("https://example.com")?.is_empty());
        assert!(vault.get(&item.id).is_err());
        assert!(vault.reveal(&item.id, "password").is_err());
        assert_eq!(vault.collections()?.first().map(|c| c.items), Some(0));
        assert_eq!(vault.trashed()?.len(), 1);
        vault.untrash(&item.id, 30)?;
        assert_eq!(vault.reveal(&item.id, "password")?.expose(), "one");
        vault.trash(&item.id, 40)?;
        assert!(vault.purge_trash(41)?.is_empty());
        assert_eq!(
            vault.purge_trash(40 + TRASH_RETENTION_SECS)?,
            vec![item.id.clone()]
        );
        assert!(vault.trashed()?.is_empty());
        Ok(())
    }
}
