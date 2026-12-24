//! `bundle.import`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use rightkit_fs::digest::{blake3_bytes, sha256_file};
use rightkit_fs::{copy_verified_with_digest, AtomicWriteOptions, DigestAlgorithm};
use rightkit_media_gen_client::generated_source::{
    rebind_source, validate_generated_source_manifest, verify_generated_source_binding,
    ImportedGeneratedSource,
};
use serde_json::{json, Value};

use super::rules::{
    check_record, check_settings, check_sources, checked_member_path, is_generated_record,
    on_network, project_relative, stage_once, validate_manifest, External, GeneratedSourceEntry,
    Manifest, GENERATED_KIND, PROJECT_JSON, SCHEMA_VERSION, SETTINGS_JSON,
};
use super::staging::{check_target, Staging};
use super::{io, write_bytes, BundleError, BundleHost, MANIFEST};
use crate::source::hash_file;
use crate::{Access, Project, ProjectMeta};

const SCHEMA_V1: u64 = 1;
/// Why a file the manifest names was not looked at.
const NETWORK_PATH: &str = "network_path";

/// A generated-source record the bundle carries, read and checked before anything is written.
struct GeneratedImport {
    entry: GeneratedSourceEntry,
    record: ImportedGeneratedSource,
}

/// The bundle file for `rel`, after checking that every component on the way is a real
/// folder or file and not a symbolic link.
fn plain_file(bundle: &Path, rel: &str) -> Result<PathBuf, BundleError> {
    rightkit_fs::open_confined(bundle, rel, &rightkit_fs::ConfinedOptions::read_only())
        .map_err(|e| BundleError::bad(format!("bundle member {rel} is missing, is or passes through a symbolic link, or is not a regular file: {e}")))?;
    rightkit_fs::contain(bundle, rel)
        .map_err(|e| BundleError::bad(format!("bundle member {rel} is unavailable: {e}")))
}

fn read_manifest(host: &BundleHost<'_>, bundle: &Path) -> Result<Manifest, BundleError> {
    if !bundle.is_dir() {
        return Err(BundleError::bad(format!(
            "bundle {} is not a folder",
            bundle.display()
        )));
    }
    let path = plain_file(bundle, MANIFEST)?;
    let size = fs::metadata(&path)
        .map_err(|e| io(format!("inspecting {}", path.display()), e))?
        .len();
    if size > host.limits.manifest_bytes {
        return Err(BundleError::bad(format!(
            "{MANIFEST} has {size} bytes, more than the {} allowed",
            host.limits.manifest_bytes
        )));
    }
    let bytes = fs::read(&path).map_err(|e| io(format!("reading {}", path.display()), e))?;
    let doc: Value = serde_json::from_slice(&bytes)
        .map_err(|e| BundleError::bad(format!("{MANIFEST} is not valid JSON: {e}")))?;
    if doc["kind"] != host.kind {
        return Err(BundleError::bad(format!(
            "unsupported bundle kind {}; this engine reads {:?}",
            doc["kind"], host.kind
        )));
    }
    let schema = doc["schema_version"].as_u64();
    if schema != Some(SCHEMA_V1) && schema != Some(SCHEMA_VERSION) {
        return Err(BundleError::bad(format!(
            "unsupported bundle schema_version {}; this engine reads versions {SCHEMA_V1} and {SCHEMA_VERSION}",
            doc["schema_version"]
        )));
    }
    if schema == Some(SCHEMA_V1) && doc.get("generated_sources").is_some() {
        return Err(BundleError::bad(
            "schema_version 1 bundles cannot carry generated_sources",
        ));
    }
    serde_json::from_value(doc).map_err(|e| BundleError::bad(format!("invalid {MANIFEST}: {e}")))
}

/// Reads each generated-source record the bundle carries and checks it before anything is
/// written: the record is valid and names the job its manifest entry names, its paths are the
/// ones export records, and a bound file the bundle carries matches the SHA-256 the record was
/// bound to. A tampered binding fails here, so nothing is written.
fn read_generated_records(
    bundle: &Path,
    m: &Manifest,
) -> Result<Vec<GeneratedImport>, BundleError> {
    let mut out = Vec::with_capacity(m.generated_sources.len());
    for entry in &m.generated_sources {
        let src = plain_file(bundle, &entry.member)?;
        let bytes = fs::read(&src).map_err(|e| io(format!("reading {}", src.display()), e))?;
        let record: ImportedGeneratedSource = serde_json::from_slice(&bytes).map_err(|e| {
            BundleError::bad(format!(
                "{} is not a generated-source record: {e}",
                entry.member
            ))
        })?;
        validate_generated_source_manifest(&record.manifest)?;
        let sha = &record.manifest.source.sha256;
        if record.manifest.job_id != entry.job_id
            || record.manifest_sha256 != entry.manifest_sha256
            || record.source_binding_path != entry.binding.original
        {
            return Err(BundleError::bad(format!(
                "generated source record {} does not match its manifest entry",
                entry.member
            )));
        }
        for artifact in &record.artifacts {
            checked_member_path(&format!("project/{}", artifact.media_rel))?;
        }
        if let Some(member) = &entry.binding.member {
            if !entry
                .binding
                .sha256
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case(sha))
            {
                return Err(BundleError::bad(format!(
                    "generated source {} binding does not record the sha256 its record is bound to",
                    entry.job_id
                )));
            }
            let bound = plain_file(bundle, member)?;
            verify_generated_source_binding(&bound, sha)?;
        }
        out.push(GeneratedImport {
            entry: entry.clone(),
            record,
        });
    }
    Ok(out)
}

/// Size and BLAKE3 of every member, read from the bundle; nothing is written.
fn verify_members(
    bundle: &Path,
    m: &Manifest,
    progress: &mut dyn FnMut(&Value),
) -> Result<(), BundleError> {
    let total = m.members.len();
    for (i, member) in m.members.iter().enumerate() {
        let src = plain_file(bundle, &member.path)?;
        let actual = fs::metadata(&src)
            .map_err(|e| io(format!("inspecting {}", src.display()), e))?
            .len();
        if actual != member.size {
            return Err(BundleError::bad(format!(
                "bundle member {} has {actual} bytes, the manifest records {}",
                member.path, member.size
            )));
        }
        let (hash, _) = hash_file(&src)?;
        if hash.as_str() != member.blake3 {
            return Err(BundleError::bad(format!(
                "bundle member {} does not match its recorded BLAKE3; the bundle is damaged or was changed",
                member.path
            )));
        }
        progress(&json!({
            "event": "bundle.progress", "stage": "verify", "completed": i + 1, "total": total,
        }));
    }
    Ok(())
}

fn check_project_sources(bundle: &Path, m: &Manifest) -> Result<(), BundleError> {
    let src = plain_file(bundle, PROJECT_JSON)?;
    let bytes = fs::read(&src).map_err(|e| io(format!("reading {}", src.display()), e))?;
    let meta: ProjectMeta = serde_json::from_slice(&bytes)
        .map_err(|e| BundleError::bad(format!("{PROJECT_JSON}: {e}")))?;
    check_sources(&meta, m)
}

/// Refuses, before anything is written, a network or device path the imported project would
/// keep in its settings or in a generated-source record. Every record member is judged, listed
/// or not (schema 1 lists none), except one import rebinds to its own copy of the source.
fn check_kept_paths(bundle: &Path, m: &Manifest) -> Result<(), BundleError> {
    let replaced: BTreeSet<&str> = m
        .settings_assets
        .iter()
        .map(|a| a.original.as_str())
        .collect();
    for member in &m.members {
        let settings = member.path == SETTINGS_JSON;
        let kept_record = is_generated_record(&member.path)
            && !m
                .generated_sources
                .iter()
                .any(|g| g.member == member.path && g.binding.member.is_some());
        if !settings && !kept_record {
            continue;
        }
        let src = plain_file(bundle, &member.path)?;
        let bytes = fs::read(&src).map_err(|e| io(format!("reading {}", src.display()), e))?;
        if settings {
            check_settings(&bytes, &replaced)?;
        } else {
            check_record(&member.path, &bytes)?;
        }
    }
    Ok(())
}

/// What this machine holds for a bundle's external dependencies.
struct Unresolved {
    /// Referenced sources that are absent, changed, unreadable or not checked.
    media: Vec<Value>,
    /// External assets whose file is absent, or present with a size or BLAKE3 other than the
    /// one the export recorded.
    assets: Vec<String>,
    /// External assets that could not be checked: present but the export recorded no BLAKE3 (the
    /// file was already missing then), or named by a network path.
    unverified_assets: Vec<String>,
    /// Generated sources whose bound file was absent at export and is absent here.
    generated_missing: Vec<Value>,
    /// Generated sources whose bound file is present here but has a different SHA-256 from the
    /// one its record was bound to, or was not checked.
    generated_unverified: Vec<Value>,
}

/// Judges one external asset: `Ok(true)` verified, `Ok(false)` present but nothing recorded to
/// check it against, `Err(())` absent, a different size, a different BLAKE3, or unreadable.
fn check_asset(ext: &External) -> Result<bool, ()> {
    let path = Path::new(&ext.path);
    if !path.is_file() {
        return Err(());
    }
    if let Some(size) = ext.size {
        match fs::metadata(path) {
            Ok(md) if md.len() == size => {}
            _ => return Err(()),
        }
    }
    match ext.blake3.as_deref() {
        None => Ok(false),
        Some(expected) => match hash_file(path) {
            Ok((id, _)) if id.as_str() == expected => Ok(true),
            _ => Err(()),
        },
    }
}

/// Referenced sources, named assets and generated sources that are not usable on this machine.
fn unresolved(m: &Manifest, generated: &[GeneratedImport]) -> Unresolved {
    let mut missing_media = Vec::new();
    let mut missing_assets = Vec::new();
    let mut unverified_assets = Vec::new();
    let mut generated_missing = Vec::new();
    let mut generated_unverified = Vec::new();
    for g in generated.iter().filter(|g| g.entry.binding.external) {
        let original = &g.entry.binding.original;
        let path = Path::new(original);
        let job = g.entry.job_id.as_str();
        if on_network(original) {
            generated_unverified.push(json!({
                "job_id": job, "path": original, "reason": NETWORK_PATH,
            }));
            continue;
        }
        if !path.is_file() {
            generated_missing.push(json!({
                "job_id": job, "path": original, "reason": "missing",
            }));
            continue;
        }
        let want = g.record.manifest.source.sha256.to_ascii_lowercase();
        match sha256_file(path) {
            Ok(sha) if sha == want => {}
            Ok(_) => generated_unverified.push(json!({
                "job_id": job, "path": original, "reason": "hash_mismatch",
            })),
            Err(e) => generated_unverified.push(json!({
                "job_id": job, "path": original, "reason": format!("unreadable: {e}"),
            })),
        }
    }
    for ext in &m.external {
        if ext.kind == GENERATED_KIND {
            continue;
        }
        let path = Path::new(&ext.path);
        if ext.kind == "asset" {
            if on_network(&ext.path) {
                unverified_assets.push(ext.path.clone());
                continue;
            }
            match check_asset(ext) {
                Ok(true) => {}
                Ok(false) => unverified_assets.push(ext.path.clone()),
                Err(()) => missing_assets.push(ext.path.clone()),
            }
            continue;
        }
        let reason = if on_network(&ext.path) {
            Some(NETWORK_PATH.to_string())
        } else if !path.is_file() {
            Some("missing".to_string())
        } else {
            match hash_file(path) {
                Ok((id, _)) if Some(id.as_str()) == ext.blake3.as_deref() => None,
                Ok(_) => Some("hash_mismatch".to_string()),
                Err(e) => Some(format!("unreadable: {e}")),
            }
        };
        if let Some(reason) = reason {
            missing_media.push(json!({
                "id": ext.id, "name": ext.name, "path": ext.path, "reason": reason,
            }));
        }
    }
    Unresolved {
        media: missing_media,
        assets: missing_assets,
        unverified_assets,
        generated_missing,
        generated_unverified,
    }
}

fn rewrite_paths(v: &mut Value, map: &BTreeMap<String, String>) {
    match v {
        Value::String(s) => {
            if let Some(new) = map.get(s.as_str()) {
                *s = new.clone();
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|x| rewrite_paths(x, map)),
        Value::Object(obj) => obj.values_mut().for_each(|x| rewrite_paths(x, map)),
        _ => {}
    }
}

pub(super) fn import(
    host: &BundleHost<'_>,
    bundle: &Path,
    dir: &Path,
    dry_run: bool,
    progress: &mut dyn FnMut(&Value),
) -> Result<Value, BundleError> {
    let bundle = std::path::absolute(bundle)
        .map_err(|e| io(format!("resolving {}", bundle.display()), e))?;
    let dest =
        std::path::absolute(dir).map_err(|e| io(format!("resolving {}", dir.display()), e))?;
    let existed = check_target(&dest, "destination")?;
    let manifest = read_manifest(host, &bundle)?;
    let total_bytes = validate_manifest(&manifest, &host.limits)?;
    verify_members(&bundle, &manifest, progress)?;
    check_project_sources(&bundle, &manifest)?;
    check_kept_paths(&bundle, &manifest)?;
    let generated = read_generated_records(&bundle, &manifest)?;
    let Unresolved {
        media: missing_media,
        assets: missing_assets,
        unverified_assets,
        generated_missing,
        generated_unverified,
    } = unresolved(&manifest, &generated);
    let imported: Vec<&str> = manifest
        .members
        .iter()
        .map(|m| project_relative(&m.path))
        .collect();
    if dry_run {
        return Ok(json!({
            "dry_run": true,
            "would": {
                "command": "bundle.import",
                "dir": dest.display().to_string(),
                "project_id": manifest.project_id,
                "media": manifest.media,
                "members": manifest.members.len(),
                "bytes": total_bytes,
                "imported": imported,
            },
            "missing_media": missing_media,
            "missing_assets": missing_assets,
            "unverified_assets": unverified_assets,
            "missing_generated_sources": generated_missing,
            "unverified_generated_sources": generated_unverified,
        }));
    }

    let rewrite: BTreeMap<String, String> = manifest
        .settings_assets
        .iter()
        .map(|a| {
            (
                a.original.clone(),
                dest.join(&a.member).to_string_lossy().into_owned(),
            )
        })
        .collect();
    let by_member: BTreeMap<&str, &GeneratedImport> = generated
        .iter()
        .map(|g| (g.entry.member.as_str(), g))
        .collect();
    // Staged privately, published only onto an absent or empty destination (see `Staging`).
    let staging = Staging::new(&dest, host.staging_prefix)?;
    let stage = staging.path().to_path_buf();
    let total = manifest.members.len();
    for (i, member) in manifest.members.iter().enumerate() {
        let src = plain_file(&bundle, &member.path)?;
        let target =
            rightkit_fs::contain_lenient(&stage, project_relative(&member.path)).map_err(|e| {
                BundleError::bad(format!("unsafe bundle member path {:?}: {e}", member.path))
            })?;
        // What import writes itself in place of the member's bytes.
        let rewritten = if member.path == SETTINGS_JSON && !rewrite.is_empty() {
            let bytes = fs::read(&src).map_err(|e| io(format!("reading {}", src.display()), e))?;
            let mut doc: Value = serde_json::from_slice(&bytes)
                .map_err(|e| BundleError::bad(format!("{SETTINGS_JSON}: {e}")))?;
            rewrite_paths(&mut doc, &rewrite);
            let mut out = serde_json::to_vec_pretty(&doc).expect("settings serialize");
            out.push(b'\n');
            Some(out)
        } else if let Some(g) = by_member.get(member.path.as_str()) {
            // Rebinds the record to the imported copy of its source (an external source keeps
            // its original path, which is what this machine can check).
            let mut record = g.record.clone();
            if let Some(asset) = &g.entry.binding.member {
                rebind_source(&mut record, &dest.join(asset));
            }
            let mut out = serde_json::to_vec_pretty(&record).expect("generated record serializes");
            out.push(b'\n');
            Some(out)
        } else {
            None
        };
        let blake3 = match &rewritten {
            Some(out) => blake3_bytes(out),
            None => member.blake3.clone(),
        };
        stage_once(&target, &blake3, &member.path, || {
            if let Some(out) = &rewritten {
                return write_bytes(&target, out);
            }
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| io(format!("creating {}", parent.display()), e))?;
            }
            copy_verified_with_digest(
                &src,
                &target,
                AtomicWriteOptions::default(),
                DigestAlgorithm::Blake3,
                Some(&member.blake3),
                |_, _| {},
            )
            .map(|_| ())
            .map_err(|e| {
                BundleError::bad(format!(
                    "bundle member {} changed while it was being imported: {e}",
                    member.path
                ))
            })
        })?;
        progress(&json!({
            "event": "bundle.progress", "stage": "write", "completed": i + 1, "total": total,
        }));
    }
    for g in &generated {
        if let Some(asset) = &g.entry.binding.member {
            let placed = rightkit_fs::contain(&stage, asset).map_err(|e| {
                BundleError::bad(format!("unsafe bundle member path {asset:?}: {e}"))
            })?;
            verify_generated_source_binding(&placed, &g.record.manifest.source.sha256)?;
        }
    }
    Project::open(&stage, Access::Read)?;
    staging.publish(existed)?;
    Ok(json!({
        "status": "imported",
        "dir": dest.display().to_string(),
        "project_id": manifest.project_id,
        "media": manifest.media,
        "members": total,
        "bytes": total_bytes,
        "imported": imported,
        "missing_media": missing_media,
        "missing_assets": missing_assets,
        "unverified_assets": unverified_assets,
        "missing_generated_sources": generated_missing,
        "unverified_generated_sources": generated_unverified,
    }))
}
