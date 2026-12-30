use std::collections::BTreeMap;

use rightkit_password_vault::policy::*;

const RESOURCE: &str = "res-github-readonly";

fn agent(status: PrincipalStatus) -> Principal {
    Principal {
        id: "agent-1".into(),
        kind: PrincipalType::LocalAgent,
        device_key: vec![],
        harness: Some("example-harness".into()),
        tenant: None,
        status,
    }
}

fn request(operation: Operation, host: &str) -> Request {
    Request {
        request_id: "req-1".into(),
        task_id: "task-1".into(),
        principal_id: "agent-1".into(),
        operation,
        resource_alias: "github".into(),
        canonical_target: host.into(),
        method: Some("GET".into()),
        canonical_path: Some("/repos/acme/app/pulls".into()),
        params: BTreeMap::new(),
        reason: "list open pull requests".into(),
        nonce: [0; 16],
        deadline: 2_000,
    }
}

fn grant(expires_at: u64, use_budget: u32, approval_mode: ApprovalMode) -> Grant {
    Grant {
        id: "grant-1".into(),
        principal_id: "agent-1".into(),
        resource_id: RESOURCE.into(),
        operation: Operation::ConnectorCall,
        audience: "api.github.com".into(),
        allowed_methods: vec!["GET".into()],
        path_templates: vec!["/repos/{owner}/{repo}/pulls".into()],
        expires_at,
        use_budget,
        approval_mode,
        policy_version: 1,
        max_response_bytes: 1 << 20,
        network_profile: "public-https".into(),
    }
}

#[test]
fn a_matching_standing_grant_allows() {
    let d = authorize(
        1_000,
        &request(Operation::ConnectorCall, "api.github.com"),
        RESOURCE,
        &agent(PrincipalStatus::Active),
        &[grant(1_500, 3, ApprovalMode::Standing)],
    );
    assert_eq!(
        d,
        Decision::Allow {
            grant_id: "grant-1".into()
        }
    );
}

#[test]
fn no_grant_means_approval_not_access() {
    let d = authorize(
        1_000,
        &request(Operation::ConnectorCall, "api.github.com"),
        RESOURCE,
        &agent(PrincipalStatus::Active),
        &[],
    );
    assert_eq!(d, Decision::ApprovalRequired);
}

#[test]
fn an_expired_or_spent_grant_does_not_allow() {
    let req = request(Operation::ConnectorCall, "api.github.com");
    let who = agent(PrincipalStatus::Active);
    let expired = authorize(
        1_000,
        &req,
        RESOURCE,
        &who,
        &[grant(999, 3, ApprovalMode::Standing)],
    );
    let spent = authorize(
        1_000,
        &req,
        RESOURCE,
        &who,
        &[grant(1_500, 0, ApprovalMode::Standing)],
    );
    assert_eq!(expired, Decision::ApprovalRequired);
    assert_eq!(spent, Decision::ApprovalRequired);
}

#[test]
fn a_grant_for_one_host_does_not_reach_another() {
    let d = authorize(
        1_000,
        &request(Operation::ConnectorCall, "evil.example"),
        RESOURCE,
        &agent(PrincipalStatus::Active),
        &[grant(1_500, 3, ApprovalMode::Standing)],
    );
    assert_eq!(d, Decision::ApprovalRequired);
}

#[test]
fn a_method_outside_the_grant_does_not_allow() {
    let mut req = request(Operation::ConnectorCall, "api.github.com");
    req.method = Some("DELETE".into());
    let d = authorize(
        1_000,
        &req,
        RESOURCE,
        &agent(PrincipalStatus::Active),
        &[grant(1_500, 3, ApprovalMode::Standing)],
    );
    assert_eq!(d, Decision::ApprovalRequired);
}

#[test]
fn a_path_outside_the_template_does_not_allow() {
    // The grant covers /repos/{owner}/{repo}/pulls on api.github.com.
    // The same host and method on another path must not ride on it.
    for path in [
        "/user/emails",
        "/repos/acme/app/issues",
        "/repos/acme/app/pulls/7",
    ] {
        let mut req = request(Operation::ConnectorCall, "api.github.com");
        req.canonical_path = Some(path.into());
        let d = authorize(
            1_000,
            &req,
            RESOURCE,
            &agent(PrincipalStatus::Active),
            &[grant(1_500, 3, ApprovalMode::Standing)],
        );
        assert_eq!(
            d,
            Decision::ApprovalRequired,
            "path {path} must not be allowed"
        );
    }
}

#[test]
fn a_connector_call_without_method_or_path_fails_closed() {
    let who = agent(PrincipalStatus::Active);
    let grants = [grant(1_500, 3, ApprovalMode::Standing)];

    let mut no_path = request(Operation::ConnectorCall, "api.github.com");
    no_path.canonical_path = None;
    let mut no_method = request(Operation::ConnectorCall, "api.github.com");
    no_method.method = None;

    for req in [no_path, no_method] {
        let d = authorize(1_000, &req, RESOURCE, &who, &grants);
        assert_eq!(
            d,
            Decision::Deny {
                reason: DenyReason::IncompleteRequest
            }
        );
    }
}

#[test]
fn path_templates_match_one_segment_per_placeholder() {
    let t = "/repos/{owner}/{repo}/pulls";
    assert!(path_matches(t, "/repos/acme/app/pulls"));
    assert!(!path_matches(t, "/repos/acme/pulls"));
    assert!(!path_matches(t, "/repos/acme/app/extra/pulls"));
    assert!(!path_matches(t, "/repos//app/pulls"));
    assert!(!path_matches(t, "/repos/acme/../pulls"));
    assert!(!path_matches(t, "/repos/acme/app%2Fx/pulls"));
    assert!(!path_matches(t, "/repos/acme/app/pulls?state=all"));
    assert!(!path_matches(t, "repos/acme/app/pulls"));
    assert!(!path_matches("/user", "/user/emails"));
}

#[test]
fn an_agent_can_never_run_a_profile() {
    let mut req = request(Operation::RunProfile, "localhost");
    req.canonical_path = None;
    let d = authorize(1_000, &req, RESOURCE, &agent(PrincipalStatus::Active), &[]);
    assert_eq!(
        d,
        Decision::Deny {
            reason: DenyReason::OperationNeverAllowed
        }
    );
}

#[test]
fn fresh_every_use_always_asks() {
    let d = authorize(
        1_000,
        &request(Operation::ConnectorCall, "api.github.com"),
        RESOURCE,
        &agent(PrincipalStatus::Active),
        &[grant(1_500, 3, ApprovalMode::FreshEveryUse)],
    );
    assert_eq!(d, Decision::ApprovalRequired);
}

#[test]
fn an_agent_can_never_be_granted_plaintext() {
    let d = authorize(
        1_000,
        &request(Operation::RevealPlaintext, "api.github.com"),
        RESOURCE,
        &agent(PrincipalStatus::Active),
        &[],
    );
    assert_eq!(
        d,
        Decision::Deny {
            reason: DenyReason::OperationNeverAllowed
        }
    );
}

#[test]
fn a_revoked_principal_is_denied() {
    let d = authorize(
        1_000,
        &request(Operation::ConnectorCall, "api.github.com"),
        RESOURCE,
        &agent(PrincipalStatus::Revoked),
        &[grant(1_500, 3, ApprovalMode::Standing)],
    );
    assert_eq!(
        d,
        Decision::Deny {
            reason: DenyReason::PrincipalRevoked
        }
    );
}
