//! The life of an engine process that hosts the vault: a broker that only counts as started with its idle
//! lock running, and an exit that locks the keys before anything else is closed.

use std::sync::Arc;

use rightkit_daemon::{Service, Suite};
use rightkit_password_vault::broker::{Broker, BrokerConfig};
use rightkit_password_vault::engine::VaultCommands;

use crate::ssh::SshHost;

/// Starts the broker. Without the idle lock the keys could outlive their use, so a broker whose idle lock
/// could not start is a failed start, not a degraded one.
pub fn start_broker(
    suite: &Suite,
    commands: VaultCommands,
    config: BrokerConfig,
) -> Result<Arc<Broker>, String> {
    let broker = Broker::start(suite, commands, config).map_err(|e| e.to_string())?;
    require_idle_lock(broker.idle_lock_running())?;
    Ok(Arc::new(broker))
}

fn require_idle_lock(running: bool) -> Result<(), String> {
    if running {
        Ok(())
    } else {
        Err("the vault's idle lock could not start".to_string())
    }
}

/// Ends the host, whatever ended its serve loop, and returns the process exit code: 0 only when the loop
/// `served` cleanly and the keys were locked. `std::process::exit` runs no destructors, so the SSH sockets
/// and the sibling services are closed here.
pub fn end_host(served: bool, broker: &Broker, ssh: &SshHost, services: &[Service]) -> i32 {
    in_exit_order(
        served,
        || broker.lock_now().is_ok(),
        || ssh.shutdown(),
        || {
            for service in services {
                service.shutdown();
            }
        },
    )
}

fn in_exit_order(
    served: bool,
    lock_keys: impl FnOnce() -> bool,
    close_ssh: impl FnOnce(),
    stop_services: impl FnOnce(),
) -> i32 {
    // Drop the keys before anything else.
    let locked = lock_keys();
    close_ssh();
    stop_services();
    if served && locked {
        0
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn a_broker_without_its_idle_lock_is_refused() {
        assert!(require_idle_lock(false).is_err());
        assert!(require_idle_lock(true).is_ok());
    }

    #[test]
    fn keys_are_locked_first_and_everything_closes_even_when_locking_fails() {
        for (served, locked, code) in [
            (true, true, 0),
            (false, true, 1),
            (true, false, 1),
            (false, false, 1),
        ] {
            let steps = RefCell::new(Vec::new());
            let ended = in_exit_order(
                served,
                || {
                    steps.borrow_mut().push("lock");
                    locked
                },
                || steps.borrow_mut().push("ssh"),
                || steps.borrow_mut().push("services"),
            );
            assert_eq!(ended, code);
            assert_eq!(*steps.borrow(), ["lock", "ssh", "services"]);
        }
    }
}
