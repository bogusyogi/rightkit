use crate::caller_path::REFUSED;
use crate::Context;
use serde_json::json;

/// Every command refuses the path by its text: a look at the disk would answer "not found".
#[test]
fn commands_refuse_a_network_path_before_the_disk() {
    let ctx = Context::new(std::env::temp_dir().join("rightkit-caller-path-unused"));
    let net = "//server/share/a.wav";
    let voices = crate::voices::handle;
    let answers = [
        crate::import::import_asset_command(
            &ctx,
            &json!({"path": net, "origin": "supplied"}),
            true,
        ),
        crate::library::delete_asset_command(&ctx, &json!({"path": net})),
        voices(
            &ctx,
            "studio.voices.import_voiceright",
            &json!({"source_dir": net}),
        ),
        voices(
            &ctx,
            "studio.voices.clone_local",
            &json!({"consent": true, "name": "A", "audio_path": net}),
        ),
        voices(
            &ctx,
            "studio.voices.clone_elevenlabs",
            &json!({"consent": true, "name": "A", "audio_path": net}),
        ),
        voices(
            &ctx,
            "studio.voices.export",
            &json!({"format": "wav", "path": net}),
        ),
    ];
    for (n, answer) in answers.into_iter().enumerate() {
        assert_eq!(answer.unwrap_err().message, REFUSED, "command {n}");
    }
}
