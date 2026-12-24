//! The video hand-off is offered only when the video view can send it (audit viewright-044-1).

use rightkit_media_pipeline::{handle, Context};
use serde_json::{json, Value};

fn video(reference: &str) -> Value {
    // Building a plan writes nothing, so the folder is never made.
    let ctx = Context::new(std::env::temp_dir().join("rightkit-video-handoff-unused"));
    let input = json!({ "product_reference_path": reference });
    let built = handle(&ctx, "studio.production.build", &input)
        .expect("a command of this crate")
        .expect("a plan");
    built["handoff"]["video"].clone()
}

#[test]
fn a_reference_on_this_computer_blocks_the_video_and_a_web_address_does_not() {
    for local in ["/pictures/can.png", r"C:\pictures\can.png", "can.png"] {
        let video = video(local);
        assert_eq!(video["status"], "blocked", "{local}");
        assert!(
            video["reason"].as_str().unwrap().contains("https link"),
            "{local}"
        );
        assert!(video["request"]["params"].get("image_url").is_none());
    }
    let web = video("https://example.com/can.png");
    assert_ne!(web["status"], "blocked");
    assert_eq!(
        web["request"]["params"]["image_url"],
        "https://example.com/can.png"
    );
}
