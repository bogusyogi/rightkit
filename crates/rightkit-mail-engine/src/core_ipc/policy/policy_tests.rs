use super::*;
use crate::agent::{gate, service};
use crate::engine_api::{approvals, method_table};
use crate::host::host;
use crate::test_support::install_host;

#[test]
fn the_allowlist_is_the_table_plus_the_two_service_methods() {
    install_host();
    let shell = host().services.shell_label;
    let list = allowlist();
    for name in method_table().keys() {
        assert!(list.permits(shell, name), "{name}");
    }
    assert!(list.permits(shell, SUBSCRIBE));
    assert!(list.permits(shell, SHUTDOWN));
    assert!(!list.permits(shell, "agents.nope"));
    assert!(!list.permits(host().services.agent_caller, lock::SET_LOCK));
}

#[test]
fn approvals_are_for_the_shell_only_and_agent_methods_never_for_the_shell_service() {
    install_host();
    let services = &host().services;
    let (shell, agent) = (services.shell_label, services.agent_caller);
    let ui = allowlist();
    let channel = service::allowlist();
    for name in [
        approvals::PENDING,
        approvals::CARD,
        approvals::APPROVE,
        approvals::DENY,
    ] {
        assert!(method_table().contains_key(name), "{name}");
        assert!(ui.permits(shell, name), "{name}");
        assert!(!ui.permits(agent, name), "{name}");
        assert!(!channel.permits(agent, name), "{name}");
        assert!(!channel.permits(shell, name), "{name}");
    }
    for name in gate::method_names() {
        assert!(channel.permits(agent, name), "{name}");
        assert!(!channel.permits(shell, name), "{name}");
        assert!(!ui.permits(agent, name), "{name}");
    }
}

/// A decision, a lock change or a key change is never resent after it was written.
#[test]
fn decisions_and_lock_changes_are_never_replayed() {
    for name in [approvals::APPROVE, approvals::DENY] {
        assert!(!is_idempotent(name), "{name}");
        assert!(!is_control(name), "{name}");
    }
    for name in CONTROL {
        assert!(!is_idempotent(name), "{name}");
    }
}
