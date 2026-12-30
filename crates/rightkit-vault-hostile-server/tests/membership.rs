//! Forged tombstones, substituted keys and replayed enrolments.

mod common;

use common::{first, join, keys, sync, ACCOUNT, COLLECTION};
use rightkit_vault_hostile_server::HostileServer;
use rightkit_vault_sync::{
    enroll_with_sign_in, sign_in_device_keys, Error, NewDeviceSession, OpDraft, OpKind,
    PairingProof, Refusal, Result, SignedOp, SyncClient, SUITE_HYBRID,
};

/// Whether the client holds the item and it is not deleted.
fn alive(client: &SyncClient, item: &str) -> bool {
    client
        .item(COLLECTION, item)
        .is_some_and(|view| !view.is_deleted())
}

/// Two synced devices and one item they both hold.
fn pair() -> Result<(HostileServer, SyncClient, SyncClient)> {
    let server = HostileServer::default();
    let mut a = first(&server)?;
    let mut b = join(&mut a, 2, &server)?;
    a.put(COLLECTION, "kept", b"made-up sealed bytes".to_vec())?;
    sync(&mut a, &server)?;
    sync(&mut b, &server)?;
    Ok((server, a, b))
}

fn tombstone(signer: u8, over: &SignedOp, counter: u64) -> Result<SignedOp> {
    SignedOp::create(
        &keys(signer)?,
        OpDraft {
            account: ACCOUNT,
            counter,
            collection: COLLECTION,
            item: "kept",
            parents: vec![over.revision.clone()],
            kind: OpKind::Delete,
            key_epoch: 1,
            roster_seq: 2,
            ciphertext: Vec::new(),
        },
    )
}

fn refused_as(client: &SyncClient, reason: Refusal) -> bool {
    client.refused().iter().any(|(_, r)| *r == reason)
}

#[test]
fn a_tombstone_signed_by_the_server_is_refused() -> Result<()> {
    let (server, _a, mut b) = pair()?;
    let real = server.stored().ops[0].op.clone();
    server.stored().inject(tombstone(66, &real, 1)?);
    sync(&mut b, &server)?;
    assert!(refused_as(&b, Refusal::UnknownDevice));
    assert!(alive(&b, "kept"));
    Ok(())
}

/// Right in every way but the signature: the server can build the bytes a device would sign, and cannot sign them.
#[test]
fn a_tombstone_in_an_enrolled_devices_name_is_refused() -> Result<()> {
    let (server, _a, mut b) = pair()?;
    let real = server.stored().ops[0].op.clone();
    let mut forged = tombstone(1, &real, 9)?;
    if let Some(byte) = forged.signature.first_mut() {
        *byte ^= 1;
    }
    server.stored().inject(forged);
    sync(&mut b, &server)?;
    assert!(alive(&b, "kept"));
    assert!(refused_as(&b, Refusal::BadSignature));
    Ok(())
}

#[test]
fn a_real_write_turned_into_a_delete_is_refused() -> Result<()> {
    let (server, a, _b) = pair()?;
    server.stored().ops[0].op.kind = OpKind::Delete;
    server.stored().checkpoints.clear();
    let root = a.roster().root().clone();
    let mut fresh = SyncClient::join(ACCOUNT, keys(2)?, root, Default::default())?;
    let pass = sync(&mut fresh, &server);
    assert!(pass.is_err() || !fresh.refused().is_empty());
    assert!(!fresh
        .item(COLLECTION, "kept")
        .is_some_and(|view| view.is_deleted()));
    Ok(())
}

#[test]
fn a_revoked_device_cannot_delete() -> Result<()> {
    let (server, mut a, b) = pair()?;
    a.revoke(b.id())?;
    sync(&mut a, &server)?;
    let real = server.stored().ops[0].op.clone();
    server.stored().inject(tombstone(2, &real, 1)?);
    sync(&mut a, &server)?;
    assert!(refused_as(&a, Refusal::AfterRevocation));
    assert!(alive(&a, "kept"));
    Ok(())
}

#[test]
fn a_replayed_enrolment_does_not_bring_a_revoked_device_back() -> Result<()> {
    let (server, mut a, b) = pair()?;
    let enrolment = server.stored().roster[1].clone();
    a.revoke(b.id())?;
    sync(&mut a, &server)?;

    // As it was: an old sequence number, which is never read again. Renumbered: the signature no longer holds.
    let mut again = enrolment.clone();
    server.stored().roster.push(enrolment);
    sync(&mut a, &server)?;
    assert!(a
        .roster()
        .device(b.id())
        .is_some_and(|d| d.revoked.is_some()));

    again.seq = a.roster().head_seq() + 1;
    again.prev_hash = a.roster().head_hash();
    server.stored().roster.truncate(3);
    server.stored().roster.push(again);
    assert!(sync(&mut a, &server).is_err());
    assert!(a
        .roster()
        .device(b.id())
        .is_some_and(|d| d.revoked.is_some()));
    Ok(())
}

#[test]
fn keys_swapped_in_the_device_list_are_refused() -> Result<()> {
    let (server, a, _b) = pair()?;
    let attacker = keys(66)?;
    {
        let mut stored = server.stored();
        stored.roster[1].sign_key = attacker.sign_public();
        stored.roster[1].enc_key = attacker.enc_public();
        stored.roster[1].device = attacker.id().clone();
    }
    let root = a.roster().root().clone();
    let mut fresh = SyncClient::join(ACCOUNT, keys(2)?, root, Default::default())?;
    assert!(sync(&mut fresh, &server).is_err());
    assert!(fresh.roster().device(attacker.id()).is_none());
    Ok(())
}

#[test]
fn keys_swapped_during_pairing_fail_the_commitment() -> Result<()> {
    let server = HostileServer::default();
    let a = first(&server)?;
    let (mut new, mut request) = NewDeviceSession::start(&keys(2)?, ACCOUNT)?;
    let attacker = keys(66)?;
    request.sign_key = attacker.sign_public();
    request.enc_key = attacker.enc_public();
    let (mut approval, offer) = a.begin_pairing(&request)?;
    let (reveal, _code) = new.receive_offer(&offer)?;
    assert!(approval.receive_reveal(&reveal).is_err());
    Ok(())
}

#[test]
fn a_changed_key_wrap_is_refused() -> Result<()> {
    let server = HostileServer::default();
    let mut a = first(&server)?;
    let b_id = keys(2)?.id().clone();
    let mut b = {
        let b = join(&mut a, 2, &server)?;
        SyncClient::join(
            ACCOUNT,
            keys(2)?,
            b.roster().root().clone(),
            Default::default(),
        )?
    };
    for wrap in server
        .stored()
        .wraps
        .iter_mut()
        .filter(|w| w.recipient == b_id)
    {
        wrap.epoch += 1;
    }
    let report = sync(&mut b, &server)?;
    assert_eq!(report.wraps_accepted, 0);
    assert!(report.wraps_refused > 0);
    assert!(b.key_book().current_epoch(COLLECTION).is_none());
    Ok(())
}

#[test]
fn a_server_that_says_revoked_without_a_signed_revocation_wipes_nothing() -> Result<()> {
    let (server, _a, mut b) = pair()?;
    server.stored().claim_revoked = true;
    assert_eq!(sync(&mut b, &server), Err(Error::ServerContradictsRoster));
    assert!(b.is_member() && alive(&b, "kept"));
    Ok(())
}

#[test]
fn a_withheld_revocation_is_refused_when_a_checkpoint_names_it() -> Result<()> {
    let server = HostileServer::default();
    let mut a = first(&server)?;
    let b = join(&mut a, 2, &server)?;
    let mut c = join(&mut a, 3, &server)?;
    a.revoke(b.id())?;
    a.put(COLLECTION, "after", b"made-up sealed bytes".to_vec())
        .ok();
    sync(&mut a, &server)?;
    a.rotate_collection(COLLECTION, &[8; 32])?;
    a.put(
        COLLECTION,
        "after-rotation",
        b"made-up sealed bytes".to_vec(),
    )?;
    sync(&mut a, &server)?;

    server.stored().roster.truncate(3);
    sync(&mut c, &server)?;
    assert_eq!(sync(&mut c, &server), Err(Error::Rollback));
    Ok(())
}

/// Every wrap and device entry says which suite it is (R6, C5). The server cannot name another, older one.
#[test]
fn another_suite_id_on_a_key_wrap_or_a_device_entry_is_refused() -> Result<()> {
    for suite in [0, 1, 3] {
        let server = HostileServer::default();
        let mut a = first(&server)?;
        let b = join(&mut a, 2, &server)?;
        let root = b.roster().root().clone();

        let mut b = SyncClient::join(ACCOUNT, keys(2)?, root.clone(), Default::default())?;
        for wrap in server.stored().wraps.iter_mut() {
            assert_eq!(wrap.suite, SUITE_HYBRID);
            wrap.suite = suite;
        }
        let report = sync(&mut b, &server)?;
        assert_eq!(report.wraps_accepted, 0, "suite {suite}");
        assert!(b.key_book().current_epoch(COLLECTION).is_none());

        server.stored().roster[1].suite = suite;
        let mut fresh = SyncClient::join(ACCOUNT, keys(3)?, root, Default::default())?;
        assert!(sync(&mut fresh, &server).is_err(), "suite {suite}");
    }
    Ok(())
}

/// The sign-in device (P1.5) is made from the root key, which the server never has. It cannot enrol one of its own,
/// nor relabel a member as one.
#[test]
fn the_server_cannot_make_a_sign_in_device() -> Result<()> {
    let (server, a, _b) = pair()?;
    let attacker = sign_in_device_keys(&[66; 32], ACCOUNT)?;
    let mut planted = server.stored().roster[1].clone();
    planted.seq = a.roster().head_seq() + 1;
    planted.prev_hash = a.roster().head_hash();
    planted.pairing = Some(PairingProof::SIGN_IN);
    planted.sign_key = attacker.sign_public();
    planted.enc_key = attacker.enc_public();
    planted.device = attacker.id().clone();
    planted.signer = a.id().clone();
    let honest = server.backup();
    server.stored().roster.push(planted);
    let mut fresh = SyncClient::join(
        ACCOUNT,
        keys(3)?,
        a.roster().root().clone(),
        Default::default(),
    )?;
    assert!(sync(&mut fresh, &server).is_err());
    assert!(fresh.roster().sign_in_devices().is_empty());

    server.restore(honest);
    server.stored().roster[1].pairing = Some(PairingProof::SIGN_IN);
    let mut fresh = SyncClient::join(
        ACCOUNT,
        keys(3)?,
        a.roster().root().clone(),
        Default::default(),
    )?;
    assert!(sync(&mut fresh, &server).is_err());
    Ok(())
}

/// Contracts 1.1 lets a new browser enrol itself from the device list a proved session is given. A list the server
/// made up, whole, has no sign-in device that the root key gives, so the browser signs nothing into it.
#[test]
fn a_browser_does_not_enrol_itself_into_a_made_up_device_list() -> Result<()> {
    let real_root = [21; 32];
    let mine = sign_in_device_keys(&real_root, ACCOUNT)?;
    let mut owner = SyncClient::create(ACCOUNT, keys(1)?, Default::default())?;
    owner.enroll_sign_in_device(&mine)?;
    assert!(enroll_with_sign_in(owner.roster(), &mine, &keys(2)?).is_ok());

    let mut invented = SyncClient::create(ACCOUNT, keys(66)?, Default::default())?;
    invented.enroll_sign_in_device(&sign_in_device_keys(&[66; 32], ACCOUNT)?)?;
    assert!(enroll_with_sign_in(invented.roster(), &mine, &keys(2)?).is_err());
    Ok(())
}
