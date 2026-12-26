//! `bundle.export`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use rightkit_fs::digest::{blake3_bytes, blake3_file, sha256_file_with_len};
use rightkit_fs::{copy_verified_with_digest, AtomicWriteOptions, DigestAlgorithm};
use rightkit_media_gen_client::generated_source::{
    validate_generated_source_manifest, ImportedGeneratedSource,
};
use serde_json::{json, Value};

use super::rules::{
    check_limits, checked_member_path, fold_name, left_out, External, GeneratedBinding,
    GeneratedSourceEntry, Manifest, Member, SettingsAsset, GENERATED_KIND, IMPORTS_PREFIX, MISSING,
    NETWORK_PATH, PROJECT_JSON, PROJECT_PREFIX, SCHEMA_VERSION, SETTINGS_JSON,
};
use super::staging::{check_target, Staging};
use super::{io, write_bytes, BundleError, BundleHost, MANIFEST};
use crate::fsutil::on_network;
use crate::source::{hash_file, verify_record};
use crate::{Access, Project, ProjectError, SourceMode, SourceRecord};

const ASSET_EXTENSIONS: &[&str] = &["ttf", "otf", "ttc", "woff", "woff2", "cube", "3dl"];

enum Origin {
    File(PathBuf),
    Bytes(Vec<u8>),
}

struct Entry {
    origin: Origin,
    size: u64,
    /// BLAKE3 the bytes must have when copied (registered sources, settings assets).
    expect: Option<String>,
}

/// File name of a collected source inside the bundle: `media/<id>.<ext>`.
fn media_member(record: &SourceRecord) -> String {
    let ext: String = Path::new(&record.name)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(8)
        .collect();
    if ext.is_empty() {
        format!("media/{}", record.id)
    } else {
        format!("media/{}.{ext}", record.id)
    }
}

/// Whether a top-level project entry is bundled by its own rule, not by this walk:
/// `media/` per source, `project.json` rewritten, `settings.json` scanned.
fn has_own_rule(name: &str) -> bool {
    ["media", "project.json", "settings.json"].contains(&fold_name(name).as_str())
}

fn walk(
    dir: &Path,
    rel: &str,
    top: bool,
    out: &mut BTreeMap<String, Entry>,
) -> Result<(), BundleError> {
    let mut children = fs::read_dir(dir)
        .map_err(|e| io(format!("reading {}", dir.display()), e))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| io(format!("reading {}", dir.display()), e))?;
    children.sort_by_key(|e| e.file_name());
    for child in children {
        let path = child.path();
        let name = child
            .file_name()
            .into_string()
            .map_err(|_| BundleError::bad(format!("{} has a non-UTF-8 name", path.display())))?;
        let child_rel = format!("{rel}{name}");
        if (top && has_own_rule(&name)) || left_out(&child_rel[PROJECT_PREFIX.len()..]) {
            continue;
        }
        let md = fs::symlink_metadata(&path)
            .map_err(|e| io(format!("inspecting {}", path.display()), e))?;
        if md.file_type().is_symlink() {
            return Err(BundleError::bad(format!(
                "project contains a symbolic link: {}",
                path.display()
            )));
        }
        if md.is_dir() {
            walk(&path, &format!("{child_rel}/"), false, out)?;
        } else if md.is_file() {
            out.insert(
                child_rel,
                Entry {
                    origin: Origin::File(path),
                    size: md.len(),
                    expect: None,
                },
            );
        }
    }
    Ok(())
}

/// Every string in `v` that is an absolute path to a font or LUT file.
fn asset_paths(v: &Value, found: &mut BTreeSet<String>) {
    match v {
        Value::String(s) => {
            let p = Path::new(s);
            let wanted = p.extension().is_some_and(|e| {
                ASSET_EXTENSIONS.contains(&e.to_string_lossy().to_ascii_lowercase().as_str())
            });
            if wanted && p.is_absolute() {
                found.insert(s.clone());
            }
        }
        Value::Array(items) => items.iter().for_each(|x| asset_paths(x, found)),
        Value::Object(map) => map.values().for_each(|x| asset_paths(x, found)),
        _ => {}
    }
}

fn asset_member(blake3: &str, original: &str) -> String {
    let name: String = Path::new(original)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("assets/{}-{name}", &blake3[..16])
}

struct ExportPlan {
    entries: BTreeMap<String, Entry>,
    external: Vec<External>,
    settings_assets: Vec<SettingsAsset>,
    generated_sources: Vec<GeneratedSourceEntry>,
}

/// Every `project/imports/generated-source-*.json` record, validated. Its bound file is
/// collected into `assets/` with the settings-file copier, after a SHA-256 check against the
/// manifest the record came from; a bound file that is absent is listed under `external`.
/// The record itself is already a member, copied by the project walk.
fn plan_generated(
    project: &Project,
    entries: &mut BTreeMap<String, Entry>,
    external: &mut Vec<External>,
) -> Result<Vec<GeneratedSourceEntry>, BundleError> {
    let dir = project.dir.join("imports");
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut found = Vec::new();
    for child in fs::read_dir(&dir).map_err(|e| io(format!("reading {}", dir.display()), e))? {
        let child = child.map_err(|e| io(format!("reading {}", dir.display()), e))?;
        let name = child.file_name().to_string_lossy().into_owned();
        if !(name.starts_with("generated-source-") && name.ends_with(".json")) {
            continue;
        }
        let path = child.path();
        let member = format!("{IMPORTS_PREFIX}{name}");
        let bytes = fs::read(&path).map_err(|e| io(format!("reading {}", path.display()), e))?;
        let record: ImportedGeneratedSource = serde_json::from_slice(&bytes).map_err(|e| {
            BundleError::bad(format!("{member} is not a generated-source record: {e}"))
        })?;
        validate_generated_source_manifest(&record.manifest)?;
        let original = record.source_binding_path.clone();
        let source = PathBuf::from(&original);
        let job_id = record.manifest.job_id.clone();
        let networked = on_network(&original);
        let binding = if !networked && source.is_file() {
            let (sha256, size) = sha256_file_with_len(&source)
                .map_err(|e| io(format!("hashing {}", source.display()), e))?;
            let blake3 =
                blake3_file(&source).map_err(|e| io(format!("hashing {}", source.display()), e))?;
            if !sha256.eq_ignore_ascii_case(&record.manifest.source.sha256) {
                return Err(BundleError::bad(format!(
                    "bound source {original} no longer matches the sha256 recorded for job {job_id}"
                )));
            }
            let asset = asset_member(&blake3, &original);
            entries.entry(asset.clone()).or_insert(Entry {
                origin: Origin::File(source),
                size,
                expect: Some(blake3.clone()),
            });
            GeneratedBinding {
                member: Some(asset),
                external: false,
                original,
                bytes: Some(size),
                blake3: Some(blake3),
                sha256: Some(sha256),
            }
        } else {
            external.push(External {
                kind: GENERATED_KIND.into(),
                path: original.clone(),
                id: Some(job_id.clone()),
                name: None,
                status: Some(if networked { NETWORK_PATH } else { MISSING }.into()),
                size: None,
                blake3: None,
            });
            GeneratedBinding {
                member: None,
                external: true,
                original,
                bytes: None,
                blake3: None,
                sha256: None,
            }
        };
        found.push(GeneratedSourceEntry {
            member,
            job_id,
            manifest_sha256: record.manifest_sha256.clone(),
            binding,
        });
    }
    found.sort_by_key(|job| job.job_id.clone());
    Ok(found)
}

/// Decides every member of the bundle without writing anything.
fn plan_export(project: &Project, collected: bool) -> Result<ExportPlan, BundleError> {
    let mut entries: BTreeMap<String, Entry> = BTreeMap::new();
    let mut external = Vec::new();
    let mut settings_assets = Vec::new();

    walk(&project.dir, PROJECT_PREFIX, true, &mut entries)?;

    // Sources: reverified against their registered BLAKE3, then either collected (the copy
    // pass hashes the bytes it writes) or listed as external dependencies.
    let mut meta = project.meta.clone();
    for record in &mut meta.sources {
        if on_network(&record.path) {
            external.push(External {
                kind: "source".into(),
                path: record.path.clone(),
                id: Some(record.id.to_string()),
                name: Some(record.name.clone()),
                status: Some(NETWORK_PATH.into()),
                size: Some(record.size),
                blake3: Some(record.id.to_string()),
            });
            continue;
        }
        let original = project.source_path(record);
        if collected {
            if !original.is_file() {
                return Err(ProjectError::SourceNotFound(original.display().to_string()).into());
            }
            let member = format!("{PROJECT_PREFIX}{}", media_member(record));
            record.mode = SourceMode::Copy;
            record.path = media_member(record);
            entries.entry(member).or_insert(Entry {
                origin: Origin::File(original),
                size: record.size,
                expect: Some(record.id.to_string()),
            });
        } else {
            verify_record(project, record)?;
            let path = original.to_string_lossy().into_owned();
            record.mode = SourceMode::Reference;
            record.path = path.clone();
            external.push(External {
                kind: "source".into(),
                path,
                id: Some(record.id.to_string()),
                name: Some(record.name.clone()),
                status: None,
                size: Some(record.size),
                blake3: Some(record.id.to_string()),
            });
        }
    }
    let mut meta_json = serde_json::to_vec_pretty(&meta).expect("project meta serializes");
    meta_json.push(b'\n');
    entries.insert(
        PROJECT_JSON.into(),
        Entry {
            size: meta_json.len() as u64,
            origin: Origin::Bytes(meta_json),
            expect: None,
        },
    );

    // settings.json, plus the font and LUT files it names by absolute path.
    let settings = project.dir.join("settings.json");
    match fs::symlink_metadata(&settings) {
        Ok(md) if md.file_type().is_symlink() => {
            return Err(BundleError::bad(format!(
                "project contains a symbolic link: {}",
                settings.display()
            )));
        }
        Ok(md) if md.is_file() => {
            let bytes = fs::read(&settings)
                .map_err(|e| io(format!("reading {}", settings.display()), e))?;
            let mut named = BTreeSet::new();
            if let Ok(v) = serde_json::from_slice::<Value>(&bytes) {
                asset_paths(&v, &mut named);
            }
            for original in named {
                if on_network(&original) {
                    external.push(External {
                        kind: "asset".into(),
                        path: original,
                        id: None,
                        name: None,
                        status: Some(NETWORK_PATH.into()),
                        size: None,
                        blake3: None,
                    });
                    continue;
                }
                let file = PathBuf::from(&original);
                if !file.is_file() {
                    external.push(External {
                        kind: "asset".into(),
                        path: original,
                        id: None,
                        name: None,
                        status: Some(MISSING.into()),
                        size: None,
                        blake3: None,
                    });
                    continue;
                }
                let (id, size) = hash_file(&file)?;
                let member = asset_member(id.as_str(), &original);
                entries.entry(member.clone()).or_insert(Entry {
                    origin: Origin::File(file),
                    size,
                    expect: Some(id.to_string()),
                });
                settings_assets.push(SettingsAsset { member, original });
            }
            entries.insert(
                SETTINGS_JSON.into(),
                Entry {
                    size: bytes.len() as u64,
                    origin: Origin::Bytes(bytes),
                    expect: None,
                },
            );
        }
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(io(format!("inspecting {}", settings.display()), e)),
    }

    let generated_sources = plan_generated(project, &mut entries, &mut external)?;

    for rel in entries.keys() {
        checked_member_path(rel)?;
    }
    external.sort_by(|a, b| (&a.kind, &a.path).cmp(&(&b.kind, &b.path)));
    settings_assets.sort_by(|a, b| (&a.member, &a.original).cmp(&(&b.member, &b.original)));
    Ok(ExportPlan {
        entries,
        external,
        settings_assets,
        generated_sources,
    })
}

/// The typed list of assets that were absent at export: each path with `reason: "missing"`,
/// so no missing file is silently hashless in the result.
fn missing_at_export(external: &[External]) -> Value {
    Value::Array(
        external
            .iter()
            .filter(|e| e.kind == "asset" && e.status.as_deref() == Some(MISSING))
            .map(|e| json!({"kind": "asset", "path": e.path, "reason": MISSING}))
            .collect(),
    )
}

pub(super) fn export(
    host: &BundleHost<'_>,
    dir: &Path,
    out: &Path,
    media: &str,
    dry_run: bool,
    progress: &mut dyn FnMut(&Value),
) -> Result<Value, BundleError> {
    let collected = match media {
        "collected" => true,
        "referenced" => false,
        other => {
            return Err(BundleError::bad(format!(
                "media must be \"collected\" or \"referenced\", not {other:?}"
            )))
        }
    };
    let project = Project::open(dir, Access::Read)?;
    let out =
        std::path::absolute(out).map_err(|e| io(format!("resolving {}", out.display()), e))?;
    if out.starts_with(&project.dir) {
        return Err(BundleError::bad(format!(
            "destination {} is inside the project folder",
            out.display()
        )));
    }
    let existed = check_target(&out, "destination")?;

    // A dry run reverifies collected sources up front; a real run hashes them as it copies.
    if dry_run && collected {
        for record in &project.meta.sources {
            if !on_network(&record.path) {
                verify_record(&project, record)?;
            }
        }
    }
    let plan = plan_export(&project, collected)?;
    let total_bytes = check_limits(
        plan.entries.iter().map(|(rel, e)| (rel.as_str(), e.size)),
        &host.limits,
    )?;
    let external = serde_json::to_value(&plan.external).expect("external serializes");
    let missing_assets = missing_at_export(&plan.external);
    let settings_assets =
        serde_json::to_value(&plan.settings_assets).expect("settings assets serialize");
    if dry_run {
        return Ok(json!({
            "dry_run": true,
            "would": {
                "command": "bundle.export",
                "out": out.display().to_string(),
                "media": media,
                "members": plan.entries.len(),
                "bytes": total_bytes,
                "external": external,
                "missing_assets": missing_assets,
                "settings_assets": settings_assets,
                "generated_sources": plan.generated_sources.len(),
            },
        }));
    }

    // Staged privately, published only onto an absent or empty destination (see `Staging`).
    let staging = Staging::new(&out, host.staging_prefix)?;
    let stage = staging.path().to_path_buf();
    let total = plan.entries.len();
    let mut members = Vec::with_capacity(total);
    for (i, (rel, entry)) in plan.entries.iter().enumerate() {
        checked_member_path(rel)?;
        let target = rightkit_fs::contain_lenient(&stage, rel)
            .map_err(|e| BundleError::bad(format!("unsafe bundle member path {rel:?}: {e}")))?;
        let (blake3, size) = match &entry.origin {
            Origin::Bytes(bytes) => {
                write_bytes(&target, bytes)?;
                (blake3_bytes(bytes), bytes.len() as u64)
            }
            Origin::File(src) => {
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|e| io(format!("creating {}", parent.display()), e))?;
                }
                let copied = copy_verified_with_digest(
                    src,
                    &target,
                    AtomicWriteOptions::default(),
                    DigestAlgorithm::Blake3,
                    entry.expect.as_deref(),
                    |_, _| {},
                )
                .map_err(|e| io(format!("copying {}", src.display()), e.into()))?;
                (copied.digest, copied.bytes)
            }
        };
        members.push(Member {
            path: rel.clone(),
            size,
            blake3,
        });
        progress(&json!({
            "event": "bundle.progress", "stage": "write", "completed": i + 1, "total": total,
        }));
    }
    let manifest = Manifest {
        kind: host.kind.into(),
        schema_version: SCHEMA_VERSION,
        engine_version: host.engine_version.into(),
        project_id: project.meta.id.clone(),
        project_name: project.meta.name.clone(),
        media: media.into(),
        members,
        external: plan.external,
        settings_assets: plan.settings_assets,
        generated_sources: plan.generated_sources,
    };
    let mut bytes = serde_json::to_vec_pretty(&manifest).expect("bundle manifest serializes");
    bytes.push(b'\n');
    if bytes.len() as u64 > host.limits.manifest_bytes {
        return Err(BundleError::bad(format!(
            "{MANIFEST} would have {} bytes, more than the {} allowed",
            bytes.len(),
            host.limits.manifest_bytes
        )));
    }
    write_bytes(&stage.join(MANIFEST), &bytes)?;
    staging.publish(existed)?;
    Ok(json!({
        "status": "exported",
        "out": out.display().to_string(),
        "manifest": MANIFEST,
        "manifest_blake3": blake3_bytes(&bytes),
        "media": media,
        "project_id": manifest.project_id,
        "members": manifest.members.len(),
        "bytes": total_bytes,
        "external": external,
        "missing_assets": missing_assets,
        "settings_assets": settings_assets,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bundle::BundleLimits;

    /// Network text on every system (`on_network`), and absolute on every system.
    const NETWORK_FONT: &str = "//192.0.2.1/share/a.ttf";
    const NETWORK_SOURCE: &str = "//192.0.2.1/share/take.wav";

    fn dry_run(dir: &Path, out: &Path, media: &str) -> Value {
        let host = BundleHost {
            kind: "test-bundle",
            engine_version: "0",
            staging_prefix: ".test-",
            limits: BundleLimits {
                manifest_bytes: 1 << 20,
                document_bytes: 1 << 20,
                members: 64,
                total_bytes: 1 << 30,
            },
        };
        export(&host, dir, out, media, true, &mut |_| {}).expect("export plans")
    }

    fn status_of<'a>(reply: &'a Value, path: &str) -> &'a Value {
        let listed = reply["would"]["external"].as_array().expect("external");
        &listed
            .iter()
            .find(|entry| entry["path"] == path)
            .expect("listed")["status"]
    }

    #[test]
    fn a_network_path_named_by_a_project_is_listed_and_not_opened() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("project");
        let (mut project, _) = crate::testing::project_with_source(&dir, b"take").unwrap();
        fs::write(
            dir.join("settings.json"),
            serde_json::to_vec(&json!({ "font": NETWORK_FONT })).unwrap(),
        )
        .unwrap();
        let reply = dry_run(&dir, &temp.path().join("one"), "referenced");
        assert_eq!(status_of(&reply, NETWORK_FONT), "network_path");

        project.meta.sources[0].path = NETWORK_SOURCE.into();
        project.save_meta().unwrap();
        for media in ["referenced", "collected"] {
            let reply = dry_run(&dir, &temp.path().join(media), media);
            assert_eq!(status_of(&reply, NETWORK_SOURCE), "network_path", "{media}");
        }
    }
}
