//! Source integrity and relink: BLAKE3 verification of every registered source,
//! missing/moved/changed detection, relink by searching folders for a matching
//! BLAKE3 (size prefilter), and an append-only relink history.
//!
//! The registered BLAKE3 is the immutable identity. A relink only ever repoints
//! an existing source whose new bytes hash to that identity; a mismatch leaves
//! the project untouched and is still recorded in the history.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, SecondsFormat, Utc};
use rightkit_timeline::SourceId;
use serde::Serialize;

use crate::error::ProjectError;
use crate::project::{Project, SourceMode, SourceRecord};
use crate::source::hash_file;

pub const RELINK_HISTORY_FILE: &str = "feedback/relink-history.jsonl";
const MAX_SCAN_DEPTH: usize = 16;
const MAX_SCAN_FILES: usize = 500_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceStatus {
    /// File present and hashes to the registered id.
    Ok,
    /// No file at the registered path.
    Missing,
    /// Missing at the registered path, but a verified copy was found in a search folder.
    Moved,
    /// A file is there but its bytes no longer hash to the registered id.
    Mismatch,
    /// The path exists but cannot be read.
    Unreadable,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SourceCheck {
    pub source_id: String,
    pub name: String,
    pub mode: SourceMode,
    pub path: String,
    pub expected_size: u64,
    pub actual_size: Option<u64>,
    pub actual_blake3: Option<String>,
    pub status: SourceStatus,
    /// A verified replacement location (for `Moved`, and for `Mismatch`/`Unreadable` when found).
    pub found_at: Option<String>,
    pub error: Option<String>,
}

impl SourceCheck {
    pub fn is_ok(&self) -> bool {
        self.status == SourceStatus::Ok
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct VerifyProgress {
    pub completed: usize,
    pub total: usize,
}

/// Index of files under some folders by size, the relink prefilter.
#[derive(Debug, Default)]
pub struct FolderIndex {
    by_size: BTreeMap<u64, Vec<PathBuf>>,
    pub files_scanned: usize,
    /// True when the scan stopped at the file cap.
    pub truncated: bool,
}

impl FolderIndex {
    pub fn scan(folders: &[PathBuf]) -> Self {
        let mut index = FolderIndex::default();
        let mut stack: Vec<(PathBuf, usize)> = folders.iter().cloned().map(|f| (f, 0)).collect();
        while let Some((dir, depth)) = stack.pop() {
            let Ok(read) = fs::read_dir(&dir) else {
                continue;
            };
            let mut children: Vec<_> = read.flatten().collect();
            children.sort_by_key(|e| e.file_name());
            for entry in children {
                let Ok(ft) = entry.file_type() else { continue };
                // Symlinked dirs are skipped (cycles); symlinked files are not followed either.
                if ft.is_dir() {
                    if depth < MAX_SCAN_DEPTH {
                        stack.push((entry.path(), depth + 1));
                    }
                } else if ft.is_file() {
                    if index.files_scanned >= MAX_SCAN_FILES {
                        index.truncated = true;
                        return index;
                    }
                    if let Ok(meta) = entry.metadata() {
                        index.files_scanned += 1;
                        index
                            .by_size
                            .entry(meta.len())
                            .or_default()
                            .push(entry.path());
                    }
                }
            }
        }
        index
    }

    /// Files of exactly `size` bytes, in stable path order.
    pub fn candidates(&self, size: u64) -> Vec<&Path> {
        let mut v: Vec<&Path> = self
            .by_size
            .get(&size)
            .map(|p| p.iter().map(PathBuf::as_path).collect())
            .unwrap_or_default();
        v.sort();
        v
    }
}

/// Hash cache shared across lookups so a candidate is read at most once.
#[derive(Default)]
struct HashCache(HashMap<PathBuf, Option<SourceId>>);

impl HashCache {
    fn hash(&mut self, path: &Path) -> Option<SourceId> {
        self.0
            .entry(path.to_path_buf())
            .or_insert_with(|| hash_file(path).ok().map(|(id, _)| id))
            .clone()
    }
}

/// Files in `index` whose size and BLAKE3 equal `record`, sorted by path.
fn find_matches(index: &FolderIndex, record: &SourceRecord, cache: &mut HashCache) -> Vec<PathBuf> {
    index
        .candidates(record.size)
        .into_iter()
        .filter(|p| cache.hash(p).as_ref() == Some(&record.id))
        .map(Path::to_path_buf)
        .collect()
}

fn check_one(project: &Project, record: &SourceRecord) -> SourceCheck {
    let path = project.source_path(record);
    let mut check = SourceCheck {
        source_id: record.id.to_string(),
        name: record.name.clone(),
        mode: record.mode,
        path: path.display().to_string(),
        expected_size: record.size,
        actual_size: None,
        actual_blake3: None,
        status: SourceStatus::Missing,
        found_at: None,
        error: None,
    };
    if !path.exists() {
        return check;
    }
    check.actual_size = fs::metadata(&path).ok().map(|m| m.len());
    // Size prefilter: a different length can never hash to the same id.
    if let Some(size) = check.actual_size {
        if size != record.size {
            check.status = SourceStatus::Mismatch;
            return check;
        }
    }
    match hash_file(&path) {
        Ok((id, _)) => {
            check.status = if id == record.id {
                SourceStatus::Ok
            } else {
                SourceStatus::Mismatch
            };
            check.actual_blake3 = Some(id.to_string());
        }
        Err(e) => {
            check.status = SourceStatus::Unreadable;
            check.error = Some(e.to_string());
        }
    }
    check
}

/// Verifies every registered source by BLAKE3. When `search_folders` is given,
/// sources that are missing, changed or unreadable are looked up there and a
/// verified location is reported in `found_at` (missing ones become `Moved`).
/// Never modifies the project.
pub fn verify_sources(
    project: &Project,
    search_folders: &[PathBuf],
    mut on_progress: impl FnMut(VerifyProgress),
) -> Vec<SourceCheck> {
    let total = project.meta.sources.len();
    let mut checks = Vec::with_capacity(total);
    for (i, record) in project.meta.sources.iter().enumerate() {
        checks.push(check_one(project, record));
        on_progress(VerifyProgress {
            completed: i + 1,
            total,
        });
    }
    if !search_folders.is_empty() && checks.iter().any(|c| !c.is_ok()) {
        let index = FolderIndex::scan(search_folders);
        let mut cache = HashCache::default();
        for (check, record) in checks.iter_mut().zip(&project.meta.sources) {
            if check.is_ok() {
                continue;
            }
            if let Some(found) = find_matches(&index, record, &mut cache).first() {
                check.found_at = Some(found.display().to_string());
                if check.status == SourceStatus::Missing {
                    check.status = SourceStatus::Moved;
                }
            }
        }
    }
    checks
}

/// A verified relink candidate for one unhealthy source.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RelinkProposal {
    pub source_id: String,
    pub name: String,
    /// Every distinct file with identical bytes; the first is the proposed target.
    pub matches: Vec<String>,
}

/// Searches `folders` for replacements of every source that is not `Ok`.
/// Sources with no verified match are omitted.
pub fn plan_relink(project: &Project, folders: &[PathBuf]) -> Vec<RelinkProposal> {
    let unhealthy: Vec<&SourceRecord> = project
        .meta
        .sources
        .iter()
        .filter(|r| !check_one(project, r).is_ok())
        .collect();
    if unhealthy.is_empty() {
        return Vec::new();
    }
    let index = FolderIndex::scan(folders);
    let mut cache = HashCache::default();
    unhealthy
        .into_iter()
        .filter_map(|record| {
            let matches = find_matches(&index, record, &mut cache);
            (!matches.is_empty()).then(|| RelinkProposal {
                source_id: record.id.to_string(),
                name: record.name.clone(),
                matches: matches.iter().map(|p| p.display().to_string()).collect(),
            })
        })
        .collect()
}

/// One append-only entry for a relink attempt, applied or not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RelinkRecord {
    /// RFC 3339 UTC.
    pub ts: String,
    pub source_id: String,
    pub requested_path: String,
    pub canonical_path: String,
    pub expected_blake3: String,
    pub actual_blake3: Option<String>,
    pub matches: bool,
    pub applied: bool,
    /// `manual` or `search`.
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

fn append_history(dir: &Path, record: &RelinkRecord) -> Result<(), ProjectError> {
    let path = dir.join(RELINK_HISTORY_FILE);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| ProjectError::io(format!("creating {}", parent.display()), e))?;
    }
    let mut line = serde_json::to_string(record).expect("relink record serializes");
    line.push('\n');
    rightkit_fs::append_record(
        &path,
        line.as_bytes(),
        rightkit_fs::AppendOptions::default(),
    )
    .map(|_| ())
    .map_err(|e| ProjectError::io(format!("writing {}", path.display()), e.into()))
}

/// Repoints one registered source at `new_path`, only when that file's BLAKE3
/// equals the registered id. A match saves the project (the source becomes a
/// reference to the absolute path); a mismatch changes nothing. Both are
/// recorded in the relink history. Needs a project opened for writing.
pub fn relink_source(
    project: &mut Project,
    source_id: &str,
    new_path: &Path,
    method: &str,
    now: DateTime<Utc>,
) -> Result<RelinkRecord, ProjectError> {
    let id = SourceId::new(source_id)
        .map_err(|_| ProjectError::BadInput(format!("not a source id: {source_id}")))?;
    let index = project
        .meta
        .sources
        .iter()
        .position(|s| s.id == id)
        .ok_or_else(|| ProjectError::BadInput(format!("no registered source {source_id}")))?;
    let canonical = fs::canonicalize(new_path)
        .map_err(|e| ProjectError::io(format!("resolving {}", new_path.display()), e))?;
    if !canonical.is_file() {
        return Err(ProjectError::BadInput(format!(
            "{} is not a file",
            canonical.display()
        )));
    }
    let (actual, size) = hash_file(&canonical)?;
    let expected = &project.meta.sources[index];
    let matches = actual == expected.id && size == expected.size;
    let record = RelinkRecord {
        ts: now.to_rfc3339_opts(SecondsFormat::Secs, true),
        source_id: source_id.to_string(),
        requested_path: new_path.display().to_string(),
        canonical_path: canonical.display().to_string(),
        expected_blake3: expected.id.to_string(),
        actual_blake3: Some(actual.to_string()),
        matches,
        applied: matches,
        method: method.to_string(),
        reason: (!matches).then(|| "content_mismatch".to_string()),
    };
    if matches {
        let entry = &mut project.meta.sources[index];
        entry.mode = SourceMode::Reference;
        entry.path = canonical.display().to_string();
        project.save_meta()?;
    }
    append_history(&project.dir, &record)?;
    Ok(record)
}

/// Finds replacements in `folders` and applies the first verified match for
/// each unhealthy source. Returns one record per applied relink.
pub fn relink_by_search(
    project: &mut Project,
    folders: &[PathBuf],
    now: DateTime<Utc>,
) -> Result<Vec<RelinkRecord>, ProjectError> {
    let proposals = plan_relink(project, folders);
    let mut applied = Vec::new();
    for p in proposals {
        applied.push(relink_source(
            project,
            &p.source_id,
            Path::new(&p.matches[0]),
            "search",
            now,
        )?);
    }
    Ok(applied)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::Access;
    use rightkit_timeline::Fps;

    #[test]
    fn only_identical_bytes_repoint_a_missing_source() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("p");
        Project::init(&dir, None, Fps { num: 30, den: 1 }).unwrap();
        let found = d.path().join("found");
        fs::create_dir(&found).unwrap();
        fs::write(found.join("same-size.mov"), b"PAYLOAD").unwrap();
        fs::write(found.join("moved.mov"), b"payload").unwrap();
        let (id, size) = hash_file(&found.join("moved.mov")).unwrap();

        let mut p = Project::open(&dir, Access::Write).unwrap();
        p.meta.sources.push(SourceRecord {
            id: id.clone(),
            name: "a.mov".into(),
            mode: SourceMode::Copy,
            path: "media/a.mov".into(),
            size,
            added: "2026-01-01T00:00:00Z".into(),
        });
        p.save_meta().unwrap();

        let wrong = relink_source(
            &mut p,
            id.as_str(),
            &found.join("same-size.mov"),
            "manual",
            Utc::now(),
        )
        .unwrap();
        assert!(!wrong.applied);
        assert_eq!(p.meta.sources[0].path, "media/a.mov");

        let applied = relink_by_search(&mut p, std::slice::from_ref(&found), Utc::now()).unwrap();
        assert_eq!(applied.len(), 1);
        assert_eq!(p.meta.sources[0].mode, SourceMode::Reference);
        assert!(verify_sources(&p, &[], |_| {})
            .iter()
            .all(SourceCheck::is_ok));
        let history = fs::read_to_string(dir.join(RELINK_HISTORY_FILE)).unwrap();
        assert_eq!(history.lines().count(), 2);
    }
}
