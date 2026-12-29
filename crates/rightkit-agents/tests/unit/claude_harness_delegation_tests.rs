
use super::*;

#[test]
fn a_locked_launch_refuses_plugin_and_setting_flags() {
    let options = ClaudeLaunchOptions {
        executable: "claude".into(),
        cwd: ".".into(),
        mcp_config: "{}".into(),
        session_id: None,
        resume_session_id: None,
        model: None,
    };
    let legacy = options.launch_spec().unwrap();
    let spec = |extra: &[&str]| {
        let mut argv = legacy.args.clone();
        argv.extend(extra.iter().map(|arg| arg.to_string()));
        CliLaunchSpec {
            provider_id: CliProviderId::new("claude"),
            transport: crate::driver_host::cli_runtime::ids::CliTransportKind::ClaudeStreamJson,
            executable: legacy.program.clone(),
            argv,
            env_keep: Vec::new(),
            env_remove: harness_denied_env_vars().into_iter().collect(),
            env: Vec::new(),
            cwd: legacy.cwd.clone(),
            mcp_server: None,
            profile_hash: String::new(),
            session_id: String::new(),
        }
    };
    assert!(enforce_delegation_launch_policy(&spec(&[])).is_ok());
    for extra in [
        &["--plugin-dir", "/p"][..],
        &["--plugin-dir=/p"],
        &["--setting-sources", "user"],
    ] {
        assert!(matches!(
            enforce_delegation_launch_policy(&spec(extra)),
            Err(LaunchPolicyViolation::ForbiddenLaunchFlag { .. })
        ));
    }
}
