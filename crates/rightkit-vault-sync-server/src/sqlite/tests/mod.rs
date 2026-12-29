mod part_1;
mod part_2;

use super::*;
use crate::service::{block_on, LogOutcome, ServiceConfig, SyncService};
use rightkit_vault_sync::{DeviceKeys, OpDraft, OpKind, PushItem, RosterEntry, SignedOp};
use std::collections::BTreeSet;
struct TempDbDir(PathBuf);

impl TempDbDir {
    fn new(label: &str) -> core::result::Result<Self, Box<dyn std::error::Error>> {
        let suffix = rightkit_vault_sync::random_id("")?;
        let dir = std::env::temp_dir().join(format!(
            "rk-sync-sqlite-{label}-{}-{suffix}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }

    fn db_path(&self) -> PathBuf {
        self.0.join("sync.db")
    }
}

impl Drop for TempDbDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
