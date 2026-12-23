//! A network path named by a caller is refused from its text. A look at the disk would answer
//! "no such file" instead, and on Windows it would already have contacted that server.

use rightkit_media_gen::{caller_path::REFUSED, Context};
use rightkit_media_gen_approvals::{eyes, handle};
use serde_json::json;

#[test]
fn commands_refuse_a_network_path_before_the_disk() {
    let ctx = Context::new(std::env::temp_dir().join("rk-eyes-network-paths-unused"));
    for net in [
        r"\\server\share\a.png",
        "//server/share/a.png",
        r"\/server\share\a.png",
        r"\\?\UNC\server\share\a.png",
        r"\??\UNC\server\share\a.png",
    ] {
        for (name, input) in [
            ("studio.eyes.status", json!({"path": net})),
            ("studio.blender.spec.preflight", json!({"path": net})),
            (
                "studio.eyes.export_check",
                json!({"review_mode": "human", "paths": [net]}),
            ),
        ] {
            let answer = if name.starts_with("studio.eyes.") {
                eyes::handle(&ctx, name, &input)
            } else {
                handle(&ctx, name, &input)
            };
            let refused = answer.unwrap_err();
            assert_eq!(refused.message, REFUSED, "{name} {net}");
        }
    }
}
