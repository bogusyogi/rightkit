use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rightkit_media_gen::{Context, DEFAULT_DB_FILE_NAME};
use rightkit_media_gen_models::{blender, governor, handle, hardware, sdcpp, wan2gp, COMMANDS};
use serde_json::json;

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rk-media-gen-models-{label}-{}-{id}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn test_context(dir: &TempDir) -> Context {
    Context {
        data_dir: dir.path().to_path_buf(),
        credentials: None,
        library_override: None,
        db_file_name: DEFAULT_DB_FILE_NAME.to_string(),
    }
}

#[test]
fn external_runtime_setup_rows_match_host_prefix_and_drop_worker_path_env() {
    // Regression for 53b2ac09b2 & 5336e5a2d3: Blender setup dropped worker_path_env and names
    // host-prefixed env vars; Wan2GP setup names host-prefixed dir and python env vars.
    let blender_info = blender::install_guidance("blender-cycles");
    assert_eq!(blender_info["state"], "external");
    assert_eq!(blender_info["installable"], false);
    assert_eq!(blender_info["setup"]["download_available"], false);
    assert!(
        blender_info["setup"].get("worker_path_env").is_none(),
        "worker_path_env must remain absent from Blender setup"
    );
    let blender_env = blender_info["setup"]["blender_path_env"]
        .as_str()
        .expect("blender_path_env string");
    assert!(blender_env.ends_with("_BLENDER_PATH"), "got {blender_env}");

    // Regression for 745281357c: blank worker_install_recipe is rejected.
    let err = blender::set_worker_install_recipe("   ").expect_err("blank recipe must fail");
    assert_eq!(err, "   ");

    let wan_info = wan2gp::install_guidance("wan2gp-t2v");
    assert_eq!(wan_info["state"], "external");
    assert_eq!(wan_info["installable"], false);
    assert_eq!(wan_info["setup"]["download_available"], false);
    let wan_dir_env = wan_info["setup"]["wan2gp_dir_env"]
        .as_str()
        .expect("wan2gp_dir_env string");
    let wan_py_env = wan_info["setup"]["python_env"]
        .as_str()
        .expect("python_env string");
    assert!(wan_dir_env.contains("WAN2GP"), "got {wan_dir_env}");
    assert!(wan_py_env.contains("WAN2GP"), "got {wan_py_env}");
    assert!(wan_info["setup"]["install_recipe"]
        .as_str()
        .expect("install_recipe")
        .contains(wan_dir_env));
}

#[test]
fn hardware_local_fit_and_governor_peak_estimate_respect_measured_profiles_and_rental_routes() {
    let hw_mac = json!({
        "os": "macos",
        "arch": "aarch64",
        "memory_gb": 24.0,
        "gpus": [{"name": "Apple M6", "vram_gb": 24.0, "unified": true, "backends": ["metal"]}],
        "profile": "macos-24gb-unified",
        "source": "override"
    });
    let hw_small = json!({
        "os": "linux",
        "arch": "x86_64",
        "memory_gb": 4.0,
        "gpus": [],
        "profile": "linux-4gb-cpu",
        "source": "override"
    });

    let voice_entry = json!({
        "id": "qwen3-tts-0.6b-q8_0",
        "engine_kind": "native-bundled",
        "requirements": {"memory_gb": 8.0},
        "measured": [
            {"profile": "macos-24gb-unified", "peak_rss_gb": 2.3}
        ]
    });
    assert_eq!(
        governor::peak_estimate_gb(&voice_entry, "macos-24gb-unified"),
        Some(2.3)
    );
    assert_eq!(
        governor::peak_estimate_gb(&voice_entry, "linux-4gb-cpu"),
        Some(8.0)
    );

    let fit_measured = hardware::local_fit(&voice_entry, &hw_mac);
    assert_eq!(fit_measured["fit"], "measured");
    let fit_unsupported = hardware::local_fit(&voice_entry, &hw_small);
    assert_eq!(fit_unsupported["fit"], "unsupported");

    let rented_entry = json!({
        "id": "wan2.2-ti2v-5b",
        "engine_kind": "rented-remote",
        "requirements": {"vram_gb": 24.0},
        "measured": []
    });
    let fit_rented = hardware::local_fit(&rented_entry, &hw_mac);
    assert_eq!(fit_rented["fit"], "rental_only");

    let api = hardware::api_fit(&json!(0.05));
    assert_eq!(api["fit"], "api");
    assert_eq!(api["est_usd"], json!(0.05));
}

#[test]
fn route_commands_validate_inputs_and_persist_per_capability() {
    let dir = TempDir::new("routes");
    let ctx = test_context(&dir);

    let initial = handle(&ctx, "studio.models.route.get", &json!({})).expect("route.get");
    assert!(initial["routes"].is_object());
    assert!(initial["capabilities"].is_array());

    let bad_cap = handle(
        &ctx,
        "studio.models.route.set",
        &json!({"capability": "teleport", "route": "local"}),
    )
    .expect_err("unknown capability must fail");
    assert_eq!(bad_cap.code, "invalid_input");

    let bad_route = handle(
        &ctx,
        "studio.models.route.set",
        &json!({"capability": "voice", "route": "carrier_pigeon"}),
    )
    .expect_err("invalid route must fail");
    assert_eq!(bad_route.code, "invalid_input");

    let updated = handle(
        &ctx,
        "studio.models.route.set",
        &json!({
            "capability": "voice",
            "route": "local",
            "model": "qwen3-tts-0.6b-q8_0",
            "revision": "qts-1"
        }),
    )
    .expect("valid route.set");
    assert_eq!(updated["routes"]["voice"]["route"], "local");
    assert_eq!(updated["routes"]["voice"]["model"], "qwen3-tts-0.6b-q8_0");

    let reloaded = handle(&ctx, "studio.models.route.get", &json!({})).expect("route.get reload");
    assert_eq!(reloaded["routes"]["voice"]["route"], "local");
    assert_eq!(reloaded["routes"]["voice"]["revision"], "qts-1");
}

#[test]
fn command_dispatch_handles_describe_install_governor_rollback_and_errors() {
    let dir = TempDir::new("dispatch");
    let ctx = test_context(&dir);

    assert!(COMMANDS.contains(&"studio.models.catalog"));
    assert!(COMMANDS.contains(&"studio.models.governor.acquire"));

    let unknown_cmd = handle(&ctx, "studio.models.does_not_exist", &json!({}))
        .expect_err("unknown command must error");
    assert_eq!(unknown_cmd.code, "unknown_command");

    let missing_model = handle(&ctx, "studio.models.describe", &json!({"id": "no-such-id"}))
        .expect_err("missing model must error");
    assert_eq!(missing_model.code, "model_not_found");

    let described = handle(
        &ctx,
        "studio.models.describe",
        &json!({"id": "qwen3-tts-0.6b-q8_0"}),
    )
    .expect("describe bundled voice model");
    assert_eq!(described["entry"]["engine"], "qts");
    assert_eq!(described["installable"], true);

    let rental_install = handle(
        &ctx,
        "studio.models.install",
        &json!({"id": "wan2.2-ti2v-5b"}),
    )
    .expect("rented model reports honest rental guidance");
    assert_eq!(rental_install["state"], "rental");

    let rental_unload = handle(
        &ctx,
        "studio.models.unload",
        &json!({"id": "wan2.2-ti2v-5b"}),
    )
    .expect_err("rented unload must direct caller to worker.action");
    assert_eq!(rental_unload.code, "invalid_input");

    let no_need = handle(
        &ctx,
        "studio.models.governor.acquire",
        &json!({"job": "j1"}),
    )
    .expect_err("acquire without need_gb or model_id must fail");
    assert_eq!(no_need.code, "invalid_input");

    let queued = handle(
        &ctx,
        "studio.models.governor.acquire",
        &json!({"job": "huge", "need_gb": 1_000_000.0, "unload_idle": false}),
    )
    .expect("impossible memory demand must queue honestly");
    assert_eq!(queued["admitted"], false);
    assert_eq!(queued["state"], "queued");

    let missing_grant = handle(
        &ctx,
        "studio.models.governor.release",
        &json!({"grant": "gov-missing"}),
    )
    .expect_err("unknown grant must fail");
    assert_eq!(missing_grant.code, "not_found");

    let missing_rt = handle(
        &ctx,
        "studio.models.governor.unload",
        &json!({"runtime": "nonexistent-rt"}),
    )
    .expect_err("unknown runtime must fail");
    assert_eq!(missing_rt.code, "not_found");

    let rollback_err = sdcpp::rollback("any-profile").expect_err("sdcpp has no rollback");
    assert_eq!(rollback_err.code, "no_rollback");
}
