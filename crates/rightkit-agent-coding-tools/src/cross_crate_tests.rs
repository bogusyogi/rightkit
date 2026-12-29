//! Tests of tools from the lower crates against the built registry.

mod tool_search {
    use crate::{Tool, ToolContext};
    use serde_json::{json, Value};
    #[allow(unused_imports)]
    use crate::registry::{ModelToolInterface, ToolRegistry};
    #[allow(unused_imports)]
    use crate::tool_search::*;
    use rightkit_agent_policy::{PermissionMode, WorkspaceTrust};
    use tempfile::tempdir;

    fn ctx() -> ToolContext {
        let dir = tempdir().unwrap();
        ToolContext::new(
            "s1",
            dir.path(),
            PermissionMode::Bypass,
            WorkspaceTrust::Trusted,
        )
    }

    #[tokio::test]
    async fn registry_built_query_result_carries_capability_descriptor() {
        let registry =
            ToolRegistry::build_default().with_model_interface(ModelToolInterface::FixedV1);
        let tool = registry.get("tool_search").expect("tool_search registered");
        let result = tool.execute(json!({"query": "read_file"}), &ctx()).await;
        assert!(!result.is_error, "query failed: {}", result.content);
        assert!(result.content.len() <= QUERY_RESULT_MAX_BYTES);
        let entries: Value = serde_json::from_str(&result.content).unwrap();
        let entry = entries
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["name"] == "read_file")
            .expect("read_file in results");

        let descriptor = registry.capability_descriptor("read_file").unwrap();
        assert_eq!(entry["capability"], descriptor.id);
        assert_eq!(entry["capability"], "tool:read_file");
        assert_eq!(entry["schema_digest"], descriptor.schema_digest);
        assert_eq!(entry["input_schema"], descriptor.input_schema);
        assert_eq!(entry["read_only"], true);
        assert_eq!(entry["availability"], "available");
        assert!(entry["description"].is_string());
    }

    #[tokio::test]
    async fn tool_search_default_registry_keeps_legacy_queried_shape() {
        let registry = ToolRegistry::build_default();
        let tool = registry.get("tool_search").expect("tool_search registered");
        let result = tool.execute(json!({"query": "read_file"}), &ctx()).await;
        assert!(!result.is_error, "query failed: {}", result.content);
        assert!(result.content.len() <= CATALOG_DUMP_MAX_BYTES);
        let entries: Value = serde_json::from_str(&result.content).unwrap();
        for entry in entries.as_array().unwrap() {
            if entry["name"].is_string() {
                let mut keys: Vec<&str> = entry
                    .as_object()
                    .unwrap()
                    .keys()
                    .map(String::as_str)
                    .collect();
                keys.sort_unstable();
                assert_eq!(keys, ["description", "name"]);
            }
        }
        assert!(entries
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["name"] == "read_file"));
    }
}

#[cfg(feature = "host")]
mod media_tools {
    use crate::Tool;
    #[allow(unused_imports)]
    use crate::registry::{ModelToolInterface, ToolRegistry};
    #[allow(unused_imports)]
    use crate::media_tools::*;

    #[test]
    fn media_tool_is_excluded_when_not_in_allow_list() {
        let reg = ToolRegistry::build_for_allowed(&["shell".to_string()]);
        let names: Vec<&str> = reg.all().iter().map(|t| t.name()).collect();
        for name in MEDIA_TOOL_NAMES {
            assert!(
                !names.contains(name),
                "media tool `{name}` must not be implied by shell authority"
            );
        }
    }

    #[test]
    fn media_allow_list_includes_media_without_shell() {
        let reg = ToolRegistry::build_for_allowed(&["media".to_string()]);
        let names: Vec<&str> = reg.all().iter().map(|t| t.name()).collect();
        for name in MEDIA_TOOL_NAMES {
            assert!(names.contains(name), "media grant should include `{name}`");
        }
        assert!(!names.contains(&"shell"));
    }
}
