//! Native metadata facts: generic reasons for missing fields, hard-link and directory identity,
//! volume identity and UUID rendering. Real files live in a unique temp folder.

use rightkit_disk_cleanup::{
    ByteSource, EntryKind, FileIdentity, FileMetadata, FilesystemProvider, FsError, ScanOptions,
    SnapshotState, StdFilesystemProvider, VolumeIdentity, VolumeUsage, scan_with_provider,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Default)]
struct Synthetic {
    meta: BTreeMap<PathBuf, FileMetadata>,
}

fn p(s: &str) -> PathBuf {
    PathBuf::from(s)
}

fn meta(kind: EntryKind, volume: &str, id: Option<&str>, size: Option<u64>) -> FileMetadata {
    let v = VolumeIdentity::new(volume);
    FileMetadata {
        kind,
        volume: v.clone(),
        logical_size: size,
        allocation_size: size,
        file_id: id.map(|id| FileIdentity {
            volume: v.clone(),
            id: id.into(),
        }),
        clone_id: None,
        created_at: None,
        modified_at: None,
        is_placeholder: false,
        metadata_complete: true,
    }
}

impl FilesystemProvider for Synthetic {
    fn inspect(&self, path: &Path) -> Result<FileMetadata, FsError> {
        self.meta
            .get(path)
            .cloned()
            .ok_or_else(|| FsError::new("missing"))
    }
    fn children(&self, _path: &Path) -> Result<Vec<PathBuf>, FsError> {
        Ok(Vec::new())
    }
    fn volume_usage(&self, volume: &VolumeIdentity) -> Result<VolumeUsage, FsError> {
        Ok(VolumeUsage {
            volume: volume.clone(),
            total_bytes: None,
            used_bytes: None,
            available_bytes: None,
            purgeable_bytes: None,
            snapshots: SnapshotState::Unknown,
        })
    }
}

fn has(reasons: &[String], needle: &str) -> bool {
    reasons.iter().any(|r| r.contains(needle))
}

struct Temp(PathBuf);
impl Temp {
    fn new(name: &str) -> Self {
        // macOS temp paths may include /var -> /private/var.
        let base = fs::canonicalize(std::env::temp_dir()).unwrap();
        let root = base.join(format!(
            "rightkit-platform-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn missing_fields_without_provider_reasons_get_generic_reasons() {
    let mut s = Synthetic::default();
    s.meta
        .insert(p("/"), meta(EntryKind::Directory, "v", Some("1"), Some(0)));
    s.meta
        .insert(p("/f"), meta(EntryKind::File, "v", None, None));
    let report = scan_with_provider(&s, &[p("/f")], &ScanOptions::default());
    assert!(has(
        &report.incomplete_reasons,
        "allocation size unavailable"
    ));
    assert!(has(&report.incomplete_reasons, "file id unavailable"));
}

#[test]
fn hard_link_shares_file_id_and_directory_has_one() {
    let temp = Temp::new("ids");
    let a = temp.0.join("a");
    fs::write(&a, b"x").unwrap();
    let b = temp.0.join("b");
    fs::hard_link(&a, &b).unwrap();
    let provider = StdFilesystemProvider;
    let ma = provider.inspect(&a).unwrap();
    let mb = provider.inspect(&b).unwrap();
    assert!(ma.file_id.is_some());
    assert_eq!(ma.file_id, mb.file_id);
    let md = provider.inspect(&temp.0).unwrap();
    assert_eq!(md.kind, EntryKind::Directory);
    assert!(md.file_id.is_some());
    assert_ne!(md.file_id, ma.file_id);
    assert_eq!(ma.volume, md.volume);
    assert!(ma.allocation_size.is_some());
}

#[cfg(target_os = "macos")]
#[test]
fn macos_volume_identity_is_uuid_or_flagged_unstable() {
    let provider = StdFilesystemProvider;
    let (metadata, reasons) = provider.inspect_detailed(&std::env::temp_dir()).unwrap();
    if metadata.volume.id.starts_with("uuid:") {
        assert!(metadata.metadata_complete);
    } else {
        assert!(!metadata.metadata_complete);
        assert!(has(&reasons, "not stable"));
    }
}

#[test]
fn a_file_without_allocation_labels_the_allocated_total_partial() {
    let mut s = Synthetic::default();
    s.meta
        .insert(p("/"), meta(EntryKind::Directory, "v", Some("1"), Some(0)));
    s.meta
        .insert(p("/f"), meta(EntryKind::File, "v", Some("2"), Some(8)));
    let mut unknown = meta(EntryKind::File, "v", Some("3"), Some(8));
    unknown.allocation_size = None;
    s.meta.insert(p("/g"), unknown);
    let labels = |path| {
        scan_with_provider(&s, &[p(path)], &ScanOptions::default())
            .accounting
            .provenance
    };
    assert_eq!(labels("/f").logical, ByteSource::FileLength);
    assert_eq!(labels("/f").allocated, ByteSource::FilesystemAllocation);
    assert_eq!(
        labels("/g").allocated,
        ByteSource::PartialFilesystemAllocation
    );
}
