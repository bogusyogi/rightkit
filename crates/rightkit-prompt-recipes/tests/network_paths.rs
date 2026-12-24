//! A network path named by a caller is refused from its text. A look at the disk would answer
//! "does not exist" instead, and on Windows it would already have contacted that server.
#![cfg(feature = "commands")]

use rightkit_media_gen::caller_path::REFUSED;
use rightkit_prompt_recipes::{dispatch, Context};
use serde_json::json;

#[test]
fn commands_refuse_a_network_path_before_the_disk() {
    let ctx = Context::new(std::env::temp_dir().join("rk-recipes-network-paths-unused"));
    for net in [
        r"\\server\share\a.png",
        "//server/share/a.png",
        r"\/server\share\a.png",
        r"\\?\UNC\server\share\a.png",
        r"\??\UNC\server\share\a.png",
    ] {
        for (name, input) in [
            ("studio.characters.add_image", json!({"path": net})),
            (
                "templates.save",
                json!({"name": "A", "prompt": "a", "base": {"path": net}}),
            ),
            (
                "studio.recipes.preview",
                json!({"prompt": "a", "references": [net]}),
            ),
            (
                "studio.video_templates.templates",
                json!({"venture": "na", "content_root": net}),
            ),
        ] {
            let refused = dispatch(&ctx, name, &input)
                .expect("a command of this crate")
                .unwrap_err();
            assert_eq!(refused.message, REFUSED, "{name} {net}");
        }
    }
}

#[test]
fn a_content_root_from_the_environment_is_refused_when_it_is_a_network_path() {
    // The default host variable; this test binary runs no other test that reads it.
    std::env::set_var("RIGHTKIT_CONTENT_ROOT", r"\\server\share\content");
    let ctx = Context::new(std::env::temp_dir().join("rk-recipes-env-root-unused"));
    let refused = dispatch(
        &ctx,
        "studio.video_templates.templates",
        &json!({"venture": "na"}),
    )
    .expect("a command of this crate")
    .unwrap_err();
    assert_eq!(refused.message, REFUSED);
    std::env::remove_var("RIGHTKIT_CONTENT_ROOT");
}
