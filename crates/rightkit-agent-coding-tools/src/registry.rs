// Tool registry — owns the builtin catalog, scoped registrations, lazy
// promotion state, catalog generations, and toolset recommendations.
//
// Ordinary submodules (no shared include! scope): `native_types` defines
// `ToolRegistry` and the value types, `registry_impl` the methods and the
// builtin factory table, `lazy_loading` the deferred-promotion machinery,
// `catalog_generation` the snapshot/generation tracker, and
// `recommendation` the toolset-size advisory.
pub use crate::capability::{
    capability_schema_digest, enum_for_strict_validators, CapabilityDescriptor,
};

mod catalog_generation;
mod core_diet;
mod lazy_loading;
mod native_types;
mod recommendation;
mod registry_impl;

pub use catalog_generation::*;
pub use lazy_loading::*;
pub use native_types::*;
pub use recommendation::*;
pub use registry_impl::*;

#[cfg(test)]
mod fixed_interface_tests {
    use super::*;
    use crate::context::ToolContext;
    use crate::tool_trait::{Tool, ToolResult};
    use rightkit_agent_engine_protocol::{ToolCall, TranscriptMessage};
    use serde_json::{json, Value};

    struct ScopedStubTool {
        name: String,
    }

    #[async_trait::async_trait]
    impl Tool for ScopedStubTool {
        fn name(&self) -> &str {
            &self.name
        }

        fn description(&self) -> &str {
            "scoped stub"
        }

        fn input_schema(&self) -> Value {
            json!({"type": "object", "properties": {}})
        }

        fn is_read_only(&self) -> bool {
            true
        }

        async fn execute(&self, _args: Value, _ctx: &ToolContext) -> ToolResult {
            ToolResult::ok("stub")
        }
    }

    fn fixed_registry() -> ToolRegistry {
        ToolRegistry::build_default()
            .with_lazy_loading(true)
            .with_model_interface(ModelToolInterface::FixedV1)
    }

    fn def_names(defs: &[Value]) -> Vec<String> {
        defs.iter()
            .filter_map(|d| d["function"]["name"].as_str().map(str::to_string))
            .collect()
    }

    fn add_scoped_stubs(registry: &mut ToolRegistry, scope: &str, count: usize, base: usize) {
        let scope_id = RegistrationScopeId::new(scope);
        for i in 0..count {
            registry
                .register_scoped(
                    &scope_id,
                    Box::new(ScopedStubTool {
                        name: format!("stub_{base}_{i}"),
                    }),
                )
                .expect("register scoped stub");
        }
    }

    fn baseline_kernel_count(registry: &ToolRegistry) -> usize {
        registry
            .all()
            .iter()
            .filter(|t| !t.name().starts_with("stub_"))
            .count()
    }

    #[test]
    fn fixed_interface_defs_byte_identical_after_0_5_50_scoped_registrations() {
        let mut registry = fixed_registry();
        let promoted = PromotedToolState::default();
        let baseline = serde_json::to_vec(&fixed_v1_tool_defs(&registry)).unwrap();
        assert_eq!(
            baseline,
            serde_json::to_vec(&tool_defs_for_messages(&registry, &promoted)).unwrap()
        );
        assert_eq!(
            baseline,
            serde_json::to_vec(
                &tool_defs_for_messages_checked(&registry, &promoted).expect("budget ok")
            )
            .unwrap()
        );

        add_scoped_stubs(&mut registry, "mcp:a", 5, 0);
        assert_eq!(
            baseline,
            serde_json::to_vec(&tool_defs_for_messages_checked(&registry, &promoted).unwrap())
                .unwrap(),
            "5 scoped registrations must not change the fixed projection"
        );

        add_scoped_stubs(&mut registry, "mcp:b", 45, 5);
        assert_eq!(registry.all().len(), 50 + baseline_kernel_count(&registry));
        assert_eq!(
            baseline,
            serde_json::to_vec(&tool_defs_for_messages_checked(&registry, &promoted).unwrap())
                .unwrap(),
            "50 scoped registrations must not change the fixed projection"
        );
    }

    // Needs the `host` feature: `shell` is registered only under it, so the
    // fixed projection holds every kernel name only in a host build.
    #[cfg(feature = "host")]
    #[test]
    fn fixed_interface_defs_use_exact_canonical_kernel_order_and_live_subset() {
        let registry = fixed_registry();
        let defs = fixed_v1_tool_defs(&registry);
        assert_eq!(
            def_names(&defs),
            FIXED_V1_TOOL_NAMES
                .iter()
                .map(|s| s.to_string())
                .collect::<Vec<_>>(),
            "fixed defs must follow the canonical kernel order exactly"
        );
        assert!(!def_names(&defs).iter().any(|n| n == "github"));
        assert!(def_names(&defs).iter().any(|n| n == "exec"));
    }

    #[test]
    fn fixed_interface_omits_missing_kernel_names_from_live_subset() {
        let registry = ToolRegistry::new()
            .with_model_interface(ModelToolInterface::FixedV1)
            .with_lazy_loading(true);
        let defs = fixed_v1_tool_defs(&registry);
        assert_eq!(
            def_names(&defs),
            vec!["exec".to_string()],
            "unregistered kernel names are omitted; exec is admitted by the interface"
        );

        let mut registry = ToolRegistry::new()
            .with_model_interface(ModelToolInterface::FixedV1)
            .with_lazy_loading(true);
        registry.register(Box::new(ScopedStubTool {
            name: "read_file".to_string(),
        }));
        let defs = fixed_v1_tool_defs(&registry);
        assert_eq!(
            def_names(&defs),
            vec!["read_file".to_string(), "exec".to_string()]
        );
    }

    #[test]
    fn fixed_interface_legacy_promoted_still_promotes_through_tool_search() {
        let registry = ToolRegistry::build_default().with_lazy_loading(true);
        assert_eq!(
            registry.model_interface(),
            ModelToolInterface::LegacyPromoted
        );
        let promoted = PromotedToolState::default();
        let before = tool_defs_for_messages(&registry, &promoted);
        assert!(
            !def_names(&before).iter().any(|n| n == "github"),
            "deferred tools are absent before promotion"
        );

        let mut promoted = PromotedToolState::default();
        let messages = vec![
            TranscriptMessage::Assistant {
                id: "a1".into(),
                created_at: "t".into(),
                content: String::new(),
                reasoning_content: None,
                tool_calls: vec![ToolCall {
                    extra_content: None,
                    id: "ts-1".into(),
                    name: "tool_search".into(),
                    arguments_json: "{}".into(),
                }],
                pinned: false,
                origin: None,
            },
            TranscriptMessage::Tool {
                id: "r1".into(),
                created_at: "t".into(),
                tool_call_id: "ts-1".into(),
                summary: json!([{"name": "github"}]).to_string(),
                output: None,
                trust: None,
                is_error: false,
                pinned: false,
                process_id: None,
            },
        ];
        promoted.accumulate(&messages);
        let after = tool_defs_for_messages(&registry, &promoted);
        assert!(
            def_names(&after).iter().any(|n| n == "github"),
            "LegacyPromoted must surface the promoted deferred tool"
        );

        let fixed = fixed_registry();
        let fixed_after = tool_defs_for_messages(&fixed, &promoted);
        assert!(
            !def_names(&fixed_after).iter().any(|n| n == "github"),
            "FixedV1 ignores promotion history"
        );
    }

    #[test]
    fn fixed_interface_descriptor_reports_identity_digest_and_flags() {
        let registry = ToolRegistry::build_default();
        let descriptor = registry
            .capability_descriptor("read_file")
            .expect("read_file descriptor");
        assert_eq!(descriptor.id, "tool:read_file");
        assert_eq!(descriptor.name, "read_file");
        assert_eq!(descriptor.availability, "available");
        assert!(descriptor.read_only);
        assert_eq!(
            descriptor.input_schema,
            registry.get("read_file").unwrap().input_schema()
        );
        let expected = {
            let digest =
                rightkit_crypto::sha256(&serde_json::to_vec(&descriptor.input_schema).unwrap());
            rightkit_crypto::hex_encode(&digest)
        };
        assert_eq!(descriptor.schema_digest, expected);
        assert_eq!(descriptor.schema_digest.len(), 64);
        assert_eq!(
            descriptor.schema_digest,
            descriptor.schema_digest.to_lowercase()
        );
        assert!(registry.capability_descriptor("missing_tool").is_none());

        let descriptors = registry.capability_descriptors();
        let mut sorted = descriptors.clone();
        sorted.sort_by(|a, b| a.id.cmp(&b.id));
        assert_eq!(descriptors, sorted, "descriptors are sorted by id");

        let fixed = fixed_registry();
        assert!(fixed
            .capability_descriptors()
            .iter()
            .any(|d| d.id == "tool:exec"));
    }

    #[test]
    fn fixed_interface_gates_exec_membership() {
        let legacy = ToolRegistry::build_default();
        assert_eq!(legacy.model_interface(), ModelToolInterface::LegacyPromoted);
        assert!(legacy.get("exec").is_none());
        assert!(!legacy
            .capability_descriptors()
            .iter()
            .any(|d| d.id == "tool:exec"));

        let narrow =
            ToolRegistry::build_for_allowed(&["read_file".to_string(), "exec".to_string()]);
        assert!(narrow.get("exec").is_none());

        let mobile = ToolRegistry::build_for_allowed_mobile(
            &["read_file".to_string()],
            MobileToolCapabilities::default(),
        );
        assert!(mobile.get("exec").is_none());

        let fixed = fixed_registry();
        assert_eq!(
            fixed
                .all()
                .iter()
                .filter(|tool| tool.name() == "exec")
                .count(),
            1
        );
        assert!(def_names(&fixed_v1_tool_defs(&fixed))
            .iter()
            .any(|name| name == "exec"));

        let reselected = fixed_registry().with_model_interface(ModelToolInterface::FixedV1);
        assert_eq!(
            reselected
                .all()
                .iter()
                .filter(|tool| tool.name() == "exec")
                .count(),
            1
        );

        let back_to_legacy =
            fixed_registry().with_model_interface(ModelToolInterface::LegacyPromoted);
        assert!(back_to_legacy.get("exec").is_none());

        let mut denied = fixed_registry();
        denied.remove("exec");
        assert!(denied.get("exec").is_none());
        assert!(!def_names(&fixed_v1_tool_defs(&denied))
            .iter()
            .any(|name| name == "exec"));
    }

    #[test]
    fn fixed_interface_refuses_scoped_exec_registration() {
        let mut registry = ToolRegistry::build_default();
        let scope = RegistrationScopeId::new("plugin:foreign");
        let error = registry
            .register_scoped(
                &scope,
                Box::new(ScopedStubTool {
                    name: "exec".to_string(),
                }),
            )
            .expect_err("scoped exec registration must be refused");
        assert!(matches!(
            error,
            ScopedRegistrationError::ShadowsBuiltin { ref tool } if tool == "exec"
        ));
        assert!(registry.get("exec").is_none());
    }

    #[test]
    fn fixed_interface_replaces_foreign_exec_with_builtin_handler() {
        let mut registry = ToolRegistry::build_default();
        registry.register(Box::new(ScopedStubTool {
            name: "exec".to_string(),
        }));
        assert_eq!(registry.get("exec").unwrap().description(), "scoped stub");

        let registry = registry.with_model_interface(ModelToolInterface::FixedV1);
        let execs: Vec<&str> = registry
            .all()
            .iter()
            .filter(|tool| tool.name() == "exec")
            .map(|tool| tool.description())
            .collect();
        assert_eq!(execs, vec![crate::exec::EXEC_TOOL_DESCRIPTION]);

        let reselected = registry.with_model_interface(ModelToolInterface::FixedV1);
        assert_eq!(
            reselected
                .all()
                .iter()
                .filter(|tool| tool.name() == "exec")
                .count(),
            1
        );
        assert_eq!(
            reselected.get("exec").unwrap().description(),
            crate::exec::EXEC_TOOL_DESCRIPTION
        );
    }

    #[test]
    fn fixed_interface_resolve_capability_distinguishes_failure_modes() {
        let registry = ToolRegistry::build_default();
        let descriptor = registry.capability_descriptor("read_file").unwrap();

        let err = registry
            .resolve_capability("read_file", &descriptor.schema_digest)
            .err()
            .unwrap();
        assert!(err.contains("invalid capability id"), "{err}");

        let err = registry
            .resolve_capability("tool:missing_tool", &descriptor.schema_digest)
            .err()
            .unwrap();
        assert!(err.contains("unavailable"), "{err}");

        let err = registry
            .resolve_capability("tool:read_file", "0".repeat(64).as_str())
            .err()
            .unwrap();
        assert!(err.contains("stale schema digest"), "{err}");

        let tool = registry
            .resolve_capability("tool:read_file", &descriptor.schema_digest)
            .expect("exact id + digest resolves");
        assert_eq!(tool.name(), "read_file");
    }
}

#[cfg(test)]
mod registry_tests {
    use super::*;
    use crate::tool_trait::Tool;

    #[cfg(feature = "code-mode")]
    #[test]
    fn factory_keys_match_registered_names() {
        // CQ-16: the descriptor table keys are the selection surface — a key
        // that drifts from the tool's registered name() silently breaks
        // select-first builds for that tool.
        let mut built = 0usize;
        for (key, available, factory) in ToolRegistry::builtin_tool_factories() {
            if !available() {
                continue;
            }
            let Some(tool) = factory() else { continue };
            assert_eq!(
                tool.name(),
                key,
                "factory key must equal the tool's registered name"
            );
            built += 1;
        }
        // `tool_search` is generated from the catalog, while `run_program` is
        // constructed with a handle to the registry it invokes.
        let names: std::collections::HashSet<_> = ToolRegistry::build_default()
            .all()
            .iter()
            .map(|tool| tool.name().to_string())
            .collect();
        assert!(names.contains("run_program"));
        assert_eq!(
            built + 2,
            names.len(),
            "catalog has exactly two non-descriptor built-ins"
        );
    }

    #[test]
    fn unconfigured_wasm_is_neither_registered_nor_advertised() {
        // CQ-16: the WASM seam ships without a runtime — the tool must stay
        // out of every model-callable surface until one is configured, while
        // remaining constructible for the internal seam.
        let reg = ToolRegistry::build_default();
        assert!(
            reg.get("wasm_compute").is_none(),
            "unconfigured WASM runtime must not register"
        );
        assert!(
            !default_tool_capabilities()
                .iter()
                .any(|cap| cap.name == "wasm_compute"),
            "unconfigured WASM must not appear in capability metadata"
        );
        assert!(
            !default_tool_render_classes()
                .iter()
                .any(|(name, _)| name == "wasm_compute"),
            "unconfigured WASM must not appear in render-class metadata"
        );
        // Selection can still name it — availability, not the allow-list,
        // withholds it, so a future runtime flips one probe.
        let selected = ToolRegistry::build_for_allowed(&["wasm_compute".to_string()]);
        assert!(selected.get("wasm_compute").is_none());
        // The seam itself stays constructible and fails closed.
        let tool = crate::wasm_compute::WasmComputeTool::new();
        assert_eq!(tool.name(), "wasm_compute");
    }

    // Needs the `host` feature: the metadata table lists host-only tools
    // (`lsp`, `ocr`, `powershell`), which are declared only under `host`.
    #[cfg(feature = "host")]
    #[test]
    fn declared_metadata_matches_constructed_tools() {
        // Drift guard, availability-independent: every factory descriptor and
        // the generated tool_search must carry a metadata row that matches what
        // the constructed tool self-reports. Construction happens here in the
        // test only — production metadata queries stay construction-free.
        let meta: std::collections::BTreeMap<&str, (&str, bool)> = BUILTIN_CAPABILITY_META
            .iter()
            .map(|(name, description, read_only)| (*name, (*description, *read_only)))
            .collect();

        let mut declared = std::collections::HashSet::new();
        for (name, _available, build) in ToolRegistry::builtin_tool_factories() {
            declared.insert(name);
            let (description, read_only) = meta
                .get(name)
                .copied()
                .unwrap_or_else(|| panic!("missing metadata row for declared tool {name}"));
            let tool = build().unwrap_or_else(|| panic!("factory for {name} returned no tool"));
            assert_eq!(tool.name(), name);
            assert_eq!(
                description,
                tool.description(),
                "description drift for {name}"
            );
            assert_eq!(read_only, tool.is_read_only(), "read_only drift for {name}");
        }
        declared.insert("tool_search");
        let default_registry = ToolRegistry::build_default();
        let search = default_registry
            .get("tool_search")
            .expect("generated tool_search must register on a default build");
        let (description, read_only) = meta
            .get("tool_search")
            .copied()
            .expect("missing metadata row for tool_search");
        assert_eq!(description, search.description());
        assert_eq!(read_only, search.is_read_only());

        for name in meta.keys() {
            assert!(
                declared.contains(name),
                "metadata row for undeclared tool {name}"
            );
        }
    }

    #[test]
    fn advertised_set_matches_declared_available_tools() {
        // Availability contract: the advertised catalog is exactly the declared
        // tools whose probe passes on this host, plus generated tool_search. An
        // unavailable runtime advertises nothing; every advertised name must
        // carry a declared metadata row.
        let declared: std::collections::HashSet<&str> = BUILTIN_CAPABILITY_META
            .iter()
            .map(|(name, _, _)| *name)
            .collect();
        let mut expected: std::collections::HashSet<&str> = ToolRegistry::builtin_tool_factories()
            .into_iter()
            .filter(|(_, available, _)| available())
            .map(|(name, _, _)| name)
            .collect();
        expected.insert("tool_search");

        let advertised: std::collections::HashSet<String> = default_tool_capabilities()
            .into_iter()
            .map(|cap| cap.name)
            .collect();
        for name in &advertised {
            assert!(
                declared.contains(name.as_str()),
                "advertised {name} lacks a declared metadata row"
            );
            assert!(
                expected.contains(name.as_str()),
                "advertised {name} failed its availability probe on this host"
            );
        }
        for name in &expected {
            assert!(
                advertised.contains(*name),
                "available {name} is missing from advertised capabilities"
            );
        }
    }

    #[test]
    fn narrow_build_instantiates_only_selected_tools() {
        // CQ-16: build_for_allowed must produce exactly the permitted set —
        // identical membership to the old build-then-retain contract.
        let reg = ToolRegistry::build_for_allowed(&["read_file".to_string()]);
        let permitted = ToolRegistry::permitted_names_for(&["read_file".to_string()]);
        for name in reg.all().iter().map(|t| t.name()) {
            assert!(
                permitted.contains(name) || name == "tool_search",
                "{name} was instantiated outside the permitted set"
            );
        }
    }

    #[test]
    fn shell_allowed_registry_excludes_media_tools() {
        let reg = ToolRegistry::build_for_allowed(&["shell".into()]);
        for name in [
            "ocr",
            "transcribe",
            "web_extract",
            "media_fetch",
            "ffmpeg_extract",
        ] {
            assert!(
                reg.get(name).is_none(),
                "{name} must require a separate media grant"
            );
        }
    }

    // Needs the `host` feature: the media tools are registered only under it.
    #[cfg(feature = "host")]
    #[test]
    fn media_allowed_registry_includes_media_without_shell() {
        let reg = ToolRegistry::build_for_allowed(&["media".into()]);
        for name in [
            "ocr",
            "ocr_onnx",
            "web_extract",
            "media_fetch",
            "ffmpeg_extract",
        ] {
            assert!(reg.get(name).is_some(), "{name} should be granted by media");
        }
        assert!(reg.get("shell").is_none());
    }

    #[test]
    fn read_file_allowed_registry_includes_view_image() {
        let reg = ToolRegistry::build_for_allowed(&["read_file".into()]);
        assert!(
            reg.get("view_image").is_some(),
            "view_image should be available when read_file is allowed"
        );
    }

    #[test]
    fn removed_read_tool_result_is_gone_from_every_catalog_shape() {
        // CR-30: the default registry, the capability-ceiling registry (which
        // used to grant it via the `read_file` alias and ALWAYS_ON), and the
        // capabilities report must all have lost exactly this one entry.
        assert!(ToolRegistry::build_default()
            .get("read_tool_result")
            .is_none());
        assert!(ToolRegistry::build_for_allowed(&["read_file".into()])
            .get("read_tool_result")
            .is_none());
        assert!(!ToolRegistry::build_default()
            .capabilities()
            .iter()
            .any(|cap| cap.name == "read_tool_result"));
    }

    #[test]
    fn default_registry_omits_synthetic_output_tool() {
        let reg = ToolRegistry::build_default();
        assert!(
            reg.get("synthetic_output").is_none(),
            "synthetic output is for tests/evaluation, not normal agents"
        );
    }

    #[test]
    fn evaluation_registry_includes_synthetic_output_tool() {
        let reg = ToolRegistry::build_default_for_evaluation();
        assert!(reg.get("synthetic_output").is_some());
    }

    // Needs the `host` feature: `lsp` and `powershell`-gated entries are
    // searched here, and `lsp` is registered only under `host`.
    #[cfg(feature = "host")]
    #[tokio::test]
    async fn tool_search_reflects_default_registry_tools() {
        let dir = tempfile::TempDir::new().unwrap();
        let reg = ToolRegistry::build_default();
        let tool = reg.get("tool_search").expect("tool_search registered");
        let ctx = crate::context::ToolContext::new(
            "s1",
            dir.path(),
            rightkit_agent_policy::PermissionMode::Bypass,
            rightkit_agent_policy::WorkspaceTrust::Trusted,
        );
        let result = tool.execute(serde_json::json!({}), &ctx).await;

        assert!(!result.is_error);
        let tools: serde_json::Value = serde_json::from_str(&result.content).unwrap();
        let names: std::collections::HashSet<&str> = tools
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|tool| tool["name"].as_str())
            .collect();
        for name in ["lsp", "task_create", "mcp_call"] {
            let targeted = tool.execute(serde_json::json!({"query": name}), &ctx).await;
            assert!(!targeted.is_error);
            let targeted: serde_json::Value = serde_json::from_str(&targeted.content).unwrap();
            assert!(
                targeted
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|entry| entry["name"].as_str() == Some(name)),
                "tool_search should find {name}"
            );
        }
        // CR-30: exactly one schema entry left the catalog — the dedicated
        // `read_tool_result` retrieval tool. tool_search must no longer
        // advertise it; the replacement path (read_file at the virtual path)
        // is proven by
        // `externalized_result_retrievable_via_normal_file_read` in
        // tool_search.rs.
        assert!(
            !names.contains("read_tool_result"),
            "read_tool_result schema must be gone from the catalog"
        );
        // Ask for this one directly rather than reading `names`. The no-query
        // catalog is byte-capped at CATALOG_DUMP_MAX_BYTES and drops whole
        // entries past the cut, and `powershell` sorts beyond it — so its
        // absence from `names` says nothing about whether it is registered.
        let powershell_expected = crate::shell::powershell_available();
        let powershell_hit = tool
            .execute(serde_json::json!({"query": "powershell"}), &ctx)
            .await;
        assert!(!powershell_hit.is_error);
        let powershell_hit: serde_json::Value =
            serde_json::from_str(&powershell_hit.content).unwrap();
        let powershell_listed = powershell_hit
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["name"].as_str() == Some("powershell"));
        assert_eq!(
            powershell_listed, powershell_expected,
            "powershell must be searchable exactly when an interpreter exists"
        );
        assert!(
            !names.contains("synthetic_output"),
            "normal tool_search must not advertise synthetic_output"
        );
    }

    // Needs the `host` feature: plugin loading (`build_default_with_plugins`)
    // exists only under it.
    #[cfg(feature = "host")]
    #[test]
    fn registry_uses_plugin_tool_metadata() {
        let dir = tempfile::TempDir::new().unwrap();
        let plugin_dir = dir.path().join("plugins").join("fixture");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(plugin_dir.join("plugin.py"), "print('{}')").unwrap();
        std::fs::write(
            plugin_dir.join("plugin.json"),
            serde_json::json!({
                "id": "fixture",
                "name": "Fixture",
                "version": "1.0.0",
                "description": "fixture plugin",
                "entry": "plugin.py",
                "providesTools": ["fixture_tool"],
                "providesCommands": [],
                "tools": {
                    "fixture_tool": {
                        "description": "Inspect fixture metadata",
                        "readOnly": true,
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "value": { "type": "string" }
                            },
                            "required": ["value"]
                        }
                    }
                },
                "enabled": true
            })
            .to_string(),
        )
        .unwrap();

        let reg = ToolRegistry::build_default_with_plugins(dir.path().join("plugins"));
        let tool = reg.get("fixture_tool").expect("plugin tool registered");
        assert_eq!(tool.description(), "Inspect fixture metadata");
        assert!(tool.is_read_only());
        let schema = tool.input_schema();
        assert_eq!(schema["required"][0], "value");
        assert_eq!(schema["properties"]["value"]["type"], "string");
    }

    // Needs the `host` feature: plugin loading exists only under it.
    #[cfg(feature = "host")]
    #[tokio::test]
    async fn tool_search_reflects_enabled_plugin_tools() {
        let dir = tempfile::TempDir::new().unwrap();
        let plugin_dir = dir.path().join("plugins").join("fixture");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(plugin_dir.join("plugin.py"), "print('{}')").unwrap();
        std::fs::write(
            plugin_dir.join("plugin.json"),
            serde_json::json!({
                "id": "fixture",
                "name": "Fixture",
                "version": "1.0.0",
                "description": "fixture plugin",
                "entry": "plugin.py",
                "provides_tools": ["fixture_tool"],
                "provides_commands": [],
                "enabled": true
            })
            .to_string(),
        )
        .unwrap();

        let reg = ToolRegistry::build_default_with_plugins(dir.path().join("plugins"));
        let tool = reg.get("tool_search").expect("tool_search registered");
        let ctx = crate::context::ToolContext::new(
            "s1",
            dir.path(),
            rightkit_agent_policy::PermissionMode::Bypass,
            rightkit_agent_policy::WorkspaceTrust::Trusted,
        );
        let result = tool
            .execute(serde_json::json!({ "query": "fixture" }), &ctx)
            .await;

        assert!(!result.is_error);
        let tools: serde_json::Value = serde_json::from_str(&result.content).unwrap();
        assert!(tools
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"].as_str() == Some("fixture_tool")));
    }

    // Needs the `host` feature: plugin loading exists only under it.
    #[cfg(feature = "host")]
    #[test]
    fn registry_skips_disabled_plugin_tools() {
        let dir = tempfile::TempDir::new().unwrap();
        let plugin_dir = dir.path().join("plugins").join("fixture");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(plugin_dir.join("plugin.py"), "print('unused')").unwrap();
        std::fs::write(
            plugin_dir.join("plugin.json"),
            serde_json::json!({
                "id": "fixture",
                "name": "Fixture",
                "version": "1.0.0",
                "description": "fixture plugin",
                "entry": "plugin.py",
                "provides_tools": ["fixture_tool"],
                "provides_commands": [],
                "enabled": false
            })
            .to_string(),
        )
        .unwrap();

        let reg = ToolRegistry::build_default_with_plugins(dir.path().join("plugins"));
        assert!(reg.get("fixture_tool").is_none());
    }

    // Needs the `host` feature: `lsp` is granted by the `read_file` alias and
    // registered only under `host`.
    #[cfg(feature = "host")]
    #[test]
    fn build_for_allowed_caps_tools_and_keeps_meta() {
        // A read-only researcher: search + read + web, nothing else.
        let reg =
            ToolRegistry::build_for_allowed(&["read_file".into(), "search".into(), "web".into()]);
        assert!(reg.get("read_file").is_some());
        assert!(reg.get("lsp").is_some());
        assert!(reg.get("search").is_some());
        assert!(
            reg.get("web_search").is_some(),
            "web alias expands to web_search"
        );
        assert!(
            reg.get("browser_fetch").is_some(),
            "web alias expands to browser_fetch"
        );
        // Meta tools always present.
        assert!(reg.get("tool_search").is_some());
        assert!(reg.get("finalize_artifact").is_some());
        // Capability ceiling: no write, no shell, no spawning.
        assert!(reg.get("write_file").is_none());
        assert!(reg.get("shell").is_none());
        assert!(reg.get("powershell").is_none());
        assert!(reg.get("spawn_subagent").is_none());
    }

    #[test]
    fn build_for_allowed_git_alias_expands() {
        let reg = ToolRegistry::build_for_allowed(&["git".into()]);
        assert!(reg.get("git_read").is_some());
        assert!(reg.get("git_diff").is_some());
        assert!(reg.get("write_file").is_none());
    }

    #[test]
    fn every_builtin_tool_has_a_finite_render_class_and_unknown_is_generic() {
        let reg = ToolRegistry::build_default();
        for tool in reg.all() {
            let class = tool_render_class(tool.name());
            // No tool should ever be unclassified; unknown/dynamic tools are
            // explicitly Generic (bounded), never an unbounded fallback.
            assert!(
                matches!(
                    class,
                    ToolRenderClass::FileRead
                        | ToolRenderClass::FileWrite
                        | ToolRenderClass::Shell
                        | ToolRenderClass::Search
                        | ToolRenderClass::Network
                        | ToolRenderClass::Generic
                ),
                "tool {} has no render class",
                tool.name()
            );
        }
        assert_eq!(
            tool_render_class("some_mcp_tool_nobody_registered"),
            ToolRenderClass::Generic
        );
    }

    #[test]
    fn capabilities_are_sorted_by_category_then_name() {
        let reg = ToolRegistry::build_default();
        let caps = reg.capabilities();
        let read_file = caps
            .iter()
            .find(|cap| cap.name == "read_file")
            .expect("read_file capability");
        assert_eq!(read_file.category, "files");
        assert!(read_file.read_only);

        // The shell tool exists only with the `host` feature.
        #[cfg(feature = "host")]
        {
            let shell = caps
                .iter()
                .find(|cap| cap.name == "shell")
                .expect("shell capability");
            assert_eq!(shell.category, "execution");
            assert!(!shell.read_only);
        }
        #[cfg(not(feature = "host"))]
        assert!(caps.iter().all(|cap| cap.name != "shell"));

        assert!(caps.windows(2).all(|pair| {
            (pair[0].category.as_str(), pair[0].name.as_str())
                <= (pair[1].category.as_str(), pair[1].name.as_str())
        }));
    }

    #[test]
    fn collab_subagent_tools_are_registered_and_in_agents_toolset() {
        // P-11: followup_subagent, wait_for_subagents and interrupt_subagent
        // must be registered beside spawn_subagent, always available, and
        // grouped under the same "agents" toolset.
        let collab = [
            "spawn_subagent",
            "followup_subagent",
            "wait_for_subagents",
            "interrupt_subagent",
        ];
        let factory_names: std::collections::HashSet<&str> = ToolRegistry::builtin_tool_factories()
            .into_iter()
            .filter(|(_, available, _)| available())
            .map(|(name, _, _)| name)
            .collect();
        let reg = ToolRegistry::build_default();
        for name in collab {
            assert!(
                factory_names.contains(name),
                "{name} must have a registered factory"
            );
            assert!(
                reg.get(name).is_some(),
                "{name} must be present in the default registry"
            );
            assert_eq!(
                tool_category(name),
                "agents",
                "{name} must belong to the agents toolset"
            );
        }
    }
}
