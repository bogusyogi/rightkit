//! The one place an item is finished and the report is built. Every parser fills a `Work` and hands it to the
//! `Collector`; the collector enforces the vault's own bounds (title length, https origins), the field-length
//! limit, and records every flag, unmapped field, rejection and duplicate. A parser cannot add an item that
//! bypasses it.

use std::collections::{BTreeMap, HashMap};

use rightkit_password_vault::{ItemKind, ItemMeta, Origin, SecretString, AGENT_COLLECTION};

use crate::error::{Error, Result};
use crate::model::{
    DuplicateGroup, Flagged, ImportBatch, ImportReport, ImportedAttachment, ImportedItem, Limits,
    PasswordFlag, RegisterAgain, Rejected, SourceFormat, SourceRef, TypeCount, Unmapped,
};

const MAX_KEY_CHARS: usize = 100;
const MAX_TITLE_BYTES: usize = 300;
const MAX_REF_TITLE_CHARS: usize = 120;

pub(crate) fn kind_key(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Login => "login",
        ItemKind::Passkey => "passkey",
        ItemKind::ApiCredential => "api_credential",
        ItemKind::SshKey => "ssh_key",
        ItemKind::Card => "card",
        ItemKind::Note => "note",
        ItemKind::Identity => "identity",
        ItemKind::Password => "password",
        ItemKind::Record => "record",
    }
}

pub(crate) fn source_ref(record: &str, title: &str) -> SourceRef {
    SourceRef {
        record: record.to_string(),
        title: title.trim().chars().take(MAX_REF_TITLE_CHARS).collect(),
    }
}

/// An item being assembled by a parser.
pub(crate) struct Work {
    pub source: SourceRef,
    pub kind: ItemKind,
    pub title: String,
    pub username: Option<String>,
    pub urls: Vec<String>,
    /// Origins the caller already knows are exact https origins (the vault's own export). Re-checked on accept.
    pub origins: Vec<String>,
    pub fields: BTreeMap<String, String>,
    pub secrets: BTreeMap<String, SecretString>,
    pub attachments: Vec<ImportedAttachment>,
    pub folder: Option<String>,
    pub meta: ItemMeta,
    pub unmapped: Vec<String>,
    pub flags: Vec<String>,
}

fn unique_key<V>(map: &BTreeMap<String, V>, base: &str) -> String {
    let base: String = base.chars().take(MAX_KEY_CHARS).collect();
    if !map.contains_key(&base) {
        return base;
    }
    let mut n = 2usize;
    loop {
        let candidate = format!("{base}#{n}");
        if !map.contains_key(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

impl Work {
    pub fn new(record: &str, title: &str, kind: ItemKind) -> Work {
        Work {
            source: source_ref(record, title),
            kind,
            title: title.to_string(),
            username: None,
            urls: Vec::new(),
            origins: Vec::new(),
            fields: BTreeMap::new(),
            secrets: BTreeMap::new(),
            attachments: Vec::new(),
            folder: None,
            meta: ItemMeta::default(),
            unmapped: Vec::new(),
            flags: Vec::new(),
        }
    }

    /// A non-secret field under a vault-defined name. An empty value is nothing to keep. A second value for the
    /// same name is kept under `name#2`, never overwritten.
    pub fn field(&mut self, name: &str, value: &str) {
        if value.is_empty() {
            return;
        }
        let key = unique_key(&self.fields, name);
        self.fields.insert(key, value.to_string());
    }

    pub fn secret(&mut self, name: &str, value: &str) {
        if value.is_empty() {
            return;
        }
        let key = unique_key(&self.secrets, name);
        self.secrets
            .insert(key, SecretString::new(value.to_string()));
    }

    /// A source-defined field: the label is namespaced `custom.` so it cannot collide with a vault name.
    pub fn custom_field(&mut self, label: &str, value: &str) {
        self.field(&format!("custom.{}", label.trim()), value);
    }

    pub fn custom_secret(&mut self, label: &str, value: &str) {
        self.secret(&format!("custom.{}", label.trim()), value);
    }

    pub fn url(&mut self, url: &str) {
        self.urls.push(url.to_string());
    }

    pub fn unmapped(&mut self, name: impl Into<String>) {
        self.unmapped.push(name.into());
    }

    pub fn unmapped_all(&mut self, names: Vec<String>) {
        self.unmapped.extend(names);
    }

    pub fn flag(&mut self, flag: &str) {
        if !self.flags.iter().any(|f| f == flag) {
            self.flags.push(flag.to_string());
        }
    }
}

pub(crate) struct Collector {
    limits: Limits,
    format: SourceFormat,
    items: Vec<ImportedItem>,
    counts: BTreeMap<String, TypeCount>,
    rejected: Vec<Rejected>,
    unmapped: Vec<Unmapped>,
    register_again: Vec<RegisterAgain>,
    flagged: Vec<Flagged>,
    notes: Vec<String>,
    agent_records: usize,
    total_rows: usize,
}

impl Collector {
    pub fn new(format: SourceFormat, limits: Limits) -> Collector {
        Collector {
            limits,
            format,
            items: Vec::new(),
            counts: BTreeMap::new(),
            rejected: Vec::new(),
            unmapped: Vec::new(),
            register_again: Vec::new(),
            flagged: Vec::new(),
            notes: Vec::new(),
            agent_records: 0,
            total_rows: 0,
        }
    }

    pub fn note(&mut self, text: impl Into<String>) {
        let text = text.into();
        if !self.notes.contains(&text) {
            self.notes.push(text);
        }
    }

    fn tick(&mut self, record: &str) -> Result<()> {
        self.total_rows += 1;
        if self.total_rows > self.limits.max_items {
            return Err(Error::TooManyItems {
                limit: self.limits.max_items,
                at: record.to_string(),
            });
        }
        Ok(())
    }

    fn count(&mut self, type_key: &str) -> &mut TypeCount {
        self.counts.entry(type_key.to_string()).or_default()
    }

    /// A row that is not imported, with the reason. `reason` must not contain source content.
    pub fn reject(
        &mut self,
        type_key: &str,
        source: SourceRef,
        reason: impl Into<String>,
    ) -> Result<()> {
        self.tick(&source.record)?;
        let c = self.count(type_key);
        c.rows += 1;
        c.rejected += 1;
        self.rejected.push(Rejected {
            item: source,
            reason: reason.into(),
        });
        Ok(())
    }

    /// A passkey the source cannot export.
    pub fn register_again(
        &mut self,
        source: SourceRef,
        rp_id: Option<String>,
        reason: &str,
    ) -> Result<()> {
        self.tick(&source.record)?;
        let c = self.count("passkey");
        c.rows += 1;
        c.register_again += 1;
        self.register_again.push(RegisterAgain {
            item: source,
            rp_id,
            reason: reason.to_string(),
        });
        Ok(())
    }

    /// Finish one item: check the vault's bounds, reduce URLs to exact https origins, record flags and unmapped fields.
    pub fn accept(&mut self, work: Work) -> Result<()> {
        // Exports made before 0.2.5 carry the reserved agent collection. Its items never become the owner's.
        if work.folder.as_deref() == Some(AGENT_COLLECTION) {
            self.agent_records += 1;
            return self.tick(&work.source.record);
        }
        let type_key = kind_key(work.kind);
        let source = work.source.clone();
        let title = work.title.trim().to_string();
        if title.is_empty() {
            return self.reject(type_key, source, "the source gave the item no title");
        }
        if title.len() > MAX_TITLE_BYTES {
            return self.reject(type_key, source, "title is longer than 300 bytes");
        }
        let max = self.limits.max_field_len;
        let too_long = work.fields.values().any(|v| v.len() > max)
            || work.secrets.values().any(|v| v.len() > max)
            || work.urls.iter().any(|v| v.len() > max);
        if too_long {
            return self.reject(type_key, source, "a field is longer than the field limit");
        }

        let mut fields = work.fields;
        let mut flags = work.flags;
        let mut urls: Vec<String> = Vec::new();
        for raw in &work.urls {
            let t = raw.trim();
            if !t.is_empty() && !urls.iter().any(|u| u == t) {
                urls.push(t.to_string());
            }
        }
        let mut origins: Vec<String> = Vec::new();
        match urls.as_slice() {
            [] => {
                if work.kind == ItemKind::Login && work.origins.is_empty() {
                    flags.push("no_url".to_string());
                }
            }
            [only] => match Origin::parse(only) {
                Ok(origin) => {
                    let text = origin.to_string();
                    if !only.trim_end_matches('/').eq_ignore_ascii_case(&text) {
                        let key = unique_key(&fields, "source_url");
                        fields.insert(key, only.clone());
                    }
                    origins.push(text);
                }
                Err(_) => {
                    let lower = only.to_ascii_lowercase();
                    let flag = if lower.starts_with("http://") {
                        "url_not_https"
                    } else if !lower.contains("://") {
                        "url_no_scheme"
                    } else {
                        "url_invalid"
                    };
                    flags.push(flag.to_string());
                    let key = unique_key(&fields, "source_url");
                    fields.insert(key, only.clone());
                }
            },
            many => {
                flags.push("multiple_urls".to_string());
                for (n, url) in many.iter().enumerate() {
                    let key = unique_key(&fields, &format!("source_url_{}", n + 1));
                    fields.insert(key, url.clone());
                }
            }
        }
        let mut unmapped = work.unmapped;
        for given in &work.origins {
            match Origin::parse(given) {
                Ok(origin) => {
                    let text = origin.to_string();
                    if !origins.contains(&text) {
                        origins.push(text);
                    }
                }
                Err(_) => unmapped.push("origins (not an exact https origin)".to_string()),
            }
        }
        flags.dedup();

        self.tick(&source.record)?;
        let c = self.count(type_key);
        c.rows += 1;
        c.imported += 1;

        unmapped.sort();
        unmapped.dedup();
        if !unmapped.is_empty() {
            self.unmapped.push(Unmapped {
                item: source.clone(),
                fields: unmapped,
            });
        }
        if !flags.is_empty() {
            self.flagged.push(Flagged {
                item: source.clone(),
                flags,
            });
        }
        let username = work
            .username
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty());
        self.items.push(ImportedItem {
            source,
            kind: work.kind,
            title,
            username,
            origins,
            fields,
            secrets: work.secrets,
            attachments: work.attachments,
            folder: work.folder.filter(|f| !f.is_empty()),
            meta: work.meta,
        });
        Ok(())
    }

    pub fn finish(mut self) -> ImportBatch {
        if self.agent_records > 0 {
            let left = self.agent_records;
            self.note(format!(
                "{left} of the app's own agent records are not read"
            ));
        }
        let duplicates_exact = self.merge_exact_duplicates();
        let mut duplicates = duplicates_exact;
        duplicates.extend(near_duplicates(&self.items));
        let (passwords_checked, password_flags) = password_health(&self.items);
        let mut folders: BTreeMap<String, usize> = BTreeMap::new();
        for item in &self.items {
            if let Some(folder) = &item.folder {
                *folders.entry(folder.clone()).or_insert(0) += 1;
            }
        }
        let totals_reconcile = self
            .counts
            .values()
            .all(|c| c.rows == c.imported + c.rejected + c.merged_duplicates + c.register_again);
        ImportBatch {
            report: ImportReport {
                format: self.format.as_str().to_string(),
                counts: self.counts,
                totals_reconcile,
                rejected: self.rejected,
                unmapped: self.unmapped,
                must_register_again: self.register_again,
                flagged: self.flagged,
                duplicates,
                passwords_checked,
                password_flags,
                folders,
                notes: self.notes,
            },
            items: self.items,
        }
    }

    /// Identical items fold into the first. Anything that differs, even in one secret, stays.
    fn merge_exact_duplicates(&mut self) -> Vec<DuplicateGroup> {
        let keys: Vec<String> = self.items.iter().map(content_key).collect();
        let mut keep = vec![true; self.items.len()];
        let mut buckets: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut merged: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (i, key) in keys.iter().enumerate() {
            let bucket = buckets.entry(key.as_str()).or_default();
            let mut found = None;
            for &k in bucket.iter() {
                if let (Some(a), Some(b)) = (self.items.get(k), self.items.get(i)) {
                    if same_content(a, b) {
                        found = Some(k);
                        break;
                    }
                }
            }
            match found {
                Some(k) => {
                    if let Some(slot) = keep.get_mut(i) {
                        *slot = false;
                    }
                    merged.entry(k).or_default().push(i);
                }
                None => bucket.push(i),
            }
        }
        let mut groups = Vec::new();
        for (kept, removed) in &merged {
            let mut refs = Vec::new();
            let mut username = None;
            let mut origin = None;
            if let Some(first) = self.items.get(*kept) {
                refs.push(first.source.clone());
                username = first.username.clone();
                origin = first.origins.first().cloned();
            }
            for r in removed {
                if let Some(item) = self.items.get(*r) {
                    refs.push(item.source.clone());
                    let c = self
                        .counts
                        .entry(kind_key(item.kind).to_string())
                        .or_default();
                    c.imported = c.imported.saturating_sub(1);
                    c.merged_duplicates += 1;
                }
            }
            groups.push(DuplicateGroup {
                kind: "exact_merged".to_string(),
                origin,
                username,
                items: refs,
            });
        }
        let mut index = 0usize;
        self.items.retain(|_| {
            let keep_it = keep.get(index).copied().unwrap_or(true);
            index += 1;
            keep_it
        });
        groups
    }
}

fn content_key(item: &ImportedItem) -> String {
    format!(
        "{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}",
        kind_key(item.kind),
        item.title,
        item.username.as_deref().unwrap_or(""),
        item.origins.join("\u{1e}"),
        item.folder.as_deref().unwrap_or("")
    )
}

fn same_content(a: &ImportedItem, b: &ImportedItem) -> bool {
    a.fields == b.fields
        && a.meta == b.meta
        && a.secrets.len() == b.secrets.len()
        && a.secrets.iter().all(|(name, value)| {
            b.secrets
                .get(name)
                .is_some_and(|other| other.expose() == value.expose())
        })
}

/// Logins that share an origin and a user name but differ in content. Kept side by side.
fn near_duplicates(items: &[ImportedItem]) -> Vec<DuplicateGroup> {
    let mut groups: BTreeMap<(String, String), Vec<usize>> = BTreeMap::new();
    for (i, item) in items.iter().enumerate() {
        if item.kind != ItemKind::Login {
            continue;
        }
        if let Some(username) = &item.username {
            for origin in &item.origins {
                groups
                    .entry((origin.clone(), username.to_lowercase()))
                    .or_default()
                    .push(i);
            }
        }
    }
    let mut out = Vec::new();
    for ((origin, username), members) in groups {
        if members.len() < 2 {
            continue;
        }
        let refs: Vec<SourceRef> = members
            .iter()
            .filter_map(|i| items.get(*i).map(|item| item.source.clone()))
            .collect();
        out.push(DuplicateGroup {
            kind: "same_origin_and_username".to_string(),
            origin: Some(origin),
            username: Some(username),
            items: refs,
        });
    }
    out
}

fn password_health(items: &[ImportedItem]) -> (usize, Vec<PasswordFlag>) {
    let mut seen: HashMap<&str, usize> = HashMap::new();
    let mut checked = 0usize;
    for item in items {
        if let Some(password) = item.secrets.get("password") {
            checked += 1;
            *seen.entry(password.expose()).or_insert(0) += 1;
        }
    }
    let mut flags = Vec::new();
    for item in items {
        if let Some(password) = item.secrets.get("password") {
            let reused = seen.get(password.expose()).copied().unwrap_or(0) > 1;
            let weak = is_weak(password.expose());
            if weak || reused {
                flags.push(PasswordFlag {
                    item: item.source.clone(),
                    weak,
                    reused,
                });
            }
        }
    }
    (checked, flags)
}

/// A length-and-variety heuristic. It is not a strength meter (that is W5-01); it only avoids calling an obviously
/// poor password fine.
fn is_weak(password: &str) -> bool {
    const COMMON: [&str; 12] = [
        "password", "123456", "qwerty", "letmein", "welcome", "admin", "iloveyou", "monkey",
        "dragon", "passw0rd", "abc123", "111111",
    ];
    let len = password.chars().count();
    if len < 10 {
        return true;
    }
    let mut distinct: Vec<char> = password.chars().collect();
    distinct.sort_unstable();
    distinct.dedup();
    if distinct.len() < 5 {
        return true;
    }
    let lower = password.to_lowercase();
    if len < 16 && COMMON.iter().any(|c| lower.contains(c)) {
        return true;
    }
    let classes = [
        password.chars().any(|c| c.is_lowercase()),
        password.chars().any(|c| c.is_uppercase()),
        password.chars().any(|c| c.is_ascii_digit()),
        password.chars().any(|c| !c.is_alphanumeric()),
    ]
    .iter()
    .filter(|present| **present)
    .count();
    len < 14 && classes < 3
}
