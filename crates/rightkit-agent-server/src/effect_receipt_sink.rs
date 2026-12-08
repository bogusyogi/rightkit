//! The durable sink of the tools' effect receipts, over the session store (EFX-2, rightkit#2106).
//!
//! `rightkit-agent-coding-tools` keeps the ledger and decides when a receipt is written (before
//! the effect, then again with its outcome). This file only maps a receipt to its row and back.
//! It is installed when the session store is attached and `host_options::durable_effect_receipts`
//! is on; with the option off nothing is installed and the ledger stays in memory.

use crate::api::SharedStorage;
use rightkit_agent_coding_tools::effect_receipt_store::{
    set_effect_receipt_sink, EffectReceipt, EffectReceiptSink, EffectResult,
};
use rightkit_agent_engine_storage::EffectReceiptStoreRow;
use std::path::PathBuf;
use std::sync::Arc;

const KIND_SUCCESS: &str = "success";
const KIND_ERROR: &str = "error";
const KIND_UNKNOWN: &str = "unknown";

struct StorageEffectReceiptSink {
    storage: SharedStorage,
}

fn to_row(session_id: &str, receipt: &EffectReceipt) -> Result<EffectReceiptStoreRow, String> {
    let paths: Vec<String> = receipt
        .paths
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    let (result_kind, result_error) = match &receipt.result {
        EffectResult::Success => (KIND_SUCCESS, None),
        EffectResult::Error(error) => (KIND_ERROR, Some(error.clone())),
        EffectResult::Unknown => (KIND_UNKNOWN, None),
    };
    Ok(EffectReceiptStoreRow {
        session_id: session_id.to_string(),
        id: i64::try_from(receipt.id).map_err(|_| "receipt id out of range".to_string())?,
        paths_json: serde_json::to_string(&paths).map_err(|error| error.to_string())?,
        summary: receipt.summary.clone(),
        result_kind: result_kind.to_string(),
        result_error,
        recorded_at_ns: receipt.recorded_at_ns.to_string(),
    })
}

/// A row whose kind this build does not know reads as unknown: never as a success.
fn from_row(row: EffectReceiptStoreRow) -> Result<EffectReceipt, String> {
    let paths: Vec<String> =
        serde_json::from_str(&row.paths_json).map_err(|error| error.to_string())?;
    let result = match row.result_kind.as_str() {
        KIND_SUCCESS => EffectResult::Success,
        KIND_ERROR => EffectResult::Error(row.result_error.unwrap_or_default()),
        _ => EffectResult::Unknown,
    };
    Ok(EffectReceipt {
        id: u64::try_from(row.id).map_err(|_| "receipt id out of range".to_string())?,
        paths: paths.into_iter().map(PathBuf::from).collect(),
        summary: row.summary,
        result,
        recorded_at_ns: row.recorded_at_ns.parse().unwrap_or(0),
    })
}

#[async_trait::async_trait]
impl EffectReceiptSink for StorageEffectReceiptSink {
    async fn append(
        &self,
        session_id: &str,
        receipt: &EffectReceipt,
        keep: usize,
    ) -> Result<(), String> {
        let row = to_row(session_id, receipt)?;
        let storage = self.storage.lock().await;
        storage
            .append_effect_receipt(&row, keep)
            .map_err(|error| error.to_string())
    }

    async fn load(&self, session_id: &str, limit: usize) -> Result<Vec<EffectReceipt>, String> {
        let rows = {
            let storage = self.storage.lock().await;
            storage
                .list_effect_receipts_for_session(session_id, limit)
                .map_err(|error| error.to_string())?
        };
        rows.into_iter().map(from_row).collect()
    }

    async fn retire(&self, session_id: &str) -> Result<(), String> {
        let storage = self.storage.lock().await;
        storage
            .delete_effect_receipts_for_session(session_id)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}

/// Install the sink over `storage` when the host turned durable receipts on. The first store
/// attached wins, as the tools crate's `set_effect_receipt_sink` has it.
pub(crate) fn install(storage: &SharedStorage) {
    if !crate::host_options::durable_effect_receipts() {
        return;
    }
    let _ = set_effect_receipt_sink(Arc::new(StorageEffectReceiptSink {
        storage: storage.clone(),
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receipt(result: EffectResult) -> EffectReceipt {
        EffectReceipt {
            id: 7,
            paths: vec![PathBuf::from("/w/a.rs"), PathBuf::from("/w/b.rs")],
            summary: "diff".into(),
            result,
            recorded_at_ns: 1_765_000_000_000_000_000,
        }
    }

    #[test]
    fn every_outcome_survives_the_row() {
        for result in [
            EffectResult::Success,
            EffectResult::Error("disk full".into()),
            EffectResult::Unknown,
        ] {
            let original = receipt(result);
            let row = to_row("s1", &original).expect("row");
            assert_eq!(row.session_id, "s1");
            assert_eq!(from_row(row).expect("receipt"), original);
        }
    }

    #[test]
    fn a_kind_this_build_does_not_know_reads_as_unknown() {
        let mut row = to_row("s1", &receipt(EffectResult::Success)).expect("row");
        row.result_kind = "something-newer".into();
        assert_eq!(
            from_row(row).expect("receipt").result,
            EffectResult::Unknown
        );
    }

    #[tokio::test]
    async fn a_receipt_begun_before_a_restart_is_read_back_unknown() {
        let dir = std::env::temp_dir().join(format!(
            "rk-efx2-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let db = dir.join("sessions.db");
        {
            let storage = rightkit_agent_engine_storage::Storage::open(&db).expect("open");
            let sink = StorageEffectReceiptSink {
                storage: SharedStorage::new(storage),
            };
            sink.append("s1", &receipt(EffectResult::Unknown), 500)
                .await
                .expect("begun");
            let mut second = receipt(EffectResult::Unknown);
            second.id = 8;
            sink.append("s1", &second, 500).await.expect("begun");
            // The first finishes; the process stops before the second does.
            sink.append("s1", &receipt(EffectResult::Success), 500)
                .await
                .expect("finished");
        }
        let storage = rightkit_agent_engine_storage::Storage::open(&db).expect("reopen");
        let sink = StorageEffectReceiptSink {
            storage: SharedStorage::new(storage),
        };
        let read = sink.load("s1", 500).await.expect("load");
        assert_eq!(read.len(), 2);
        assert_eq!(read[0].id, 7);
        assert_eq!(read[0].result, EffectResult::Success);
        assert_eq!(read[1].id, 8);
        assert_eq!(read[1].result, EffectResult::Unknown);
        sink.retire("s1").await.expect("retire");
        assert!(sink.load("s1", 500).await.expect("load").is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
