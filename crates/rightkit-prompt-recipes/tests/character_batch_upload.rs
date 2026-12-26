//! A character batch with `upload:true` asks for the upload approval of its lock, and the app's token
//! reaches that lock. Real character, real image and real challenge in a temp folder; nothing is sent.

#![cfg(feature = "commands")]

use rightkit_media_gen_approvals::shell::{
    ApproveInput, ApproveRequest, Minter, Refused, ShellKind,
};
use rightkit_prompt_recipes::{dispatch, register_approval_kinds, Context};
use serde_json::{json, Value};

const BATCH: &str = "studio.recipes.character_batch";

/// The code of whatever stopped the approval.
#[derive(Debug)]
struct Failed(String);

impl From<Refused> for Failed {
    fn from(refused: Refused) -> Self {
        Self(refused.code.to_string())
    }
}

#[test]
fn an_approved_character_batch_hands_the_token_to_its_lock() {
    // The test must never read the real keychain; this is its own process.
    std::env::set_var("RIGHTKIT_NO_KEYCHAIN", "1");
    // The upload reads the fal key before the token. A placeholder; the lock stops before any send.
    std::env::set_var("FAL_KEY", "placeholder-not-a-key");
    register_approval_kinds();
    rightkit_media_gen_approvals::install_consent_check();
    let dir = std::env::temp_dir().join(format!("rk-batch-upload-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let ctx = Context::new(dir.join("data"));
    let image = dir.join("face.png");
    std::fs::write(&image, b"one").unwrap();
    dispatch(
        &ctx,
        "studio.characters.create",
        &json!({"character_id": "mira"}),
    )
    .unwrap()
    .unwrap();
    let batch = json!({
        "character_id": "mira", "provider": "nanobanana", "model": "nano-banana-2",
        "scenarios": ["in a garden"], "references": [image.to_string_lossy()], "upload": true,
    });

    // The first call: the refusal comes back whole, with the lock to approve, and no batch is made.
    let refused = dispatch(&ctx, BATCH, &batch).unwrap().unwrap_err();
    assert_eq!(refused.code, "upload_confirmation_required");
    let details = refused.details.unwrap();
    assert_eq!(details["approval"]["kind"], "character_upload");
    assert_eq!(details["request"]["character_id"], "mira");
    assert_eq!(details["request"]["upload"], true);
    assert!(
        details["request"].get("scenarios").is_none(),
        "the lock input"
    );
    assert!(
        !dir.join("data/studio-requests").exists(),
        "no draft or batch written"
    );

    let id = details["approval"]["id"].as_str().unwrap().to_string();
    let minter = Minter::new(
        "main",
        &[
            ShellKind {
                kind: "character_upload",
                command: "studio.characters.lock",
                input: ApproveInput::Request,
            },
            ShellKind {
                kind: "character_upload",
                command: BATCH,
                input: ApproveInput::OwnInput,
            },
        ],
    )
    .unwrap();
    let admitted = minter
        .admit(
            "main",
            ApproveRequest {
                kind: "character_upload".to_string(),
                draft_id: id.clone(),
                displayed_hash: id,
                params: Some(details["request"].clone()),
                command: Some(BATCH.to_string()),
                input: Some(batch),
            },
        )
        .unwrap();
    let mut ran = false;
    let failed = admitted
        .run(|name: &str, input: Value| -> Result<Value, Failed> {
            let result = if name == BATCH {
                ran = true;
                dispatch(&ctx, name, &input).unwrap()
            } else {
                rightkit_media_gen_approvals::handle(&ctx, name, &input)
            };
            result.map_err(|e| Failed(e.code))
        })
        .unwrap_err();
    assert!(ran, "the challenge accepts the lock input of the refusal");
    // This process holds no launch secret, so the lock stops there. It got the token: without it the
    // answer is `upload_confirmation_required` again.
    assert_eq!(failed.0, "approval_requires_app", "{failed:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
