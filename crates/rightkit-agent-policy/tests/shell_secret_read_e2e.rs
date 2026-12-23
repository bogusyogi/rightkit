//! An allow-listed reader must not hand the model a credential file in `AutoSafe`
//! (bogusyogi/coderight#557, POL-03).

use rightkit_agent_policy::{
    PermissionDecision, PermissionEngine, PermissionMode, ShellDialect, WorkspaceTrust,
};

fn decide(command: &str, sandboxed: bool) -> PermissionDecision {
    PermissionEngine::new()
        .evaluate_shell_command_in(
            PermissionMode::AutoSafe,
            WorkspaceTrust::Trusted,
            command,
            ShellDialect::Posix,
            sandboxed,
        )
        .decision
}

#[test]
fn reading_a_credential_or_key_path_asks() {
    for command in [
        "cat ~/.aws/credentials",
        "cat .env",
        "head -n 1 config/.env",
        "grep -r token ~/.ssh",
        "ls ~/.ssh",
        "cd ~/.aws && cat credentials",
        "cat ~/.a''ws/credentials",
        "cat \"/home/u/.netrc\"",
        "cat < ~/.npmrc",
        "tail certs/server.pem",
        "cat deploy.key",
        "cat ~/.git-credentials",
        "git show HEAD:.env",
        "bash -c 'cat .env'",
        "echo ok; cat ~/.kube/config",
    ] {
        for sandboxed in [false, true] {
            assert_eq!(
                decide(command, sandboxed),
                PermissionDecision::Ask,
                "{command} (sandboxed: {sandboxed})"
            );
        }
    }
}

#[test]
fn ordinary_reads_stay_routine() {
    for command in [
        "cat src/secrets.rs",
        "grep -rn credential src",
        "cat .env.example",
        "jq .key package.json",
        "grep -rn process.env src",
        "ls -la",
    ] {
        assert_eq!(
            decide(command, false),
            PermissionDecision::Allow,
            "{command}"
        );
    }
}
