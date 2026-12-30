//! Log compaction, run when a push would pass the storage cap (S12).
//!
//! A superseded operation keeps its signed metadata, so the hash chain still verifies from the first
//! entry, and loses its ciphertext. Nothing is dropped until every active device has (a) told the
//! server its client accepts such a row and (b) confirmed by checkpoint that it holds the log past it.

use super::*;
use crate::compaction::{superseded, LogMeta};

const META_PAGE: usize = 5_000;
/// With [`META_PAGE`], bounds the statements one request spends here. A longer log is compacted over
/// its first `META_PAGE * MAX_META_PAGES` rows only.
const MAX_META_PAGES: usize = 8;

impl<S: SyncStore, V: Ed25519Verifier, B: BlobStore> SyncService<S, V, B> {
    /// Drop the ciphertext of every superseded operation that may be dropped now. `false` when
    /// nothing may be dropped yet.
    pub async fn compact_log(&self, scope: &Scope) -> Result<bool> {
        let Some(roster) = self.store.load_roster(scope).await? else {
            return Ok(false);
        };
        let readers = self.store.load_log_readers(scope).await?;
        if !syncing_devices(&roster)
            .iter()
            .all(|id| readers.contains(id))
        {
            return Ok(false);
        }
        let safe = self.log_safe_point(scope).await?;
        let mut rows: Vec<LogMeta> = Vec::new();
        let mut after = 0u64;
        for _ in 0..MAX_META_PAGES {
            if after >= safe {
                break;
            }
            let page = self
                .store
                .load_log_meta(scope, after, safe, META_PAGE)
                .await?;
            let Some(last) = page.last() else {
                break;
            };
            after = last.seq;
            rows.extend(page);
        }
        let replaced = superseded(&rows, |device, seq| {
            roster.author_fault(device, seq).is_some()
        });
        for chunk in replaced.chunks(META_PAGE) {
            self.store.compact_log_rows(scope, chunk).await?;
        }
        Ok(!replaced.is_empty())
    }
}
