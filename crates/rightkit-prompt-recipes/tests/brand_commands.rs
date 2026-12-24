//! The `studio.brands.*` commands over the brand catalogue the host registers, through `dispatch`.
//! The catalogue is made-up data, registered once for this test binary (a second registration is
//! refused and ignored, so every test here sees the same catalogue).

#![cfg(feature = "commands")]

use rightkit_media_gen::gallery::set_brand_catalog;
use rightkit_media_gen::GenResult;
use rightkit_prompt_recipes::{dispatch, Context};
use serde_json::{json, Value};

fn catalog() -> Value {
    json!({
        "default_code": "NA",
        "brands": [
            {"code": "ACME", "name": "Acme Goods", "segments": [["acme", "goods"]], "segment_prefixes": []},
            {"code": "BETA", "name": "Beta Works", "segments": [["beta"]], "segment_prefixes": ["bw-"]}
        ]
    })
}

fn run(name: &str, input: Value) -> GenResult<Value> {
    let _ = set_brand_catalog(catalog());
    let data = std::env::temp_dir().join(format!("rk-brand-commands-{}", std::process::id()));
    std::fs::create_dir_all(&data).unwrap();
    let ctx = Context::new(data);
    dispatch(&ctx, name, &input).expect("a command of this crate")
}

#[test]
fn list_returns_the_registered_brands_and_default() {
    let listed = run("studio.brands.list", json!({})).unwrap();
    let codes: Vec<&str> = listed["brands"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|b| b["code"].as_str())
        .collect();
    assert_eq!(codes, ["ACME", "BETA"]);
    assert_eq!(listed["default_code"], "NA");
}

#[test]
fn get_finds_a_brand_case_insensitively_and_refuses_an_unknown_code() {
    let got = run("studio.brands.get", json!({"code": " acme "})).unwrap();
    assert_eq!(got["code"], "ACME");
    assert_eq!(got["name"], "Acme Goods");
    let err = run("studio.brands.get", json!({"code": "ZZZ"})).unwrap_err();
    assert_eq!(err.code, "unknown_brand");
}

#[test]
fn infer_maps_a_folder_sequence_to_its_brand() {
    let inferred = run(
        "studio.brands.infer",
        json!({"path": "/library/ACME/Goods/a.png"}),
    )
    .unwrap();
    assert_eq!(inferred["code"], "ACME");
    assert_eq!(inferred["brand"]["name"], "Acme Goods");
}

#[test]
fn infer_maps_a_folder_prefix_to_its_brand() {
    let inferred = run(
        "studio.brands.infer",
        json!({"path": "C:\\library\\bw-2026\\b.png"}),
    )
    .unwrap();
    assert_eq!(inferred["code"], "BETA");
}

#[test]
fn infer_without_a_match_is_the_default_code_with_no_brand() {
    let inferred = run(
        "studio.brands.infer",
        json!({"path": "/library/other/c.png"}),
    )
    .unwrap();
    assert_eq!(inferred["code"], "NA");
    assert!(inferred["brand"].is_null());
}

#[test]
fn infer_needs_a_path() {
    let err = run("studio.brands.infer", json!({"path": "   "})).unwrap_err();
    assert_eq!(err.code, "invalid_input");
}
