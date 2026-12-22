//! `studio.approvals.challenge` resolves the inputs of stored recipe and video-template drafts
//! through the kinds this crate registers (#1516). Real preflight, real files in a temp folder.

#![cfg(feature = "commands")]

use rightkit_prompt_recipes::{brands, dispatch, register_approval_kinds, Context};
use serde_json::{json, Value};

fn run(ctx: &Context, name: &str, input: Value) -> Value {
    dispatch(ctx, name, &input)
        .expect("a command of this crate")
        .unwrap_or_else(|e| panic!("{name}: {e:?}"))
}

fn challenge(ctx: &Context, kind: &str, draft_id: &str) -> Value {
    rightkit_media_gen_approvals::handle(
        ctx,
        "studio.approvals.challenge",
        &json!({"kind": kind, "draft_id": draft_id}),
    )
    .unwrap_or_else(|e| panic!("challenge {kind}: {e:?}"))
}

/// The registered resolver reads the stored draft and binds what preflight bound.
fn assert_resolves(ctx: &Context, kind: &str, draft: &Value) {
    let id = draft["draft_id"]
        .as_str()
        .unwrap_or_else(|| panic!("no draft id: {draft}"));
    let at_preflight = &draft["approval_challenge"];
    let again = challenge(ctx, kind, id);
    assert_eq!(again["kind"], kind);
    assert_eq!(again["draft_id"], id);
    assert!(again["input_hash"].as_str().is_some_and(|h| !h.is_empty()));
    assert_eq!(again["input_hash"], at_preflight["input_hash"], "{kind}");
    assert_eq!(again["legacy_hash"], at_preflight["legacy_hash"], "{kind}");
    assert_ne!(again["nonce"], at_preflight["nonce"], "a fresh challenge");
}

#[test]
fn registered_kinds_resolve_a_recipe_and_a_video_template_draft() {
    brands::set_brands(brands::Brands {
        codes: vec!["ACME".into()],
        defaults: json!({}),
    })
    .expect("brands are set once in this test binary");
    register_approval_kinds();

    let data = std::env::temp_dir().join(format!("rk-approval-kinds-{}", std::process::id()));
    std::fs::create_dir_all(&data).unwrap();
    let ctx = Context::new(data.clone());

    let recipe = run(
        &ctx,
        "studio.recipes.preflight",
        json!({"prompt": "a red mug on a wooden table", "intent": "mid"}),
    );
    assert_resolves(&ctx, "recipes", &recipe);

    let video = run(
        &ctx,
        "studio.video_templates.preflight",
        json!({
            "prompt": "a red mug turns slowly",
            "brand": "ACME",
            "project_slug": "demo",
            "provider": "fal",
            "model": "fal-ai/veo3.1/first-last-frame-to-video",
            "aspect": "16:9",
            "duration": 4,
            "shot_contract_template": "product_spin",
            "content_root": data.join("Content"),
            "start_frame_url": "https://example.com/start.png",
            "end_frame_url": "https://example.com/end.png",
        }),
    );
    assert_resolves(&ctx, "video_templates", &video);

    // All three kinds are known: a missing draft is refused by its resolver, not as a kind.
    for kind in ["recipes", "recipe_templates", "video_templates"] {
        let err = rightkit_media_gen_approvals::handle(
            &ctx,
            "studio.approvals.challenge",
            &json!({"kind": kind, "draft_id": "missing-draft"}),
        )
        .expect_err("a missing draft has no inputs");
        assert!(
            !err.message.contains("unknown approval kind"),
            "{kind}: {err:?}"
        );
    }

    let _ = std::fs::remove_dir_all(&data);
}
