//! Rollback, fork, hidden items and replay.

use crate::common::{self, first, join, keys, sync, ACCOUNT, COLLECTION};
use rightkit_vault_hostile_server::HostileServer;
use rightkit_vault_sync::{Config, Error, Result, SyncClient};

fn sealed(tag: &str) -> Vec<u8> {
    format!("made-up sealed bytes {tag}").into_bytes()
}

/// Whether the client holds the item and it is not deleted.
fn alive(client: &SyncClient, item: &str) -> bool {
    client
        .item(COLLECTION, item)
        .is_some_and(|view| !view.is_deleted())
}

#[test]
fn a_log_cut_short_is_refused_and_nothing_held_is_dropped() -> Result<()> {
    let server = HostileServer::default();
    let mut a = first(&server)?;
    a.put(COLLECTION, "one", sealed("1"))?;
    a.put(COLLECTION, "two", sealed("2"))?;
    sync(&mut a, &server)?;

    server.stored().truncate(1);
    assert_eq!(sync(&mut a, &server), Err(Error::Rollback));
    assert!(alive(&a, "one") && alive(&a, "two"));
    Ok(())
}

#[test]
fn an_older_copy_of_the_whole_server_is_refused_even_after_the_app_restarts() -> Result<()> {
    let server = HostileServer::default();
    let mut a = first(&server)?;
    a.put(COLLECTION, "one", sealed("1"))?;
    sync(&mut a, &server)?;
    let old = server.backup();
    a.put(COLLECTION, "two", sealed("2"))?;
    sync(&mut a, &server)?;

    let mut restarted = SyncClient::restore(ACCOUNT, keys(1)?, Config::default(), &a.snapshot())?;
    server.restore(old);
    assert_eq!(sync(&mut restarted, &server), Err(Error::Rollback));
    Ok(())
}

#[test]
fn a_second_history_of_the_same_length_is_a_fork() -> Result<()> {
    let server = HostileServer::default();
    let mut a = first(&server)?;
    let mut b = join(&mut a, 2, &server)?;
    let before = server.backup();
    let a_before = a.snapshot();

    a.put(COLLECTION, "shown-to-b", sealed("1"))?;
    sync(&mut a, &server)?;
    sync(&mut b, &server)?;

    // The server rewinds and lets an older copy of A write something else at the same position.
    let honest = server.backup();
    server.restore(before);
    let mut other_a = SyncClient::restore(ACCOUNT, keys(1)?, Config::default(), &a_before)?;
    other_a.load_collection_key(COLLECTION, 1, &common::KEY)?;
    other_a.put(COLLECTION, "shown-to-nobody", sealed("2"))?;
    sync(&mut other_a, &server)?;
    // It hands B that second log with the checkpoint B published, which B would otherwise miss.
    if let Some(checkpoint) = honest.checkpoints.get(b.id()) {
        server
            .stored()
            .checkpoints
            .insert(b.id().clone(), checkpoint.clone());
    }

    assert_eq!(sync(&mut b, &server), Err(Error::Fork));
    assert!(alive(&b, "shown-to-b"));
    Ok(())
}

#[test]
fn an_item_removed_from_the_log_is_refused_by_a_device_that_saw_it() -> Result<()> {
    let server = HostileServer::default();
    let mut a = first(&server)?;
    a.put(COLLECTION, "one", sealed("1"))?;
    a.put(COLLECTION, "two", sealed("2"))?;
    sync(&mut a, &server)?;

    server.stored().hide(1);
    assert_eq!(sync(&mut a, &server), Err(Error::Rollback));
    assert!(alive(&a, "one"));
    Ok(())
}

#[test]
fn an_item_removed_from_before_an_enrolment_is_refused_by_the_new_device() -> Result<()> {
    let server = HostileServer::default();
    let mut a = first(&server)?;
    a.put(COLLECTION, "one", sealed("1"))?;
    a.put(COLLECTION, "two", sealed("2"))?;
    sync(&mut a, &server)?;
    let complete = server.backup();
    let _ = join(&mut a, 2, &server)?;

    // The enrolment entry, signed by A, names the chain link at position 2. The server cannot keep it and hide an item.
    let mut shortened = server.backup();
    shortened.ops = complete.ops;
    shortened.hide(1);
    shortened.inject(rightkit_vault_sync::SignedOp::create(
        &keys(9)?,
        rightkit_vault_sync::OpDraft {
            account: ACCOUNT,
            counter: 1,
            collection: COLLECTION,
            item: "padding",
            parents: Vec::new(),
            kind: rightkit_vault_sync::OpKind::Put,
            key_epoch: 1,
            roster_seq: 1,
            ciphertext: sealed("padding"),
        },
    )?);
    shortened.checkpoints.clear();
    server.restore(shortened);

    let root = a.roster().root().clone();
    let mut fresh = SyncClient::join(ACCOUNT, keys(2)?, root, Config::default())?;
    assert_eq!(sync(&mut fresh, &server), Err(Error::Fork));
    Ok(())
}

/// The deceived device finds out once its own write fills the gap: the checkpoint it had set aside no longer fits.
#[test]
fn a_hidden_item_surfaces_as_a_fork_when_the_deceived_device_writes() -> Result<()> {
    let server = HostileServer::default();
    let mut a = first(&server)?;
    let mut b = join(&mut a, 2, &server)?;
    a.put(COLLECTION, "hidden-from-b", sealed("1"))?;
    sync(&mut a, &server)?;

    server.stored().hide(1);
    sync(&mut b, &server)?;
    b.put(COLLECTION, "from-b", sealed("2"))?;

    assert_eq!(sync(&mut b, &server), Err(Error::Fork));
    assert_eq!(sync(&mut a, &server), Err(Error::Fork));
    Ok(())
}

#[test]
fn an_item_hidden_from_a_device_is_refused_when_a_checkpoint_covers_it() -> Result<()> {
    let server = HostileServer::default();
    let mut a = first(&server)?;
    let mut b = join(&mut a, 2, &server)?;
    a.put(COLLECTION, "hidden-from-b", sealed("1"))?;
    sync(&mut a, &server)?;

    // B is handed A's signed checkpoint, which says the log has one operation, and a log that has none.
    server.stored().hide(1);
    // One pass may set the checkpoint aside, as it must for an honest race. The next refuses.
    sync(&mut b, &server)?;
    assert_eq!(sync(&mut b, &server), Err(Error::Rollback));
    Ok(())
}

/// The pass that sets the checkpoint aside and the pass that would refuse are in two runs of the app: a phone or a
/// command line syncs once and exits.
#[test]
fn a_hidden_item_is_still_refused_when_the_app_restarts_between_passes() -> Result<()> {
    let server = HostileServer::default();
    let mut a = first(&server)?;
    let mut b = join(&mut a, 2, &server)?;
    a.put(COLLECTION, "hidden-from-b", sealed("1"))?;
    sync(&mut a, &server)?;

    server.stored().hide(1);
    let root = a.roster().root().clone();
    let mut last = Ok(Default::default());
    for _ in 0..3 {
        last = sync(&mut b, &server);
        if last.is_err() {
            break;
        }
        b = SyncClient::restore(ACCOUNT, keys(2)?, Config::default(), &b.snapshot())?;
    }
    assert_eq!(b.roster().root(), &root);
    assert!(last.is_err(), "B accepted the shortened log: {last:?}");
    Ok(())
}

#[test]
fn a_repeated_old_write_does_not_bring_back_a_deleted_item() -> Result<()> {
    let server = HostileServer::default();
    let mut a = first(&server)?;
    let mut b = join(&mut a, 2, &server)?;
    a.put(COLLECTION, "gone", sealed("1"))?;
    sync(&mut a, &server)?;
    let old_write = server.stored().ops[0].op.clone();
    a.delete(COLLECTION, "gone")?;
    sync(&mut a, &server)?;
    sync(&mut b, &server)?;

    server.stored().inject(old_write);
    let report = sync(&mut b, &server)?;
    assert_eq!(report.duplicates, 1);
    assert!(!alive(&b, "gone"));
    // A device that sees the repetition on its first read of the log refuses it too.
    let root = a.roster().root().clone();
    let mut fresh = SyncClient::join(ACCOUNT, keys(2)?, root, Config::default())?;
    sync(&mut fresh, &server)?;
    assert!(!alive(&fresh, "gone"));
    Ok(())
}
