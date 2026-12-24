//! The brand commands over the host's brand catalogue: `studio.brands.list`, `studio.brands.get`
//! and `studio.brands.infer`. The catalogue is the one the host registers with
//! `rightkit_media_gen::gallery::set_brand_catalog` (`{default_code?, brands:[{code, name, ...}],
//! gallery_path_fallbacks?}`); this crate ships none, so with no catalogue the list is empty.
//!
//! Commands:
//! - `studio.brands.list`: `{brands, default_code}`.
//! - `studio.brands.get`: `{code}` -> one brand; `unknown_brand` for any other code.
//! - `studio.brands.infer`: `{path}` -> `{code, brand}` from the file's folder location; `brand` is
//!   `null` when the catalogue has no entry for the code (the catalogue's default code, usually).

use serde_json::{json, Value};

use crate::{RecipeError, RecipeResult};
use rightkit_media_gen::gallery::{brand_catalog, infer_brand_code};
use rightkit_media_gen::Context;

pub const COMMANDS: &[&str] = &[
    "studio.brands.list",
    "studio.brands.get",
    "studio.brands.infer",
];

/// The catalogue entry for `code` (case-insensitive), if the host registered one.
fn find(code: &str) -> Option<Value> {
    let wanted = code.trim();
    brand_catalog()["brands"]
        .as_array()?
        .iter()
        .find(|b| {
            b["code"]
                .as_str()
                .is_some_and(|c| c.eq_ignore_ascii_case(wanted))
        })
        .cloned()
}

pub fn handle(_ctx: &Context, name: &str, input: &Value) -> RecipeResult<Value> {
    match name {
        "studio.brands.list" => Ok(json!({
            "brands": brand_catalog()["brands"],
            "default_code": brand_catalog()["default_code"],
        })),
        "studio.brands.get" => {
            let code = input.get("code").and_then(Value::as_str).unwrap_or("");
            find(code).ok_or_else(|| {
                RecipeError::new("unknown_brand", format!("unknown brand code: {code:?}"))
            })
        }
        "studio.brands.infer" => {
            let path = input
                .get("path")
                .and_then(Value::as_str)
                .filter(|p| !p.trim().is_empty())
                .ok_or_else(|| RecipeError::new("invalid_input", "path is required"))?;
            let code = infer_brand_code(path);
            Ok(json!({"code": code, "brand": find(&code)}))
        }
        _ => Err(RecipeError::new(
            "unknown_command",
            format!("unknown command: {name}"),
        )),
    }
}
