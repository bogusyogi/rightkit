#[cfg(test)]
mod tests_harness_radar {
    use super::tests_support::*;
    use super::*;

    #[tokio::test]
    async fn harness_radar_refresh_schedule_upserts_safe_research_job() {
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
}
