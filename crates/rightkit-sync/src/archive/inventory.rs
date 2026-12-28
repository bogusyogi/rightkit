//! Read-only inventory: it opens the listed files and nothing else.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{Read, Write};
use std::path::PathBuf;

use flate2::{write::GzEncoder, Compression};

use super::{hash_reader, io_error, PART_BYTES};
use crate::error::SyncResult;

const SAMPLE_BYTES: u64 = 1024 * 1024;
const SAMPLES_PER_PROVIDER: usize = 32;

/// One transcript file the host knows about.
#[derive(Debug, Clone)]
pub struct InventoryItem {
    pub provider: String,
    /// The authorization scope. Duplicates are never matched across scopes.
    pub scope: String,
    pub path: PathBuf,
    pub active: bool,
    pub pinned: bool,
    /// Fully imported into the index.
    pub imported: bool,
    pub modified_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Eligibility {
    Eligible,
    Active,
    NotImported,
}

impl InventoryItem {
    pub fn eligibility(&self) -> Eligibility {
        if self.active {
            Eligibility::Active
        } else if !self.imported {
            Eligibility::NotImported
        } else {
            Eligibility::Eligible
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProviderInventory {
    pub files: u64,
    pub unreadable: u64,
    pub raw_bytes: u64,
    pub duplicate_bytes: u64,
    /// Unique bytes of eligible files.
    pub eligible_bytes: u64,
    pub pinned_bytes: u64,
    /// Bytes of files modified at or after `growth_since_ms`.
    pub recent_bytes: u64,
    pub sampled_raw_bytes: u64,
    pub sampled_compressed_bytes: u64,
    /// Object writes an upload of the eligible files would need.
    pub expected_writes: u64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct InventoryReport {
    pub providers: BTreeMap<String, ProviderInventory>,
}

fn gzip_len(sample: &[u8]) -> SyncResult<u64> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(sample).map_err(io_error)?;
    Ok(encoder.finish().map_err(io_error)?.len() as u64)
}

/// Measure `items`. Sends nothing, writes nothing and deletes nothing. Compression is measured
/// on the first mebibyte of up to 32 unique files per provider, not extrapolated.
pub fn inventory(items: &[InventoryItem], growth_since_ms: i64) -> SyncResult<InventoryReport> {
    let mut report = InventoryReport::default();
    let mut seen = BTreeSet::new();
    let mut samples: BTreeMap<&str, usize> = BTreeMap::new();
    for item in items {
        let row = report.providers.entry(item.provider.clone()).or_default();
        row.files += 1;
        let Ok((len, sha256)) = File::open(&item.path)
            .map_err(io_error)
            .and_then(hash_reader)
        else {
            row.unreadable += 1;
            continue;
        };
        row.raw_bytes += len;
        if item.pinned {
            row.pinned_bytes += len;
        }
        if item.modified_ms >= growth_since_ms {
            row.recent_bytes += len;
        }
        if !seen.insert((item.provider.as_str(), item.scope.as_str(), sha256)) {
            row.duplicate_bytes += len;
            continue;
        }
        if item.eligibility() == Eligibility::Eligible {
            row.eligible_bytes += len;
            row.expected_writes += len.div_ceil(PART_BYTES as u64) + 1;
        }
        let taken = samples.entry(item.provider.as_str()).or_default();
        if *taken < SAMPLES_PER_PROVIDER {
            let mut sample = Vec::new();
            File::open(&item.path)
                .map_err(io_error)?
                .take(SAMPLE_BYTES)
                .read_to_end(&mut sample)
                .map_err(io_error)?;
            row.sampled_raw_bytes += sample.len() as u64;
            row.sampled_compressed_bytes += gzip_len(&sample)?;
            *taken += 1;
        }
    }
    Ok(report)
}
