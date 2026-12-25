//! The words of the storage, permission, compression and timeline commands read into the params of
//! engine requests. `usage` is the app's own usage refusal.

use rightkit_app_cli::args::{require_empty, sole, take_u64_option};
use rightkit_app_cli::paths::resolve_path;
use serde_json::{Value, json};

/// `[--top N]` and nothing else: how many folders a summary lists, 1 to 50, 10 by default.
pub fn summary_top(arguments: &mut Vec<String>) -> Result<usize, String> {
    let top = take_u64_option(arguments, "--top")?
        .unwrap_or(10)
        .clamp(1, 50);
    require_empty(arguments)?;
    Ok(top as usize)
}

/// `[<path>]`: the params of a scan.
pub fn scan_params(arguments: &[String], usage: &str) -> Result<Value, String> {
    let path = match arguments {
        [] => None,
        [only] if !only.starts_with('-') => {
            Some(resolve_path(only)?.to_string_lossy().into_owned())
        }
        _ => return Err(usage.to_string()),
    };
    Ok(path.map_or_else(|| json!({}), |p| json!({"path": p})))
}

/// `<path…>`: the params of a size lookup.
pub fn index_sizes_params(arguments: &[String], usage: &str) -> Result<Value, String> {
    if arguments.is_empty() || arguments.iter().any(|a| a.starts_with('-')) {
        return Err(usage.to_string());
    }
    Ok(json!({"paths": arguments}))
}

/// `<id> <service>…`: the params of a permission reset.
pub fn permission_reset_params(arguments: &[String], usage: &str) -> Result<Value, String> {
    if arguments.len() < 2 || arguments.iter().any(|a| a.starts_with('-')) {
        return Err(usage.to_string());
    }
    let id = &arguments[0];
    let items = json!([{"id": id, "services": &arguments[1..]}]);
    Ok(json!({"items": items}))
}

/// `<path> [--quality 1-100] [--max-dimension PX]`: the params of a compression.
pub fn compress_params(arguments: &mut Vec<String>, usage: &str) -> Result<Value, String> {
    let quality = take_u64_option(arguments, "--quality")?;
    let dimension = take_u64_option(arguments, "--max-dimension")?;
    let path = sole(arguments, "-").ok_or_else(|| usage.to_string())?;
    let path = resolve_path(&path)?;
    Ok(
        json!({"path": path.to_string_lossy(), "options": {"quality": quality, "max_dimension": dimension}}),
    )
}
