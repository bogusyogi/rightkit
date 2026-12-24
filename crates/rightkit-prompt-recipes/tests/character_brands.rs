//! A character's brand is one of the codes the host installed; anything else is `NA`.
#![cfg(feature = "commands")]

use rightkit_prompt_recipes::{brands, dispatch, Context};
use serde_json::{json, Value};

#[test]
fn character_brands_are_the_hosts() {
    brands::set_brands(brands::Brands {
        codes: vec!["ACME".into()],
        defaults: Value::Null,
    })
    .unwrap();
    let data = std::env::temp_dir().join(format!("rk-character-brands-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    let ctx = Context::new(data.clone());
    let brand = |id: &str, brand: &str, venture: &str| {
        let input = json!({"character_id": id, "brand": brand, "venture": venture});
        dispatch(&ctx, "studio.characters.create", &input)
            .expect("a command of this crate")
            .unwrap()["character"]["brand"]
            .clone()
    };
    assert_eq!(brand("a", "acme", "shop"), "ACME");
    assert_eq!(brand("b", "other", "acme"), "ACME");
    assert_eq!(brand("c", "other", "shop"), "NA");
    let _ = std::fs::remove_dir_all(&data);
}
