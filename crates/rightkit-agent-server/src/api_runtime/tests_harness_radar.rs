#[cfg(test)]
mod tests_harness_radar {
    use super::tests_support::*;
    use super::*;

    #[tokio::test]
    async fn harness_radar_refresh_schedule_upserts_safe_research_job() {
        crate::scratch_state::use_scratch_state();
        let root = std::env::temp_dir().join(format!(
            "agent-server-harness-radar-schedule-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let app = crate::api::build_router(DaemonState::new(""));

        let body = serde_json::json!({
            "workspaceRoot": root,
            "cronExpr": "0 9 * * 1",
            "timeZone": "UTC",
            "paused": true
        });
        let (status, json) = json_request(
            app.clone(),
            "POST",
            "/runtime/harness-radar/schedule",
            body.clone(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["id"], "harness-radar-refresh");
        assert_eq!(json["created"], true);
        assert_eq!(json["schedule"]["toolset"], "safe-research");
        assert_eq!(json["schedule"]["mode"], "agent");
        assert_eq!(json["schedule"]["executionBackend"], "local");
        assert_eq!(
            json["schedule"]["delivery"][0]["kind"],
            "desktop_notification"
        );
        assert!(json["schedule"]["prompt"]
            .as_str()
            .unwrap()
            .contains("assets/harness-radar/sources.toml"));

        let (again_status, again) =
            json_request(app, "POST", "/runtime/harness-radar/schedule", body).await;
        assert_eq!(again_status, StatusCode::OK);
        assert_eq!(again["updated"], true);

        let schedules = crate::api_schedules::load_api_schedules(&root).unwrap();
        let entry = schedules.get("harness-radar-refresh").unwrap();
        assert_eq!(entry.cron_expr, "0 9 * * 1");
        assert_eq!(entry.toolset.as_deref(), Some("safe-research"));
        assert_eq!(entry.delivery[0].kind, "desktop_notification");

        let _ = std::fs::remove_dir_all(&root);
    }

    /// The watch-list is part of the host identity, which is installed once per process. A test
    /// that needs one therefore runs again, alone, in a child of this test binary: `false` in the
    /// parent (the child has passed), `true` in the child, with the identity installed.
    fn with_watch_list(test: &str) -> bool {
        const CHILD: &str = "RIGHTKIT_TEST_HARNESS_RADAR_CHILD";
        if std::env::var_os(CHILD).is_some() {
            crate::scratch_state::use_scratch_state();
            let data = crate::host_identity::HarnessRadarData {
                sources_toml: SOURCES.to_string(),
                snapshot_yaml: SNAPSHOT.to_string(),
                previous_yaml: PREVIOUS.to_string(),
            };
            assert!(crate::host_identity::install(
                crate::host_identity::HostIdentity::new("fixture-app").with_harness_radar(data)
            ));
            return true;
        }
        let module = module_path!()
            .split_once("::")
            .map(|(_, path)| path)
            .unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([&format!("{module}::{test}"), "--exact"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "child test failed:\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        false
    }

    const SOURCES: &str = r#"
[[source]]
id = "awesome-agent-harness"
kind = "awesome-list"
url = "https://example.invalid/awesome-agent-harness"
cadence = "weekly"
snapshot_updated_at = "2026-06-08"
min_entries = 4
required_capabilities = ["protocol-contracts", "execution-sandbox"]
"#;

    const SNAPSHOT: &str = r#"
- name: Open Protocol
  repo_url: https://example.invalid/open-protocol
  category: interop
  tags: [protocol]
  summary: A protocol for agent gateways, second revision.
  updated_at: 2026-06-08
- name: Box Runner
  repo_url: https://example.invalid/box-runner
  category: sandbox
  summary: Isolated runs.
  updated_at: 2026-06-08
- name: Score Kit
  repo_url: https://example.invalid/score-kit
  category: evaluation
  summary: Benchmarks.
  updated_at: 2026-06-08
- name: New Agent
  repo_url: https://example.invalid/new-agent
  category: orchestration
  summary: Multi-agent orchestration.
  updated_at: 2026-06-08
"#;

    const PREVIOUS: &str = r#"
- name: Open Protocol
  repo_url: https://example.invalid/open-protocol
  category: interop
  tags: [protocol]
  summary: A protocol for agent gateways.
  updated_at: 2026-06-01
- name: Box Runner
  repo_url: https://example.invalid/box-runner
  category: sandbox
  summary: Isolated runs.
  updated_at: 2026-06-08
- name: Score Kit
  repo_url: https://example.invalid/score-kit
  category: evaluation
  summary: Benchmarks.
  updated_at: 2026-06-08
"#;

    #[tokio::test]
    async fn harness_radar_route_exposes_sources_and_capability_map() {
        crate::scratch_state::use_scratch_state();
        if !with_watch_list("harness_radar_route_exposes_sources_and_capability_map") {
            return;
        }
        let app = crate::api::build_router(DaemonState::new(""));
        let (status, json) =
            json_request(app, "GET", "/runtime/harness-radar", serde_json::json!({})).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["sources"][0]["id"], "awesome-agent-harness");
        assert_eq!(json["sources"][0]["cadence"], "weekly");
        assert_eq!(json["sources"][0]["snapshotUpdatedAt"], "2026-06-08");
        assert_eq!(json["sources"][0]["minEntries"], 4);
        assert!(json["capabilities"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("execution-sandbox")));
        assert!(json["capabilities"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("protocol-contracts")));
        assert!(json["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["projectName"] == "Open Protocol"));
        assert!(
            json["capabilityMap"]["protocol-contracts"]
                .as_u64()
                .unwrap()
                > 0
        );
        assert!(json["proposals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|proposal| proposal["capability"] == "protocol-contracts"));
        assert_eq!(json["validations"][0]["sourceId"], "awesome-agent-harness");
        assert_eq!(json["validations"][0]["status"], "pass");
        assert_eq!(json["validations"][0]["entryCount"], 4);
        assert_eq!(
            json["validations"][0]["missingCapabilities"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
        assert!(json["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|change| change["projectName"] == "New Agent" && change["status"] == "new"));
        assert!(json["changes"].as_array().unwrap().iter().any(|change| {
            change["projectName"] == "Open Protocol"
                && change["status"] == "changed"
                && change["changedFields"]
                    .as_array()
                    .unwrap()
                    .contains(&serde_json::json!("summary"))
        }));
    }

    #[tokio::test]
    async fn harness_radar_proposal_can_be_promoted_to_learning_queue_once() {
        crate::scratch_state::use_scratch_state();
        if !with_watch_list("harness_radar_proposal_can_be_promoted_to_learning_queue_once") {
            return;
        }
        let app = crate::api::build_router(DaemonState::new(""));

        let (radar_status, radar) = json_request(
            app.clone(),
            "GET",
            "/runtime/harness-radar",
            serde_json::json!({}),
        )
        .await;
        assert_eq!(radar_status, StatusCode::OK);
        let proposal_id = radar["proposals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|proposal| proposal["capability"] == "protocol-contracts")
            .and_then(|proposal| proposal["id"].as_str())
            .expect("protocol-contracts radar proposal")
            .to_string();

        let (promote_status, promoted) = json_request(
            app.clone(),
            "POST",
            &format!("/runtime/harness-radar/proposals/{proposal_id}/promote"),
            serde_json::json!({}),
        )
        .await;
        assert_eq!(promote_status, StatusCode::OK);
        assert_eq!(promoted["id"], proposal_id);
        assert_eq!(promoted["kind"], "HarnessRule");
        assert_eq!(promoted["status"], "Candidate");
        assert!(promoted["evidence"]
            .as_str()
            .unwrap()
            .contains("Open Protocol"));

        let (again_status, again) = json_request(
            app.clone(),
            "POST",
            &format!("/runtime/harness-radar/proposals/{proposal_id}/promote"),
            serde_json::json!({}),
        )
        .await;
        assert_eq!(again_status, StatusCode::OK);
        assert_eq!(again["id"], proposal_id);

        let (learning_status, learning) =
            json_request(app, "GET", "/runtime/learning", serde_json::json!({})).await;
        assert_eq!(learning_status, StatusCode::OK);
        assert_eq!(
            learning
                .as_array()
                .unwrap()
                .iter()
                .filter(|proposal| proposal["id"] == proposal_id)
                .count(),
            1
        );
    }
}
