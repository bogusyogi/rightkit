//! A saved scan's rows for the rules, and a scan that leaves one directory out.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::model::*;
use crate::rules::{PathState, ScanEvidence, ScanMetadata};
use crate::scan::{ChildrenWithFiles, FilesystemProvider};

/// A provider that reads nothing at or under `excluded`.
pub struct ExcludingProvider<P> {
    pub inner: P,
    pub excluded: PathBuf,
}

impl<P: FilesystemProvider> ExcludingProvider<P> {
    fn is_excluded(&self, path: &Path) -> bool {
        path == self.excluded || path.starts_with(&self.excluded)
    }

    fn reject(&self, path: &Path) -> Result<(), FsError> {
        if self.is_excluded(path) {
            Err(FsError::new(format!(
                "excluded state directory: {}",
                path.display()
            )))
        } else {
            Ok(())
        }
    }
}

impl<P: FilesystemProvider> FilesystemProvider for ExcludingProvider<P> {
    fn begin_scan(&self) {
        self.inner.begin_scan();
    }

    fn inspect(&self, path: &Path) -> Result<FileMetadata, FsError> {
        self.reject(path)?;
        self.inner.inspect(path)
    }

    fn inspect_detailed(&self, path: &Path) -> Result<(FileMetadata, Vec<String>), FsError> {
        self.reject(path)?;
        self.inner.inspect_detailed(path)
    }

    fn children(&self, path: &Path) -> Result<Vec<PathBuf>, FsError> {
        self.reject(path)?;
        Ok(self
            .inner
            .children(path)?
            .into_iter()
            .filter(|child| !self.is_excluded(child))
            .collect())
    }

    fn children_bounded(&self, path: &Path, limit: usize) -> Result<(Vec<PathBuf>, bool), FsError> {
        self.reject(path)?;
        let (children, truncated) = self.inner.children_bounded(path, limit)?;
        Ok((
            children
                .into_iter()
                .filter(|child| !self.is_excluded(child))
                .collect(),
            truncated,
        ))
    }

    fn children_with_files(&self, path: &Path, limit: usize) -> Result<ChildrenWithFiles, FsError> {
        self.reject(path)?;
        let (children, truncated) = self.inner.children_with_files(path, limit)?;
        Ok((
            children
                .into_iter()
                .filter(|(child, _)| !self.is_excluded(child))
                .collect(),
            truncated,
        ))
    }

    fn volume_usage(&self, volume: &VolumeIdentity) -> Result<VolumeUsage, FsError> {
        self.inner.volume_usage(volume)
    }
}

/// Records on a report that `excluded` was left out, so nothing is claimed about reclaim.
pub fn mark_excluded(report: &mut ScanReport, excluded: &Path) {
    report.accounting.incomplete = true;
    let reason = format!(
        "excluded state directory not scanned: {}",
        excluded.display()
    );
    report.incomplete_reasons.push(reason.clone());
    report.accounting.reclaim.upper_bytes = None;
    report.accounting.reclaim.state = Some(ReclaimState::Unknown);
    report.accounting.provenance.reclaim = ByteSource::Unknown;
    report.accounting.reclaim.reasons.push(reason);
    for folder in &mut report.folders {
        folder.incomplete = true;
    }
}

/// One rules row per entry, with each directory's totals summed from what is below it.
/// Attributed bytes stay unknown when the scan is incomplete or skipped a link.
pub fn scan_metadata(report: &ScanReport, chrome_running: bool) -> Vec<ScanMetadata> {
    let mut totals = BTreeMap::<PathBuf, (u64, u64)>::new();
    for entry in &report.entries {
        for ancestor in entry.path.ancestors() {
            let total = totals.entry(ancestor.to_path_buf()).or_default();
            total.0 = total.0.saturating_add(entry.logical_bytes);
            total.1 = total.1.saturating_add(entry.attributed_allocation_bytes);
        }
    }
    report
        .entries
        .iter()
        .map(|entry| {
            let (logical, allocation) = totals.get(&entry.path).copied().unwrap_or_default();
            ScanMetadata {
                path: entry.path.to_string_lossy().into_owned(),
                volume_id: Some(entry.metadata.volume.id.clone()),
                volume_mounted: Some(true),
                path_state: PathState::Present,
                logical_bytes: Some(logical),
                attributed_bytes: if report.accounting.incomplete
                    || !report.skipped_links.is_empty()
                {
                    None
                } else {
                    Some(allocation)
                },
                evidence: ScanEvidence {
                    inspection_complete: Some(
                        !report.accounting.incomplete
                            && report.skipped_links.is_empty()
                            && entry.metadata.metadata_complete,
                    ),
                    cloud_placeholder: Some(entry.metadata.is_placeholder),
                    chrome_family_running: if chrome_running { Some(true) } else { None },
                    ..Default::default()
                },
                ..Default::default()
            }
        })
        .collect()
}
