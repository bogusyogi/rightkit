use super::*;
use crate::KdfParams;

const PASSWORD: &str = "correct horse";
const DAY: u64 = 24 * 60 * 60;

fn event(at: u64, kind: EventKind) -> Event {
    Event {
        kind,
        at,
        ok: true,
        count: None,
    }
}

#[test]
fn events_are_listed_newest_first_and_expire_after_a_year() -> Result<()> {
    let mut vault = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
    record(&mut vault, event(1_000, EventKind::Unlocked), 1_000)?;
    let exported = Event {
        kind: EventKind::Exported,
        at: 1_000 + 2 * DAY,
        ok: false,
        count: Some(3),
    };
    record(&mut vault, exported, 1_000 + 2 * DAY)?;
    let listed = list(&vault, 1_000 + 2 * DAY)?;
    assert_eq!(listed, vec![exported, event(1_000, EventKind::Unlocked)]);
    let later = list(&vault, 1_000 + 366 * DAY)?;
    assert_eq!(later, vec![exported]);
    record(
        &mut vault,
        event(1_000 + 400 * DAY, EventKind::Locked),
        1_000 + 400 * DAY,
    )?;
    let pruned = list(&vault, 1_000 + 400 * DAY)?;
    assert_eq!(pruned, vec![event(1_000 + 400 * DAY, EventKind::Locked)]);
    Ok(())
}

#[test]
fn the_log_keeps_at_most_a_thousand_events() -> Result<()> {
    let mut vault = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
    for n in 1..=(MAX_EVENTS as u64 + 5) {
        record(&mut vault, event(n, EventKind::Exported), n)?;
    }
    let listed = list(&vault, MAX_EVENTS as u64 + 5)?;
    assert_eq!(listed.len(), MAX_EVENTS);
    assert_eq!(listed.first().map(|e| e.at), Some(MAX_EVENTS as u64 + 5));
    assert_eq!(listed.last().map(|e| e.at), Some(6));
    Ok(())
}

#[test]
fn events_while_locked_wait_and_flush_once_unlocked() -> Result<()> {
    let mut vault = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
    let pending = Pending::new();
    vault.lock();
    for n in 0..(MAX_PENDING as u64 + 5) {
        pending.record(event(10 + n, EventKind::UnlockFailed));
    }
    assert_eq!(pending.dropped(), 5);
    assert!(matches!(pending.flush(&mut vault, 200), Err(Error::Locked)));
    assert!(matches!(
        record(&mut vault, event(1, EventKind::Locked), 1),
        Err(Error::Locked)
    ));
    assert_eq!(pending.dropped(), 5);
    vault.unlock(PASSWORD)?;
    assert_eq!(pending.flush(&mut vault, 200)?, MAX_PENDING);
    assert_eq!(pending.flush(&mut vault, 200)?, 0);
    let listed = list(&vault, 200)?;
    assert_eq!(listed.len(), MAX_PENDING);
    assert_eq!(listed.first().map(|e| e.at), Some(114));
    assert_eq!(listed.last().map(|e| e.at), Some(15));
    Ok(())
}

#[test]
fn a_failed_flush_keeps_the_events_queued() -> Result<()> {
    let mut vault = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
    let pending = Pending::new();
    pending.record(event(5, EventKind::Imported));
    vault.set_local_record(LOCAL_LOG, Some(&b"not a log"[..]))?;
    assert!(pending.flush(&mut vault, 5).is_err());
    vault.set_local_record(LOCAL_LOG, None)?;
    assert_eq!(pending.flush(&mut vault, 5)?, 1);
    assert_eq!(list(&vault, 5)?, vec![event(5, EventKind::Imported)]);
    Ok(())
}

#[test]
fn a_log_of_another_version_is_refused() -> Result<()> {
    let mut vault = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
    let newer = br#"{"version":2,"events":[]}"#;
    vault.set_local_record(LOCAL_LOG, Some(&newer[..]))?;
    assert!(matches!(list(&vault, 1), Err(Error::Format(_))));
    assert!(matches!(
        record(&mut vault, event(1, EventKind::Locked), 1),
        Err(Error::Format(_))
    ));
    Ok(())
}
