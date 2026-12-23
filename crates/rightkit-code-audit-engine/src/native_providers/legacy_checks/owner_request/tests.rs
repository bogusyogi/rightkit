#![cfg(unix)]
use super::*;
use rightkit_code_audit_provider_sdk::{ExecutionReceipt, ExternalProjectTool};
use sha2::{Digest, Sha256};
use std::{
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::{Arc, Mutex},
};

const PROVIDER: &str = "legacy.runtime.app";
const PLAN: &str = "owner-builders-plan";

struct Recorder(Mutex<Vec<ExternalToolRequest>>);
#[async_trait::async_trait]
impl ExternalProjectTool for Recorder {
    async fn execute(
        &self,
        request: ExternalToolRequest,
        _cancellation: tokio_util::sync::CancellationToken,
    ) -> ExecutionReceipt {
        let receipt = ExecutionReceipt::failure(
            &request,
            rightkit_code_audit_provider_sdk::ExecutionState::Blocked,
            "recorded",
        );
        self.0.lock().unwrap().push(request);
        receipt
    }
}

fn context(tool: &Path) -> (Arc<OwnerRequestContext>, String, PathBuf) {
    let (ctx, digest, frozen, _) = context_with_authorizer(tool);
    (ctx, digest, frozen)
}

fn context_with_authorizer(
    tool: &Path,
) -> (
    Arc<OwnerRequestContext>,
    String,
    PathBuf,
    Arc<crate::owner_admission::NativeAuthorizer>,
) {
    let base = std::fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!("legion-owner-builders-{}", std::process::id()));
    let (frozen, out, state) = (base.join("frozen"), base.join("out"), base.join("state"));
    for dir in [&frozen, &out, &state] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
    let digest = format!(
        "sha256:{}",
        hex::encode(Sha256::digest(std::fs::read(tool).unwrap()))
    );
    let policy = state.join(crate::host_owner::POLICY_FILE);
    std::fs::write(
        &policy,
        serde_json::to_vec(&serde_json::json!({
            "schemaVersion": 1, "policyRevision": "r1",
            "tools": [{"providers": [PROVIDER], "executable": tool,
                "sha256": digest, "class": "read-only-static",
                "environmentNames": ["HOME"]}]
        }))
        .unwrap(),
    )
    .unwrap();
    std::fs::set_permissions(&policy, std::fs::Permissions::from_mode(0o600)).unwrap();
    let owner = crate::host_owner::HostPolicyOwner::load(&policy, &[frozen.clone(), out.clone()])
        .unwrap()
        .unwrap();
    let config = owner.owner_config(PLAN, &frozen, &out).unwrap();
    let ctx = Arc::new(owner.request_context(&config));
    let authorizer =
        crate::owner_admission::NativeAuthorizer::resolve(Some(owner.into_trusted()), Some(config));
    assert!(authorizer.is_owner_backed());
    (ctx, digest, frozen, Arc::new(authorizer))
}

fn base(tool: &Path, cwd: &Path) -> ExternalToolRequest {
    ExternalToolRequest {
        request_id: "r".into(),
        provider_id: PROVIDER.into(),
        plan_id: PLAN.into(),
        policy_id: "audit".into(),
        executable: tool.to_string_lossy().into_owned(),
        cwd: cwd.to_string_lossy().into_owned(),
        environment: [("HOME".into(), "/h".into()), ("SECRET".into(), "x".into())].into(),
        environment_allowlist: ["HOME".into(), "SECRET".into()].into(),
        ..ExternalToolRequest::default()
    }
}

fn assert_admissible(request: &ExternalToolRequest, ctx: &OwnerRequestContext, digest: &str) {
    assert_eq!(request.policy_id, crate::execution_policy::OWNER_POLICY_ID);
    assert_eq!(request.expected_digest.as_deref(), Some(digest));
    assert!(request.requires_network_sandbox);
    assert_eq!(
        request.sandbox.as_ref().map(|s| s.id.clone()),
        Some(ctx.sandbox_receipt().id)
    );
    assert!(Path::new(&request.executable).is_absolute());
    assert!(!request.environment.contains_key("SECRET"));
    assert!(!request.environment_allowlist.contains("SECRET"));
    assert!(request.environment.contains_key("HOME"));
}

#[test]
fn apply_pin_emits_owner_admissible_request_and_rejects_foreign_digest() {
    let tool = std::fs::canonicalize(std::env::current_exe().unwrap()).unwrap();
    let (ctx, digest, frozen) = context(&tool);
    let mut request = base(&tool, &frozen);
    apply_pin(&ctx, PROVIDER, &tool, "tool", &mut request).unwrap();
    assert_admissible(&request, &ctx, &digest);
    let mut forged = base(&tool, &frozen);
    forged.expected_digest = Some(format!("sha256:{}", "0".repeat(64)));
    assert!(apply_pin(&ctx, PROVIDER, &tool, "tool", &mut forged).is_err());
    let mut other = base(&tool, &frozen);
    assert!(apply_pin(&ctx, "legacy.other", &tool, "tool", &mut other).is_err());
}

#[tokio::test]
async fn pinned_tool_pins_every_attested_launch_and_refuses_relative_or_unpinned() {
    let tool = std::fs::canonicalize(std::env::current_exe().unwrap()).unwrap();
    let (ctx, digest, frozen) = context(&tool);
    let recorder = Recorder(Mutex::new(Vec::new()));
    let pinned = OwnerPinnedTool {
        inner: &recorder,
        ctx: ctx.clone(),
    };
    let token = tokio_util::sync::CancellationToken::new();
    pinned.execute(base(&tool, &frozen), token.clone()).await;
    {
        let seen = recorder.0.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_admissible(&seen[0], &ctx, &digest);
    }
    let mut relative = base(&tool, &frozen);
    relative.executable = "legion".into();
    let receipt = pinned.execute(relative, token.clone()).await;
    assert_eq!(
        receipt.state,
        rightkit_code_audit_provider_sdk::ExecutionState::UnauthorizedEffect
    );
    let mut unpinned = base(Path::new("/bin/sh"), &frozen);
    unpinned.executable = "/bin/sh".into();
    let receipt = pinned.execute(unpinned, token).await;
    assert_eq!(
        receipt.state,
        rightkit_code_audit_provider_sdk::ExecutionState::UnauthorizedEffect
    );
    assert_eq!(recorder.0.lock().unwrap().len(), 1);
}

fn preparation(tool: &Path, cwd: &Path) -> ExternalToolRequest {
    ExternalToolRequest {
        request_id: "audit-prep-1".into(),
        provider_id: PROVIDER.into(),
        plan_id: PLAN.into(),
        policy_id: crate::execution_policy::POLICY_ID.into(),
        task_id: Some("managed-test-disposable-copy".into()),
        executable: tool.to_string_lossy().into_owned(),
        cwd: cwd.to_string_lossy().into_owned(),
        timeout_ms: 20_000,
        // HOME is admitted by the policy entry; SECRET is not and must be dropped.
        environment: [("HOME".into(), "/h".into()), ("SECRET".into(), "x".into())].into(),
        environment_allowlist: ["HOME".into(), "SECRET".into()].into(),
        ..ExternalToolRequest::default()
    }
}

#[test]
fn preparation_is_admitted_for_pinned_tool_and_denied_when_unpinned_or_unbacked() {
    let tool = std::fs::canonicalize(std::env::current_exe().unwrap()).unwrap();
    let (ctx, digest, frozen, authorizer) = context_with_authorizer(&tool);
    let owner: &dyn rightkit_evidence_effects::PolicyAuthorizer = authorizer.as_ref();

    let mut request = preparation(&tool, &frozen);
    let decision = authorize_preparation(Some(&ctx), Some(owner), None, &mut request);
    assert!(decision.allowed, "{:?}", decision.reason);
    assert_admissible(&request, &ctx, &digest);

    // Unpinned executable: denied before the owner is asked.
    let mut unpinned = preparation(Path::new("/bin/sh"), &frozen);
    let decision = authorize_preparation(Some(&ctx), Some(owner), None, &mut unpinned);
    assert!(!decision.allowed);

    // Owner context without an owner-backed authorizer stays denied, and a
    // fixture authorizer cannot widen it.
    let allow = rightkit_evidence_effects::StaticPolicy {
        decision: rightkit_evidence_effects::PolicyDecision {
            allowed: true,
            policy_id: "fixture".into(),
            policy_version: 1,
            policy_digest: "d".into(),
            reason: None,
        },
    };
    let mut no_auth = preparation(&tool, &frozen);
    let decision = authorize_preparation(Some(&ctx), None, Some(&allow), &mut no_auth);
    assert!(!decision.allowed);
}

#[test]
fn preparation_without_owner_context_keeps_the_existing_denial() {
    let tool = std::fs::canonicalize(std::env::current_exe().unwrap()).unwrap();
    let mut request = preparation(&tool, Path::new("/"));
    let before = request.clone();
    let decision = authorize_preparation(None, None, None, &mut request);
    assert!(!decision.allowed);
    assert_eq!(
        decision.reason.as_deref(),
        Some(crate::execution_policy::ADMISSION_UNAVAILABLE)
    );
    assert_eq!(request.policy_id, before.policy_id);
    assert_eq!(request.executable, before.executable);
}

#[test]
fn apply_owner_resolves_runtime_capture_tool_to_the_pinned_canonical_path() {
    crate::test_path::set();
    let probe_root = std::env::temp_dir();
    let Ok(resolved) = resolve_request(
        &probe_root,
        super::super::resolver::RUNTIME_CAPTURE_TOOL,
        &[],
    ) else {
        return;
    };
    let Ok(tool) = std::fs::canonicalize(&resolved.executable) else {
        return;
    };
    let (ctx, digest, frozen) = context(&tool);
    let mut request = base(&tool, &frozen);
    request.executable = super::super::resolver::RUNTIME_CAPTURE_TOOL.into();
    apply_owner(&ctx, &probe_root, PROVIDER, PLAN, &mut request).unwrap();
    assert_admissible(&request, &ctx, &digest);
    let mut wrong_plan_request = base(&tool, &frozen);
    wrong_plan_request.executable = super::super::resolver::RUNTIME_CAPTURE_TOOL.into();
    assert!(apply_owner(
        &ctx,
        &probe_root,
        PROVIDER,
        "different-plan",
        &mut wrong_plan_request
    )
    .is_err());
}
