use super::{shadow_namespace, Config, OwnerHost, Secret, Store, SHADOW_CURRENT, SHADOW_PENDING};
use rightkit_credentials::macos::AccessProof;

/// Whether `cur` and `pending`, the two slots every order reads, are absent or proven readable
/// by this app only. `false` on any failure to prove, including a missing team identity.
pub(super) fn established(host: &OwnerHost) -> bool {
    let Some(app) = host.snapshot_store.mac_app else {
        return false;
    };
    let Ok(ns) = shadow_namespace(&host.snapshot_store) else {
        return false;
    };
    let store = Store::open(Config::new(ns));
    [SHADOW_CURRENT, SHADOW_PENDING].iter().all(|account| {
        matches!(
            store.access_admits_only_self(account, app.team_id),
            Ok(AccessProof::Absent | AccessProof::SelfOnly)
        )
    })
}

/// Reads `account` only from a slot that is absent or proven self-only; the proof is made again
/// after the read when a value came back, so a slot that appeared or was replaced in between
/// is never trusted. The value of a slot that fails the second proof is dropped (zeroized).
pub(super) fn get(store: &Store, team_id: &str, account: &str) -> Result<Option<Secret>, ()> {
    match store.access_admits_only_self(account, team_id) {
        Ok(AccessProof::Absent | AccessProof::SelfOnly) => {}
        _ => return Err(()),
    }
    let value = store.get(account).map_err(|_| ())?;
    if value.is_some()
        && !matches!(
            store.access_admits_only_self(account, team_id),
            Ok(AccessProof::SelfOnly)
        )
    {
        return Err(());
    }
    Ok(value)
}

/// The crate's isolated write: creates the slot with an access that trusts only this process, or
/// updates a slot already proven self-only, and refuses any other present slot.
pub(super) fn set(store: &Store, team_id: &str, account: &str, value: &Secret) -> Result<(), ()> {
    store.set_isolated(account, value, team_id).map_err(|_| ())
}
