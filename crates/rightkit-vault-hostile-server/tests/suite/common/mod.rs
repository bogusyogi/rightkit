//! Honest devices for the attacks: real `SyncClient`s, paired the way the app pairs them. Made-up data only.

use rightkit_vault_hostile_server::HostileServer;
use rightkit_vault_sync::{Config, DeviceKeys, NewDeviceSession, Result, SyncClient, SyncReport};

pub const ACCOUNT: &str = "acct_made_up";
pub const COLLECTION: &str = "personal";
pub const KEY: [u8; 32] = [7; 32];

/// Keys from a seed number, so that a "restarted" device can be given the same keys again.
pub fn keys(seed: u8) -> Result<DeviceKeys> {
    DeviceKeys::from_seeds(&[seed; 32], &[seed.wrapping_add(100); 32])
}

/// A sync pass far enough after the last one that no backoff defers it.
pub fn sync(client: &mut SyncClient, server: &HostileServer) -> Result<SyncReport> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NOW: AtomicU64 = AtomicU64::new(0);
    client.sync(server, NOW.fetch_add(10_000_000, Ordering::Relaxed))
}

/// The first device of an account, synced, with one registered collection.
pub fn first(server: &HostileServer) -> Result<SyncClient> {
    let mut a = SyncClient::create(ACCOUNT, keys(1)?, Config::default())?;
    a.register_collection(COLLECTION, &KEY)?;
    sync(&mut a, server)?;
    Ok(a)
}

/// Pair a new device with seed `seed` to `approver`, both synced.
pub fn join(approver: &mut SyncClient, seed: u8, server: &HostileServer) -> Result<SyncClient> {
    let new_keys = keys(seed)?;
    let (mut new, request) = NewDeviceSession::start(&new_keys, ACCOUNT)?;
    let (mut approval, offer) = approver.begin_pairing(&request)?;
    let (reveal, shown_on_new) = new.receive_offer(&offer)?;
    let shown_on_approver = approval.receive_reveal(&reveal)?;
    approval.confirm_code(&shown_on_new)?;
    new.confirm_code(&shown_on_approver)?;
    let root = new.root()?.clone();
    let draft = approver.draft_enrollment(&approval)?;
    let signature = new.countersign(&new_keys, &draft)?;
    let enrolled = approver.finish_enrollment(draft, signature)?;
    approver.grant_keys(&enrolled.device)?;
    sync(approver, server)?;
    let mut client = SyncClient::join(ACCOUNT, new_keys, root, Config::default())?;
    sync(&mut client, server)?;
    Ok(client)
}
