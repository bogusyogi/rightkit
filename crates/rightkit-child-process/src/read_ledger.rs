//! Bytes read per named reader, reported against the process's total with the rest as `other`.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::process_usage;

/// A counter for each of the caller's readers. `names` are the report's field names.
pub struct ReadLedger<const N: usize> {
    names: [&'static str; N],
    bytes: [AtomicU64; N],
}

impl<const N: usize> ReadLedger<N> {
    pub const fn new(names: [&'static str; N]) -> Self {
        Self {
            names,
            bytes: [const { AtomicU64::new(0) }; N],
        }
    }

    /// Counts `bytes` for the reader at index `reader` of `names`; an index past them counts
    /// nothing.
    pub fn add(&self, reader: usize, bytes: u64) {
        if let Some(counter) = self.bytes.get(reader) {
            counter.fetch_add(bytes, Ordering::Relaxed);
        }
    }

    /// Logs `disk_read` with `read_kb`, each reader's kilobytes and `other_kb`; nothing when the
    /// system reports no total, and `disk_read_unknown` when the total cannot be read.
    pub fn log(&self, log: impl Fn(&str, &[(&str, &str)])) {
        let total = match process_usage() {
            Ok(usage) => usage.disk_read_bytes,
            Err(error) => {
                log(
                    "disk_read_unknown",
                    &[("reason", error.to_string().as_str())],
                );
                return;
            }
        };
        let Some(total) = total else {
            return;
        };
        let mut known = 0u64;
        let mut fields = vec![("read_kb", (total / 1024).to_string())];
        for (name, counter) in self.names.into_iter().zip(&self.bytes) {
            let bytes = counter.load(Ordering::Relaxed);
            known += bytes;
            fields.push((name, (bytes / 1024).to_string()));
        }
        fields.push(("other_kb", (total.saturating_sub(known) / 1024).to_string()));
        let fields: Vec<(&str, &str)> = fields
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        log("disk_read", &fields);
    }
}
