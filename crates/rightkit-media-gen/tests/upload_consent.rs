//! Without a consent check from the host, no request uploads a local file or starts an unpriced
//! spend, whatever fields it carries. This program installs none.

use rightkit_media_gen::{api, avatars, Context};
use serde_json::{json, Value};
use std::path::PathBuf;

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("rightkit-consent-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn with(mut request: Value, fields: Value) -> Value {
    for (key, value) in fields.as_object().unwrap() {
        request[key] = value.clone();
    }
    request
}

#[test]
fn no_request_field_uploads_a_local_file() {
    let temp = Temp::new("upload");
    let ctx = Context::new(temp.0.join("data"));
    let image = temp.0.join("a.png");
    std::fs::write(&image, b"one").unwrap();
    let request = json!({
        "kind": "image", "provider": "nanobanana", "model": "nano-banana-2", "prompt": "a cup",
        "params": { "image_urls": [image.to_string_lossy()] },
    });

    let dry = api::generate(&ctx, &request, true).unwrap();
    assert_eq!(dry["requires_fal_upload_confirmation"], json!(true));

    let refused = api::generate(&ctx, &request, false).unwrap_err();
    assert_eq!(refused.code, "upload_confirmation_required");
    let details = refused.details.unwrap();
    assert_eq!(details["approval"]["kind"], "fal_upload");
    assert_eq!(details["paths"], json!([image.to_string_lossy()]));
    assert_eq!(details["request"], request);

    let token = with(
        request.clone(),
        json!({ "approval_token": "v1.x", "approval_nonce": "n" }),
    );
    let refused = api::generate(&ctx, &token, false).unwrap_err();
    assert_eq!(refused.code, "upload_confirmation_required");

    let flag = with(request, json!({ "confirm_fal_upload": true }));
    let refused = api::generate(&ctx, &flag, false).unwrap_err();
    assert_eq!(refused.code, "invalid_request");
}

#[test]
fn no_request_field_starts_an_unpriced_avatar() {
    let temp = Temp::new("avatar");
    let ctx = Context::new(temp.0.join("data"));
    let request = json!({ "name": "Ann", "prompt": "a person", "confirm_unpublished_price": true });
    let refused = avatars::handle(&ctx, "studio.avatars.create_prompt", &request).unwrap_err();
    assert_eq!(refused.code, "price_confirmation_required");
    assert_eq!(
        refused.details.unwrap()["approval"]["kind"],
        "avatar_prompt"
    );
}
