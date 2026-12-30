//! Locks the vault when the session locks, the machine suspends, or the user signs out.
//!
//! The events come from `rightkit-power`, the owner of the device's power and session state; this only decides what they
//! mean for a vault. A locked or sleeping computer spares a surface kept unlocked; a sign-out or a user switch spares
//! none. Resume and unlock do nothing: the vault stays locked until the person unlocks it. A lock that cannot be
//! done ends the process, so it never goes on holding keys it was told to drop.
use std::sync::{mpsc, Arc};

use rightkit_password_vault::broker::Broker;
use rightkit_power::{Event, Power};

/// Exit code when the vault could not be locked and the process ends to drop its keys.
const LOCK_FAILED_EXIT: i32 = 1;

/// Drops the keys now. A lock that cannot be done leaves the process holding keys it was told to drop, so the process
/// ends instead (the supervisor restarts the engine on demand, locked). `process` names the process in the message.
fn lock_or_exit(broker: &Broker, process: &str, away: bool) {
    let locked = if away {
        broker.lock_for_sleep()
    } else {
        broker.lock_now()
    };
    if locked.is_err() {
        eprintln!("{process}: the vault could not be locked; exiting to drop its keys");
        std::process::exit(LOCK_FAILED_EXIT);
    }
}

/// What one power event means for the vault. A system that is waiting is answered only after `lock` has returned.
fn on_event(event: Event, lock: impl FnOnce()) {
    match event {
        Event::Locked => lock(),
        Event::Suspending(ack) | Event::EndingSession(ack) => {
            lock();
            ack.done();
        }
        Event::Resumed | Event::Unlocked => {}
        // An event this version does not know may be the machine leaving its owner.
        _ => lock(),
    }
}

/// Whether the owner only stepped away: the computer locked or is going to sleep.
fn stepped_away(event: &Event) -> bool {
    matches!(event, Event::Locked | Event::Suspending(_))
}

/// Locks the vault on every session lock, suspend and sign-out, and on any power event this version does not know.
/// Runs for as long as the process does. `process` is the name the host gives its own process in messages.
pub fn watch_session(broker: Arc<Broker>, process: &str) -> Result<(), String> {
    let (wake, woken) = mpsc::channel::<()>();
    let power = Power::spawn(move || {
        let _sent = wake.send(()).is_ok();
    });
    // The reader runs this itself as the system goes to sleep, before any event is read: the keys are gone before
    // the machine is (macOS does not wait for the event to be handled).
    let on_sleep = Arc::clone(&broker);
    let sleep_process = process.to_string();
    power.on_suspending(move || lock_or_exit(&on_sleep, &sleep_process, true));
    let event_process = process.to_string();
    std::thread::Builder::new()
        .name("vault-session-lock".into())
        .spawn(move || {
            while woken.recv().is_ok() {
                for event in power.events() {
                    let away = stepped_away(&event);
                    on_event(event, || lock_or_exit(&broker, &event_process, away));
                }
            }
        })
        .map(|_handle| ())
        .map_err(|e| format!("session watcher: {e}"))
}

#[cfg(test)]
mod tests {
    use rightkit_power::Ack;

    use super::*;

    fn locks(event: Event) -> bool {
        let mut locked = false;
        on_event(event, || locked = true);
        locked
    }

    #[test]
    fn every_event_but_resume_and_unlock_locks() {
        assert!(locks(Event::Locked));
        assert!(locks(Event::Suspending(Ack::default())));
        assert!(locks(Event::EndingSession(Ack::default())));
        assert!(locks(Event::SessionInactive));
        assert!(locks(Event::SessionActive));
        assert!(!locks(Event::Resumed));
        assert!(!locks(Event::Unlocked));
    }

    #[test]
    fn only_a_lock_and_a_sleep_spare_what_is_kept_unlocked() {
        assert!(stepped_away(&Event::Locked));
        assert!(stepped_away(&Event::Suspending(Ack::default())));
        assert!(!stepped_away(&Event::EndingSession(Ack::default())));
        assert!(!stepped_away(&Event::SessionInactive));
        assert!(!stepped_away(&Event::SessionActive));
    }

    #[test]
    fn a_waiting_system_is_answered_only_after_the_lock() {
        let events: [fn(Ack) -> Event; 2] = [Event::Suspending, Event::EndingSession];
        for event in events {
            let ack = Ack::default();
            let seen = ack.clone();
            on_event(event(ack.clone()), || assert!(!seen.is_done()));
            assert!(ack.is_done());
        }
    }
}
