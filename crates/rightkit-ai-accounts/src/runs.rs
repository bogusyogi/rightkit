//! The multi-step account operations a command runs: listing with a bounded wait, the automatic
//! sync and the sync that also reaches the other accounts' folders.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::desktop;
use crate::sync::{self, SyncError};

fn finished<T>(work: JoinHandle<T>, deadline: Instant) -> Option<T> {
    rightkit_wait::named("Claude Desktop accounts").poll_until(
        deadline,
        Duration::from_millis(20),
        || work.is_finished().then_some(()),
    )?;
    work.join().ok()
}

/// The accounts in `root` and the running instances, each read for at most `wait`. No accounts
/// (`Ok(None)`) means they were not read in time.
pub fn accounts_within(
    root: Result<PathBuf, SyncError>,
    wait: Duration,
) -> (
    Result<Option<Vec<sync::AccountInfo>>, SyncError>,
    Option<Value>,
) {
    let deadline = Instant::now() + wait;
    let scan = thread::spawn(desktop::scan);
    let read = root.map(|r| thread::spawn(move || sync::accounts(&r)));
    let found = finished(scan, deadline);
    let accounts = read.and_then(|work| finished(work, deadline).transpose());
    (accounts, found)
}

/// Syncs what the registry includes while Claude is closed, then points the moved chats at their
/// transcripts; the second value is how many were repointed.
pub fn auto(
    root: &Path,
    backups: &Path,
    registry: &Path,
) -> Result<(sync::AutoResult, usize), SyncError> {
    let ids = desktop::transcript_ids(root, &[]);
    let result = sync::auto_sync(
        root,
        backups,
        registry,
        &|| sync::claude_running_for(root),
        sync::now_ms(),
    )?;
    let repointed = if !result.claude_running && result.error.is_none() {
        desktop::repoint(root, &ids)
    } else {
        0
    };
    Ok((result, repointed))
}

/// Why [`apply`] stopped.
#[derive(Debug)]
pub enum ApplyFailure {
    Sync(SyncError),
    Scope(desktop::Fail),
}

/// Applies the sync of `root`. With `across` the account folders are part of it, under their lock;
/// without it they are reported as `skipped`. The second value describes what reached them.
pub fn apply(
    root: &Path,
    backups: &Path,
    only: &BTreeSet<String>,
    excluded: &BTreeSet<String>,
    across: bool,
    skipped: &str,
) -> Result<(sync::ApplyResult, Value), ApplyFailure> {
    let scope = if across {
        Some(desktop::slot_scope(root).map_err(ApplyFailure::Scope)?)
    } else {
        None
    };
    let targets = scope.as_ref().map_or(&[][..], |s| s.targets.as_slice());
    let ids = scope.is_some().then(|| desktop::transcript_ids(root, &[]));
    let result = sync::apply_scoped(
        root,
        backups,
        &|| false,
        sync::now_ms(),
        Some(only),
        targets,
        excluded,
    )
    .map_err(ApplyFailure::Sync)?;
    let repointed = ids.as_ref().map_or(0, |ids| desktop::repoint(root, ids));
    let reached = match &scope {
        Some(scope) => json!({
            "slots": result.across,
            "recovered": scope.recovered,
            "repointed": repointed,
        }),
        None => json!({ "slots": [], "skipped": skipped }),
    };
    Ok((result, reached))
}
