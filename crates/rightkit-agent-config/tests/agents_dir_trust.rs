//! A repository's own `agents` folder is read only in a trusted workspace. Its own test binary,
//! because the trust rule is set once per process.

use std::path::Path;

fn trusted(workspace: &Path) -> bool {
    workspace.ends_with("trusted")
}

#[test]
fn an_untrusted_workspace_does_not_supply_agent_files() {
    assert!(rightkit_agent_config::set_workspace_trust_rule(trusted));
    let base = std::env::temp_dir().join(format!("rk-agents-dir-{}", std::process::id()));
    let local = |name: &str| {
        let workspace = base.join(name);
        let agents = workspace
            .join(rightkit_agent_config::state_dir_name())
            .join("agents");
        std::fs::create_dir_all(&agents).expect("agents dir");
        (workspace, agents)
    };

    let (workspace, agents) = local("cloned");
    assert_ne!(rightkit_agent_config::find_agents_dir(&workspace), agents);

    let (workspace, agents) = local("trusted");
    assert_eq!(rightkit_agent_config::find_agents_dir(&workspace), agents);
    // A session the user trusted alone (`--trust-workspace`) reads them too.
    let (workspace, agents) = local("granted");
    assert_ne!(
        rightkit_agent_config::find_agents_dir_granted(&workspace, false),
        agents
    );
    assert_eq!(
        rightkit_agent_config::find_agents_dir_granted(&workspace, true),
        agents
    );
    let _ = std::fs::remove_dir_all(&base);
}
