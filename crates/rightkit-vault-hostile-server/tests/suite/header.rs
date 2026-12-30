//! The vault header another device wrote (a new password, a new root key) arrives through the server. It can hold a
//! record back, offer an old one, or write its own. Real devices and vaults; made-up data only.

use crate::common::{first, join, keys, sync, ACCOUNT};
use rightkit_password_vault::{KdfParams, Vault};
use rightkit_vault_hostile_server::HostileServer;
use rightkit_vault_sync::header_sync::{published, SignedHeader};
use rightkit_vault_sync::{Error, Result, SyncClient};

const OLD: &str = "made-up passphrase for tests 42";
const NEW: &str = "another made-up passphrase 77";
const NEWER: &str = "a third made-up passphrase 913";

fn made<E>(_: E) -> Error {
    Error::BadKey
}

struct Device {
    sync: SyncClient,
    vault: Vault,
}

/// Two member devices, each with its copy of one vault, unlocked.
fn pair() -> Result<(HostileServer, Device, Device)> {
    let server = HostileServer::default();
    let mut a = first(&server)?;
    let b = join(&mut a, 2, &server)?;
    sync(&mut a, &server)?;
    let vault = Vault::create_in_memory_for_account(ACCOUNT, OLD, "Personal", KdfParams::minimum())
        .map_err(made)?;
    let mut copy = Vault::open_from_bytes(&vault.to_bytes().map_err(made)?).map_err(made)?;
    copy.unlock(OLD).map_err(made)?;
    Ok((
        server,
        Device { sync: a, vault },
        Device {
            sync: b,
            vault: copy,
        },
    ))
}

impl Device {
    /// Publish this device's header over `current`.
    fn publish(&mut self, current: Option<&SignedHeader>) -> Result<SignedHeader> {
        let record = self
            .sync
            .sync_header(&mut self.vault, current)?
            .publish
            .ok_or(Error::BadKey)?;
        published(&mut self.vault, &record)?;
        Ok(record)
    }

    fn change_password(&mut self, from: &str, to: &str) -> Result<()> {
        self.vault.change_password(from, to).map_err(made)?;
        Ok(())
    }

    fn opens_with(&self, password: &str) -> bool {
        self.vault
            .to_bytes()
            .and_then(|bytes| Vault::open_from_bytes(&bytes))
            .is_ok_and(|mut copy| copy.unlock(password).is_ok())
    }
}

#[test]
fn an_older_header_is_never_taken() -> Result<()> {
    let (_server, mut a, mut b) = pair()?;
    let one = a.publish(None)?;
    b.sync.sync_header(&mut b.vault, Some(&one))?;
    a.change_password(OLD, NEW)?;
    let two = a.publish(Some(&one))?;
    assert!(b.sync.sync_header(&mut b.vault, Some(&two))?.adopted);

    let found = b.sync.sync_header(&mut b.vault, Some(&one))?;
    assert!(!found.adopted);
    assert!(b.opens_with(NEW) && !b.opens_with(OLD));
    // And it puts the current one back over the old, at the version it has: a higher one would let a device the
    // server kept in the dark pass its own old header off as new.
    assert!(found.publish.is_some_and(|r| r.version == two.version));
    Ok(())
}

/// A version says nothing by itself: an old record relabelled as new no longer matches its signature.
#[test]
fn an_altered_record_is_refused() -> Result<()> {
    let (_server, mut a, mut b) = pair()?;
    let one = a.publish(None)?;
    let stranger = keys(66)?;
    let edits: [fn(&mut SignedHeader); 4] = [
        |r| r.version += 100,
        |r| r.account = "acct_somebody_else".into(),
        |r| r.suite = 1,
        |r| r.roots.clear(),
    ];
    for (at, edit) in edits.iter().enumerate() {
        let mut record = one.clone();
        edit(&mut record);
        assert!(
            b.sync.sync_header(&mut b.vault, Some(&record)).is_err(),
            "edit {at}"
        );
    }
    let mut record = one.clone();
    record.signer = stranger.id().clone();
    assert!(b.sync.sync_header(&mut b.vault, Some(&record)).is_err());
    assert!(b.opens_with(OLD));
    Ok(())
}

/// The server makes a header of its own, with a password it knows, and signs it with a key of its own: in its own
/// name, and in a member's.
#[test]
fn a_header_signed_by_a_non_member_is_refused() -> Result<()> {
    let (server, a, mut b) = pair()?;
    let _ = server;
    let mut invented = SyncClient::create(ACCOUNT, keys(66)?, Default::default())?;
    let mut theirs =
        Vault::create_in_memory_for_account(ACCOUNT, NEW, "Personal", KdfParams::minimum())
            .map_err(made)?;
    let mut record = invented
        .sync_header(&mut theirs, None)?
        .publish
        .ok_or(Error::BadKey)?;
    record.version = 50;
    assert!(matches!(
        b.sync.sync_header(&mut b.vault, Some(&record)),
        Err(Error::UnknownSigner)
    ));
    record.signer = a.sync.id().clone();
    assert!(b.sync.sync_header(&mut b.vault, Some(&record)).is_err());
    assert!(b.opens_with(OLD) && !b.opens_with(NEW));
    Ok(())
}

#[test]
fn a_header_signed_by_a_revoked_device_is_refused() -> Result<()> {
    let (server, mut a, mut b) = pair()?;
    // B writes a header, then is revoked. A, which has seen the revocation, is offered what B wrote.
    b.change_password(OLD, NEW)?;
    let from_b = b.publish(None)?;
    a.sync.revoke(b.sync.id())?;
    sync(&mut a.sync, &server)?;
    assert!(matches!(
        a.sync.sync_header(&mut a.vault, Some(&from_b)),
        Err(Error::UnknownSigner)
    ));
    assert!(a.opens_with(OLD) && !a.opens_with(NEW));
    Ok(())
}

/// A device that has taken no record yet, a newly joined one, is offered a genuine but superseded record.
#[test]
fn a_device_with_no_record_yet_does_not_go_back_to_an_older_password() -> Result<()> {
    let (_server, mut a, mut b) = pair()?;
    let one = a.publish(None)?;
    a.change_password(OLD, NEW)?;
    let two = a.publish(Some(&one))?;
    a.change_password(NEW, NEWER)?;
    let _three = a.publish(Some(&two))?;
    // B has the newest password (as if set up from the current header) and has taken no record, so it holds no
    // version to compare with. The server offers the second.
    b.change_password(OLD, NEWER)?;
    let _ = b.sync.sync_header(&mut b.vault, Some(&two));
    assert!(b.opens_with(NEWER), "B went back to an older password");
    Ok(())
}
