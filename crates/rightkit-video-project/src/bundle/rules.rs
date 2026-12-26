//! The bundle manifest and the refusals: judged from the manifest, the project record, the
//! text of a document the import keeps and the path text, with nothing the bundle names opened;
//! and the one write rule of the staging folder ([`stage_once`]).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{BundleError, BundleLimits};
use crate::project::{ProjectMeta, SourceMode};
use crate::source::hash_file;

/// Schema written. Schema 1 (no `generated_sources`) is still read.
pub(super) const SCHEMA_VERSION: u64 = 2;
pub(super) const IMPORTS_PREFIX: &str = "project/imports/";
pub(super) const GENERATED_KIND: &str = "generated_source";
pub(super) const PROJECT_PREFIX: &str = "project/";
pub(super) const ASSET_PREFIX: &str = "assets/";
pub(super) const PROJECT_JSON: &str = "project/project.json";
pub(super) const TIMELINE_JSON: &str = "project/timeline.json";
pub(super) const SETTINGS_JSON: &str = "project/settings.json";
/// Status of an external asset that was absent when the bundle was exported.
pub(super) const MISSING: &str = "missing";
/// Status of an external entry on a network or device path: listed, never opened.
pub(super) const NETWORK_PATH: &str = "network_path";

/// Top-level project entries no export writes: regenerable, delivered, lock and backup files,
/// and `qa/`, whose reports and receipts are each bound to one render's BLAKE3 while renders are
/// not bundled.
const NEVER_EXPORTED: &[&str] = &[
    ".cache",
    "renders",
    "exports",
    "qa",
    ".lock",
    ".lock.owner",
    // The settings store's own backup and cross-process lock files.
    "settings.json.bak",
    "settings.json.lock",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Member {
    /// Bundle-relative path with `/` separators.
    pub(super) path: String,
    pub(super) size: u64,
    pub(super) blake3: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct External {
    /// `source` (referenced media) or `asset` (a file settings.json names that was absent).
    pub(super) kind: String,
    /// Original absolute path on the exporting machine.
    pub(super) path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) name: Option<String>,
    /// `missing` for an `asset` whose file was absent at export. Such an entry has no size or
    /// BLAKE3 because there were no bytes to hash; this status is the explicit record of that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) blake3: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SettingsAsset {
    /// Bundle member holding the file (`assets/...`).
    pub(super) member: String,
    /// The absolute path settings.json holds for it.
    pub(super) original: String,
}

/// Where a generated source's bound file is: copied into the bundle, or absent at export.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct GeneratedBinding {
    /// Bundle member holding the bound file (`assets/...`). Absent when `external`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) member: Option<String>,
    /// True when the bound file was absent at export; it is then listed under `external`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub(super) external: bool,
    /// The absolute path the journal record held on the exporting machine.
    pub(super) original: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) blake3: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct GeneratedSourceEntry {
    /// Bundle member of the `project/imports/generated-source-<job>.json` record.
    pub(super) member: String,
    pub(super) job_id: String,
    /// SHA-256 of the generation manifest the record was imported from.
    pub(super) manifest_sha256: String,
    pub(super) binding: GeneratedBinding,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
    pub(super) kind: String,
    pub(super) schema_version: u64,
    pub(super) engine_version: String,
    pub(super) project_id: String,
    pub(super) project_name: String,
    /// `collected` or `referenced`.
    pub(super) media: String,
    pub(super) members: Vec<Member>,
    pub(super) external: Vec<External>,
    pub(super) settings_assets: Vec<SettingsAsset>,
    /// Schema 2. Absent from schema 1 manifests, which therefore read as empty.
    #[serde(default)]
    pub(super) generated_sources: Vec<GeneratedSourceEntry>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn valid_blake3(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(super) use crate::fsutil::on_network;

/// The external entry of a path on a network or device, which export lists and never opens; `None`
/// for a local path.
pub(super) fn unopened(kind: &str, path: &str) -> Option<External> {
    on_network(path).then(|| External {
        kind: kind.into(),
        path: path.into(),
        id: None,
        name: None,
        status: Some(NETWORK_PATH.into()),
        size: None,
        blake3: None,
    })
}

/// Accepts only plain relative member paths under `project/` or `assets/`: `/` separators,
/// no empty, `.` or `..` component, no backslash (also rules out UNC and backslash-rooted
/// forms), no `:` (drive prefixes), no root. Judged on the path text itself, so it does not
/// depend on anything existing.
pub(super) fn checked_member_path(raw: &str) -> Result<(), BundleError> {
    let reject = |why: &str| BundleError::bad(format!("unsafe bundle member path {raw:?}: {why}"));
    if raw.is_empty() {
        return Err(reject("empty"));
    }
    if raw.contains('\\') {
        return Err(reject("contains a backslash"));
    }
    if raw.contains('\0') {
        return Err(reject("contains a NUL byte"));
    }
    if raw.starts_with('/') {
        return Err(reject("absolute"));
    }
    for part in raw.split('/') {
        match part {
            "" => return Err(reject("empty component")),
            "." => return Err(reject("current-directory component")),
            ".." => return Err(reject("parent-directory component")),
            _ if part.contains(':') => return Err(reject("drive prefix or stream marker")),
            _ if fold_name(part).is_empty() => return Err(reject("component of dots and spaces")),
            _ => {}
        }
    }
    if Path::new(raw)
        .components()
        .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(reject("not a plain relative path"));
    }
    if !(raw.starts_with(PROJECT_PREFIX) || raw.starts_with(ASSET_PREFIX)) {
        return Err(reject("outside project/ and assets/"));
    }
    Ok(())
}

/// Where a member lands in the imported project: `project/x` becomes `x`, `assets/x` stays.
pub(super) fn project_relative(member: &str) -> &str {
    member.strip_prefix(PROJECT_PREFIX).unwrap_or(member)
}

/// A name as a file system that ignores case, and drops trailing dots and spaces, reads it.
pub(super) fn fold_name(name: &str) -> String {
    name.trim_end_matches(['.', ' '])
        .to_uppercase()
        .to_lowercase()
}

/// The file a member would be written to, folded so that two spellings of one file are equal.
fn destination(member: &str) -> String {
    project_relative(member)
        .split('/')
        .map(fold_name)
        .collect::<Vec<_>>()
        .join("/")
}

/// Whether a path below the project folder is one an export leaves out wherever it is met:
/// a [`NEVER_EXPORTED`] entry, or a partial or temporary file.
pub(super) fn left_out(relative: &str) -> bool {
    relative.split('/').enumerate().any(|(depth, part)| {
        let name = fold_name(part);
        (depth == 0 && NEVER_EXPORTED.contains(&name.as_str()))
            || name.ends_with(".partial")
            || name.contains(".rktmp-")
            || name == ".ds_store"
    })
}

/// A `project/` member no export writes. `media/` members are judged against the source
/// records by [`check_sources`].
fn never_written(member: &str) -> bool {
    let Some(relative) = member.strip_prefix(PROJECT_PREFIX) else {
        return false;
    };
    let lands = destination(member);
    let in_media = lands.starts_with("media/");
    (!in_media && left_out(relative))
        || lands == "media"
        || (lands == "project.json" && member != PROJECT_JSON)
        || (lands == "settings.json" && member != SETTINGS_JSON)
}

/// Runs `write` only when nothing is at `target`, a file of the private staging folder. That
/// folder starts empty, so something already there was written for an earlier member under a
/// name this file system reads as the same one: another case, a Windows 8.3 short name
/// (`PROJEC~1.JSO` for `project.json`), another Unicode form. A file that already holds the
/// bytes hashing to `blake3` needs no second write; anything else is refused, never replaced.
pub(super) fn stage_once(
    target: &Path,
    blake3: &str,
    member: &str,
    write: impl FnOnce() -> Result<(), BundleError>,
) -> Result<(), BundleError> {
    match std::fs::symlink_metadata(target) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => write(),
        Err(e) => Err(BundleError::new(
            "io_error",
            format!("inspecting {}: {e}", target.display()),
        )),
        Ok(md) if md.is_file() && hash_file(target)?.0.as_str() == blake3 => Ok(()),
        Ok(_) => Err(BundleError::bad(format!(
            "bundle member {member} would overwrite another member"
        ))),
    }
}

/// Whether a string or key anywhere in `doc` is a network or device path. A string value in
/// `replaced` is not kept: import writes its own copy's path there.
fn keeps_network_path(doc: &Value, replaced: &BTreeSet<&str>) -> bool {
    match doc {
        Value::String(s) => !replaced.contains(s.as_str()) && on_network(s),
        Value::Array(items) => items.iter().any(|x| keeps_network_path(x, replaced)),
        Value::Object(map) => map
            .iter()
            .any(|(key, x)| on_network(key) || keeps_network_path(x, replaced)),
        _ => false,
    }
}

/// Refuses a `settings.json` that would leave a network or device path in the imported
/// project's settings, where a later render or export opens it. `replaced` holds the originals
/// of the bundle's settings assets. A leading BOM is skipped, as the settings store skips it;
/// text that is not JSON cannot be judged and is refused.
pub(super) fn check_settings(bytes: &[u8], replaced: &BTreeSet<&str>) -> Result<(), BundleError> {
    let text = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let doc: Value = serde_json::from_slice(text)
        .map_err(|e| BundleError::bad(format!("{SETTINGS_JSON}: {e}")))?;
    if keeps_network_path(&doc, replaced) {
        return Err(BundleError::bad(format!(
            "{SETTINGS_JSON} names a network or device path"
        )));
    }
    Ok(())
}

/// Refuses a generated-source record, kept with the path it was written with, whose bound source
/// is a network or device path: the next export opens it. Anything but an object with that path
/// as text is refused too (the typed record would also read an array).
pub(super) fn check_record(member: &str, bytes: &[u8]) -> Result<(), BundleError> {
    let doc: Value = serde_json::from_slice(bytes)
        .map_err(|e| BundleError::bad(format!("{member} is not a generated-source record: {e}")))?;
    match doc.get("source_binding_path").and_then(Value::as_str) {
        Some(path) if !on_network(path) => Ok(()),
        Some(_) => Err(BundleError::bad(format!(
            "{member} names a network or device path"
        ))),
        None => Err(BundleError::bad(format!(
            "{member} is not a generated-source record"
        ))),
    }
}

pub(super) fn is_generated_record(member: &str) -> bool {
    member.starts_with(PROJECT_PREFIX)
        && destination(member)
            .strip_prefix("imports/")
            .is_some_and(|name| {
                !name.contains('/')
                    && name.starts_with("generated-source-")
                    && name.ends_with(".json")
            })
}

/// The total size of the members, after refusing more of them, or more bytes, than allowed.
pub(super) fn check_limits<'a>(
    files: impl ExactSizeIterator<Item = (&'a str, u64)>,
    limits: &BundleLimits,
) -> Result<u64, BundleError> {
    if files.len() > limits.members {
        return Err(BundleError::bad(format!(
            "bundle has {} members, more than the {} allowed",
            files.len(),
            limits.members
        )));
    }
    let mut total: u64 = 0;
    for (path, size) in files {
        let document = [PROJECT_JSON, TIMELINE_JSON, SETTINGS_JSON].contains(&path)
            || is_generated_record(path);
        if document && size > limits.document_bytes {
            return Err(BundleError::bad(format!(
                "bundle member {path} has {size} bytes, more than the {} allowed",
                limits.document_bytes
            )));
        }
        total = total
            .checked_add(size)
            .filter(|t| *t <= limits.total_bytes)
            .ok_or_else(|| {
                BundleError::bad(format!(
                    "bundle holds more than the {} bytes allowed",
                    limits.total_bytes
                ))
            })?;
    }
    Ok(total)
}

/// Judges the manifest text alone: sizes, paths, hashes, required members, consistency.
/// Returns the total size of the members.
pub(super) fn validate_manifest(m: &Manifest, limits: &BundleLimits) -> Result<u64, BundleError> {
    if m.media != "collected" && m.media != "referenced" {
        return Err(BundleError::bad(format!(
            "bundle media mode {:?} is not supported",
            m.media
        )));
    }
    if [
        m.external.len(),
        m.settings_assets.len(),
        m.generated_sources.len(),
    ]
    .iter()
    .any(|n| *n > limits.members)
    {
        return Err(BundleError::bad(format!(
            "bundle lists more than the {} entries allowed",
            limits.members
        )));
    }
    let total = check_limits(m.members.iter().map(|x| (x.path.as_str(), x.size)), limits)?;
    let mut seen = BTreeSet::new();
    let mut lands: BTreeMap<String, &str> = BTreeMap::new();
    for member in &m.members {
        checked_member_path(&member.path)?;
        if never_written(&member.path) {
            return Err(BundleError::bad(format!(
                "bundle member {} is a file no export writes",
                member.path
            )));
        }
        if !valid_blake3(&member.blake3) {
            return Err(BundleError::bad(format!(
                "bundle member {} has an invalid BLAKE3",
                member.path
            )));
        }
        if !seen.insert(member.path.as_str()) {
            return Err(BundleError::bad(format!(
                "bundle member {} is listed twice",
                member.path
            )));
        }
        // The same bytes twice is what re-exporting an imported project gives.
        if lands
            .insert(destination(&member.path), &member.blake3)
            .is_some_and(|other| other != member.blake3)
        {
            return Err(BundleError::bad(format!(
                "bundle member {} would overwrite another member",
                member.path
            )));
        }
    }
    for required in [PROJECT_JSON, TIMELINE_JSON] {
        if !seen.contains(required) {
            return Err(BundleError::bad(format!("bundle has no {required} member")));
        }
    }
    for asset in &m.settings_assets {
        checked_member_path(&asset.member)?;
        if !asset.member.starts_with(ASSET_PREFIX) || !seen.contains(asset.member.as_str()) {
            return Err(BundleError::bad(format!(
                "settings asset {} is not an assets/ member of the bundle",
                asset.member
            )));
        }
    }
    for ext in &m.external {
        if ext.kind != "source" && ext.kind != "asset" && ext.kind != GENERATED_KIND {
            return Err(BundleError::bad(format!(
                "unsupported external dependency kind {:?}",
                ext.kind
            )));
        }
        if let Some(status) = &ext.status {
            let missing_kind = ext.kind == "asset" || ext.kind == GENERATED_KIND;
            if !(missing_kind && status == MISSING) && status != NETWORK_PATH {
                return Err(BundleError::bad(format!(
                    "external {} {} has an unsupported status {status:?}",
                    ext.kind, ext.path
                )));
            }
        }
    }
    check_generated(m, &seen)?;
    let named: BTreeSet<&str> = m
        .settings_assets
        .iter()
        .map(|a| a.member.as_str())
        .chain(
            m.generated_sources
                .iter()
                .filter_map(|g| g.binding.member.as_deref()),
        )
        .collect();
    let records: BTreeSet<&str> = m
        .generated_sources
        .iter()
        .map(|g| g.member.as_str())
        .collect();
    for path in &seen {
        let unnamed_asset = path.starts_with(ASSET_PREFIX) && !named.contains(path);
        // Schema 1 had no list of records, so nothing to hold them to.
        let unlisted_record = m.schema_version >= SCHEMA_VERSION
            && is_generated_record(path)
            && !records.contains(path);
        if unnamed_asset || unlisted_record {
            return Err(BundleError::bad(format!(
                "bundle member {path} is a file no export writes"
            )));
        }
    }
    Ok(total)
}

fn check_generated(m: &Manifest, seen: &BTreeSet<&str>) -> Result<(), BundleError> {
    let sizes: BTreeMap<&str, u64> = m
        .members
        .iter()
        .map(|x| (x.path.as_str(), x.size))
        .collect();
    let mut jobs = BTreeSet::new();
    for g in &m.generated_sources {
        checked_member_path(&g.member)?;
        if !g.member.starts_with(IMPORTS_PREFIX) || !seen.contains(g.member.as_str()) {
            return Err(BundleError::bad(format!(
                "generated source record {} is not a {IMPORTS_PREFIX} member of the bundle",
                g.member
            )));
        }
        if !jobs.insert(g.job_id.as_str()) || !is_hex64(&g.manifest_sha256) {
            return Err(BundleError::bad(format!(
                "generated source {} is listed twice or has an invalid manifest sha256",
                g.job_id
            )));
        }
        let b = &g.binding;
        match (&b.member, b.external) {
            (Some(member), false) => {
                checked_member_path(member)?;
                let (Some(bytes), Some(b3), Some(sha)) = (b.bytes, &b.blake3, &b.sha256) else {
                    return Err(BundleError::bad(format!(
                        "generated source {} binding lacks bytes, blake3 or sha256",
                        g.job_id
                    )));
                };
                if !member.starts_with(ASSET_PREFIX)
                    || sizes.get(member.as_str()) != Some(&bytes)
                    || !valid_blake3(b3)
                    || !is_hex64(sha)
                {
                    return Err(BundleError::bad(format!(
                        "generated source {} binding {member} is not a matching assets/ member",
                        g.job_id
                    )));
                }
            }
            (None, true) => {
                if b.bytes.is_some() || b.blake3.is_some() || b.sha256.is_some() {
                    return Err(BundleError::bad(format!(
                        "generated source {} is external but records a hash",
                        g.job_id
                    )));
                }
            }
            _ => {
                return Err(BundleError::bad(format!(
                    "generated source {} binding must be either a member or external",
                    g.job_id
                )))
            }
        }
    }
    Ok(())
}

/// The source records must be what export writes for the bundle's media mode: `collected` has
/// every source as an owned copy under `media/` with a member whose BLAKE3 is the source id,
/// `referenced` has every source as a reference. No other `media/` member is allowed, and no
/// record may name a network or device path: a later verify or export would open it.
pub(super) fn check_sources(meta: &ProjectMeta, m: &Manifest) -> Result<(), BundleError> {
    let hashes: BTreeMap<&str, &str> = m
        .members
        .iter()
        .map(|x| (x.path.as_str(), x.blake3.as_str()))
        .collect();
    let mut media = BTreeSet::new();
    for record in &meta.sources {
        if on_network(&record.path) {
            return Err(BundleError::bad(format!(
                "source {} names a network or device path",
                record.id
            )));
        }
        if m.media == "referenced" {
            if record.mode != SourceMode::Reference {
                return Err(BundleError::bad(format!(
                    "source {} is not a reference, but the bundle's media is referenced",
                    record.id
                )));
            }
            continue;
        }
        let member = format!("{PROJECT_PREFIX}{}", record.path);
        checked_member_path(&member)?;
        let ok = record.mode == SourceMode::Copy
            && record.path.starts_with("media/")
            && hashes.get(member.as_str()) == Some(&record.id.as_str());
        if !ok {
            return Err(BundleError::bad(format!(
                "source {} has no matching media member in the bundle",
                record.id
            )));
        }
        media.insert(member);
    }
    if let Some(extra) = m
        .members
        .iter()
        .find(|x| destination(&x.path).starts_with("media/") && !media.contains(&x.path))
    {
        return Err(BundleError::bad(format!(
            "bundle member {} is a file no export writes",
            extra.path
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    const LIMITS: BundleLimits = BundleLimits {
        manifest_bytes: 1 << 20,
        document_bytes: 100,
        members: 8,
        total_bytes: 1000,
    };

    fn hash(c: char) -> String {
        std::iter::repeat_n(c, 64).collect()
    }

    fn member(path: &str, c: char, size: u64) -> Value {
        json!({ "path": path, "size": size, "blake3": hash(c) })
    }

    fn manifest(media: &str, extra: Vec<Value>) -> Manifest {
        let mut members = vec![member(PROJECT_JSON, 'a', 1), member(TIMELINE_JSON, 'b', 1)];
        members.extend(extra);
        serde_json::from_value(json!({
            "kind": "k", "schema_version": 2, "engine_version": "1", "project_id": "p",
            "project_name": "p", "media": media, "members": members, "external": [],
            "settings_assets": [],
        }))
        .unwrap()
    }

    fn refused(extra: Vec<Value>) -> bool {
        validate_manifest(&manifest("collected", extra), &LIMITS).is_err()
    }

    #[test]
    fn a_member_export_never_writes_is_refused() {
        assert!(!refused(vec![member(
            "project/analysis/words.json",
            'c',
            1
        )]));
        for path in [
            "project/exports/batches/b1.json",
            "project/Exports/batches/b1.json",
            "project/exports./batches/b1.json",
            "project/renders/out.mp4",
            "project/qa/report.json",
            "project/.cache/x",
            "project/.lock",
            "project/media",
            "project/analysis/x.partial",
            "project/Settings.json",
            "project/imports/generated-source-j.json",
            "assets/unnamed.ttf",
        ] {
            assert!(refused(vec![member(path, 'c', 1)]), "{path}");
        }
    }

    #[test]
    fn a_member_path_cannot_leave_the_bundle() {
        for path in [
            "../x",
            "project/../x",
            "project/.. /x",
            "/project/x",
            r"project\x",
            "project/C:/x",
            "other/x",
        ] {
            assert!(refused(vec![member(path, 'c', 1)]), "{path}");
        }
    }

    #[test]
    fn two_spellings_of_one_file_with_different_bytes_are_refused() {
        let pair = |c| {
            vec![
                member("project/notes.txt", 'c', 1),
                member("project/Notes.txt", c, 1),
            ]
        };
        assert!(refused(pair('d')));
        assert!(!refused(pair('c')));
    }

    #[test]
    fn a_bundle_larger_than_the_app_allows_is_refused() {
        assert!(refused(vec![member("project/big.bin", 'c', 999)]));
        assert!(refused(vec![
            member("project/a.bin", 'c', u64::MAX),
            member("project/b.bin", 'd', u64::MAX),
        ]));
        assert!(refused(vec![member(SETTINGS_JSON, 'c', 101)]));
        assert!(refused(
            (0..7)
                .map(|i| member(&format!("project/{i}"), 'c', 1))
                .collect()
        ));
    }

    #[test]
    fn a_source_record_cannot_name_a_file_the_bundle_does_not_carry() {
        let meta = |mode: &str, path: &str| -> ProjectMeta {
            serde_json::from_value(json!({
                "schema_version": 1, "kind": "k", "id": "p", "name": "p",
                "fps": { "num": 30, "den": 1 }, "created": "",
                "sources": [{
                    "id": hash('c'), "name": "a.mp4", "mode": mode, "path": path,
                    "size": 1, "added": "",
                }],
            }))
            .unwrap()
        };
        let media = vec![member("project/media/a.mp4", 'c', 1)];
        let collected = manifest("collected", media.clone());
        assert!(check_sources(&meta("copy", "media/a.mp4"), &collected).is_ok());
        for path in ["../../a.mp4", "/a.mp4", "project.json"] {
            assert!(
                check_sources(&meta("copy", path), &collected).is_err(),
                "{path}"
            );
        }
        let referenced = manifest("referenced", Vec::new());
        assert!(check_sources(&meta("reference", "/a.mp4"), &referenced).is_ok());
        assert!(check_sources(&meta("copy", "../a.mp4"), &referenced).is_err());
        let planted = manifest("referenced", media);
        assert!(check_sources(&meta("reference", "/a.mp4"), &planted).is_err());
    }

    #[test]
    fn a_staged_file_is_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("project.json");
        // A second member resolving to the same file, as `PROJEC~1.JSO` does on NTFS.
        let stage = |bytes: &[u8]| {
            stage_once(
                &target,
                &rightkit_fs::digest::blake3_bytes(bytes),
                "project/PROJEC~1.JSO",
                || {
                    std::fs::write(&target, bytes).unwrap();
                    Ok(())
                },
            )
        };
        assert!(stage(b"checked").is_ok());
        assert!(stage(b"checked").is_ok());
        assert!(stage(b"unchecked").is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"checked");
    }

    #[test]
    fn an_imported_project_keeps_no_network_path() {
        let referenced = manifest("referenced", Vec::new());
        let meta: ProjectMeta = serde_json::from_value(json!({
            "schema_version": 1, "kind": "k", "id": "p", "name": "p",
            "fps": { "num": 30, "den": 1 }, "created": "",
            "sources": [{
                "id": hash('c'), "name": "a.mp4", "mode": "reference",
                "path": r"\\host\share\a.mp4", "size": 1, "added": "",
            }],
        }))
        .unwrap();
        assert!(check_sources(&meta, &referenced).is_err());

        let none = BTreeSet::new();
        for doc in [
            json!({ "font": r"\\host\share\a.ttf" }),
            json!({ "recent": ["//host/share"] }),
            json!({ "by_path": { r"\\?\UNC\h\s": 1 } }),
        ] {
            assert!(
                check_settings(doc.to_string().as_bytes(), &none).is_err(),
                "{doc}"
            );
        }
        let font = json!({ "font": r"\\host\share\a.ttf" }).to_string();
        let copied = BTreeSet::from([r"\\host\share\a.ttf"]);
        assert!(check_settings(font.as_bytes(), &copied).is_ok());
        assert!(check_settings(br#"{"font":"/fonts/a.ttf"}"#, &none).is_ok());

        let member = "project/imports/generated-source-j.json";
        let record = |path: &str| json!({ "source_binding_path": path }).to_string();
        assert!(check_record(member, record("//host/share/a.blend").as_bytes()).is_err());
        assert!(check_record(member, br#"["x","//host/share/a.blend"]"#).is_err());
        assert!(check_record(member, record("/a.blend").as_bytes()).is_ok());
    }

    #[test]
    fn a_network_path_named_by_a_project_is_listed_and_not_opened() {
        for kind in ["asset", "source"] {
            let entry = unopened(kind, "//192.0.2.1/share/a.ttf").expect("listed");
            assert_eq!(entry.status.as_deref(), Some("network_path"));
            assert_eq!(entry.kind, kind);
        }
        assert!(unopened("asset", "/Users/x/a.ttf").is_none());
    }

    #[test]
    fn a_network_path_is_told_from_a_local_one() {
        for path in [
            r"\\host\share\a.ttf",
            "//host/share/a.ttf",
            r"\\?\UNC\h\s\a",
        ] {
            assert!(on_network(path), "{path}");
        }
        for path in [r"C:\fonts\a.ttf", r"\\?\C:\fonts\a.ttf", "/Users/x/a.ttf"] {
            assert!(!on_network(path), "{path}");
        }
    }
}
