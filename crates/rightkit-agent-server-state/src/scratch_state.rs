//! The daemon's state for unit tests, in a temp folder: without it a test creates and reads the
//! user's real state folder.

use crate::api::DaemonState;

pub fn use_scratch_state() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let parent =
            std::env::temp_dir().join(format!("rk-agent-server-state-{}", std::process::id()));
        std::fs::create_dir_all(&parent).unwrap();
        assert!(rightkit_agent_config::set_state_parent(
            &parent.canonicalize().unwrap()
        ));
        // As a host does before it runs the daemon; the trust readers here look keys up this way.
        assert!(rightkit_agent_config::set_nearest_ancestor_trust());
        // A session starts no process without it, and tests run in no particular order.
        use rightkit_agent_coding_tools::process_resource_authority as authority;
        let _ = authority::install_process_resource_profile(authority::ResourceProfile::Expanded);
    });
}

pub fn scratch_daemon() -> DaemonState {
    use_scratch_state();
    DaemonState::new("test-token")
}

pub fn install_profile() {
    use rightkit_agent_coding_tools::process_resource_authority as authority;
    let _ = authority::install_process_resource_profile(authority::ResourceProfile::Expanded);
}
