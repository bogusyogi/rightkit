//! A caller's network or device path is refused by its text, before the disk is asked: a look at
//! the disk would answer "not found" instead.

use std::path::PathBuf;

use rightkit_media_gen::caller_path::REFUSED;
use rightkit_media_pipeline::{brief, handle, Context, GenResult};
use serde_json::{json, Value};

const BAD: [&str; 4] = [
    r"\\server\share\a.png",
    "//server/share/a.png",
    r"\/server\share\a.png",
    r"\\?\UNC\server\share\a.png",
];

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "rightkit-pipeline-path-{name}-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn call(ctx: &Context, name: &str, input: Value) -> GenResult<Value> {
    handle(ctx, name, &input).expect("a command of this crate")
}

#[track_caller]
fn refused(answer: GenResult<Value>, key: &str) {
    let message = answer.expect_err(key).message;
    assert!(
        message.contains(REFUSED) && message.contains(key),
        "{key}: {message}"
    );
}

fn workflow() -> Value {
    json!({
        "kind": "pipeline_workflow", "schema_version": "1.0.0", "id": "wf", "inputs": {},
        "steps": [{ "id": "copy", "kind": "export", "native": "export_text", "depends_on": [] }],
    })
}

#[test]
fn direct_commands_refuse_a_network_path_at_its_field() {
    let temp = Temp::new("direct");
    let ctx = Context::new(temp.0.clone());
    for bad in BAD {
        for (name, input, key) in [
            ("probe", json!({ "path": bad }), "path"),
            (
                "compose",
                json!({ "inputs": [{ "path": bad }] }),
                "inputs.path",
            ),
            ("compose", json!({ "audio_path": bad }), "audio_path"),
            ("compose", json!({ "music_path": bad }), "music_path"),
            (
                "compose",
                json!({ "subtitles_path": bad }),
                "subtitles_path",
            ),
            ("compose", json!({ "out_dir": bad }), "out_dir"),
            ("compose", json!({ "out_path": bad }), "out_path"),
            ("transcribe", json!({ "audio_path": bad }), "audio_path"),
            ("transcribe", json!({ "model": bad }), "model"),
            ("transcribe", json!({ "out_dir": bad }), "out_dir"),
            ("dubbing_plan", json!({ "out_dir": bad }), "out_dir"),
            (
                "dubbing_plan",
                json!({ "segments": [{ "audio_path": bad }] }),
                "segments.audio_path",
            ),
            ("cutright_finish", json!({ "shots": [bad] }), "shots"),
            (
                "cutright_finish",
                json!({ "video_path": bad }),
                "video_path",
            ),
            (
                "cutright_finish",
                json!({ "voice_path": bad }),
                "voice_path",
            ),
            (
                "cutright_finish",
                json!({ "music_path": bad }),
                "music_path",
            ),
            (
                "cutright_finish",
                json!({ "sfx": [{ "path": bad }] }),
                "sfx.path",
            ),
            (
                "cutright_finish",
                json!({ "project_dir": bad }),
                "project_dir",
            ),
            ("cutright_finish", json!({ "out_name": bad }), "out_name"),
            (
                "cutright_finish",
                json!({ "engine_path": bad }),
                "engine_path",
            ),
            ("run_get", json!({ "run_id": bad }), "run_id"),
            ("step_begin", json!({ "run_id": bad }), "run_id"),
        ] {
            refused(call(&ctx, &format!("studio.pipelines.{name}"), input), key);
        }
        for (input, key) in [
            (json!({ "project": bad, "input": "brief.json" }), "project"),
            (json!({ "project": "project", "input": bad }), "input"),
        ] {
            refused(brief::run_input(&ctx, &input, true), key);
        }
        let out = call(
            &ctx,
            "studio.production.brand_check",
            json!({ "logo_path": bad }),
        )
        .unwrap();
        assert_eq!(out["locks"]["logo"]["exists"], false, "{bad}");
    }
}

#[test]
fn run_inputs_are_refused_on_create_change_settle_and_resume() {
    let temp = Temp::new("runs");
    let ctx = Context::new(temp.0.clone());
    let create = |inputs: Value| {
        call(
            &ctx,
            "studio.pipelines.run_create",
            json!({ "workflow": workflow(), "inputs": inputs }),
        )
    };
    let local = temp.0.join("a.png").to_string_lossy().into_owned();
    let run = create(json!({ "source_media": local, "asset_paths": [local] })).unwrap();
    let run_id = run["run_id"].as_str().unwrap().to_string();
    let ids = json!({ "run_id": run_id, "step_id": "copy" });
    let with = |key: &str, value: Value| {
        let mut input = ids.clone();
        input[key] = value;
        input
    };
    for bad in BAD {
        for key in [
            "source_media",
            "audio_path",
            "music_path",
            "subtitles_path",
            "whisper_model",
            "cutright_engine",
            "asset_paths",
            "image_paths",
        ] {
            refused(create(json!({ key: bad })), key);
        }
        refused(
            create(json!({ "asset_paths": [local, bad] })),
            "asset_paths",
        );
        refused(
            create(json!({ "image_paths": format!("a.png, {bad}") })),
            "image_paths",
        );
        refused(create(json!({ "sfx": [{ "path": bad }] })), "sfx.path");
        refused(
            call(
                &ctx,
                "studio.pipelines.step_retry",
                with("inputs", json!({ "audio_path": bad })),
            ),
            "audio_path",
        );
        let mut settle = with("assets", json!([{ "path": bad }]));
        settle["status"] = json!("succeeded");
        refused(
            call(&ctx, "studio.pipelines.step_settle", settle),
            "assets.path",
        );
    }
    // A run stored before the check is refused when its step begins.
    let file = temp.0.join("pipelines/runs").join(&run_id).join("run.json");
    for bad in BAD {
        let mut stored: Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        stored["inputs"]["source_media"] = json!(bad);
        std::fs::write(&file, stored.to_string()).unwrap();
        refused(
            call(&ctx, "studio.pipelines.step_begin", ids.clone()),
            "source_media",
        );
    }
}

/// A run id names a folder and a step id names files in it.
#[test]
fn an_id_cannot_lead_out_of_the_runs_folder() {
    let temp = Temp::new("ids");
    let ctx = Context::new(temp.0.clone());
    let outside = temp.0.join("pipelines/outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::create_dir_all(temp.0.join("pipelines/runs")).unwrap();
    std::fs::write(outside.join("run.json"), r#"{"run_id":"outside"}"#).unwrap();
    let not_plain = |answer: GenResult<Value>, key: &str| {
        let message = answer.expect_err(key).message;
        assert!(
            message.contains("not a plain name") && message.contains(key),
            "{message}"
        );
    };
    for id in [
        "../outside",
        "..",
        "a/../../outside",
        "sub/run",
        r"..\outside",
    ] {
        let read = call(&ctx, "studio.pipelines.run_get", json!({ "run_id": id }));
        not_plain(read, "run_id");
        let mut workflow = workflow();
        workflow["steps"][0]["id"] = json!(id);
        let created = call(
            &ctx,
            "studio.pipelines.run_create",
            json!({ "workflow": workflow, "inputs": {} }),
        );
        not_plain(created, "steps.id");
        let finished = call(
            &ctx,
            "studio.pipelines.cutright_finish",
            json!({ "out_name": id }),
        );
        not_plain(finished, "out_name");
    }
}

#[cfg(feature = "motion")]
#[test]
fn motion_render_refuses_a_network_folder() {
    let host =
        rightkit_media_pipeline::motion::Host::new(std::sync::Arc::new(|_: &str, _: Value| {}));
    for bad in BAD {
        for (key, mut input) in [
            ("project_dir", json!({ "project_dir": bad })),
            (
                "out_dir",
                json!({ "project_dir": "project", "out_dir": bad }),
            ),
        ] {
            input["operator_approved"] = json!(true);
            input["width"] = json!(640);
            input["height"] = json!(360);
            refused(host.dispatch("render", &input), key);
        }
    }
}

/// The user may keep the library on a share; its own files stay usable, its neighbours do not.
#[test]
fn a_file_of_the_library_on_a_share_is_accepted() {
    let temp = Temp::new("library");
    let ctx = Context::new(temp.0.clone()).with_library_dir(PathBuf::from("//server/media"));
    let create = |path: &str| {
        call(
            &ctx,
            "studio.pipelines.run_create",
            json!({ "workflow": workflow(), "inputs": { "source_media": path } }),
        )
    };
    create("//server/media/a/a.mp4").unwrap();
    refused(create("//server/media/../other/a.mp4"), "source_media");
    // Windows would resolve the library folder here, which asks a server that does not exist.
    #[cfg(not(windows))]
    refused(create("//server/other/a.mp4"), "source_media");
}
