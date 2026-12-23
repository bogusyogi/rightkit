//! A one-word file search answered by the engine's file index, without walking the disk.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

/// The engine's search parameters for `<query> [--ext x] [--min-size n]`, `None` when the
/// arguments ask for more than the index can answer.
pub fn search_params(arguments: &[String], offset: usize, limit: usize) -> Option<Value> {
    if offset != 0 {
        return None;
    }
    let mut positional: Vec<&String> = Vec::new();
    let mut extensions: Vec<String> = Vec::new();
    let mut min_bytes: Option<u64> = None;
    let mut rest = arguments.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--ext" => {
                let value = rest.next()?;
                let ext = value.trim().trim_start_matches('.').to_lowercase();
                if value.starts_with('-') || ext.is_empty() || !extensions.is_empty() {
                    return None;
                }
                extensions.push(ext);
            }
            "--min-size" => {
                let value = rest.next()?;
                if value.starts_with('-') || min_bytes.is_some() {
                    return None;
                }
                min_bytes = Some(value.parse().ok()?);
            }
            flag if flag.starts_with('-') => return None,
            _ => positional.push(arg),
        }
    }
    if positional.len() != 1 {
        return None;
    }
    let query = positional[0].trim();
    if query.is_empty() {
        return None;
    }
    let mut params = json!({ "query": query, "limit": limit, "extensions": extensions });
    if let Some(min) = min_bytes {
        params["minBytes"] = json!(min);
    }
    Some(params)
}

/// The `find` record for an engine answer that came from a file index.
pub fn file_answer(answer: &Value, limit: usize) -> Option<Value> {
    let source = answer.get("source")?.as_str()?.to_string();
    if source != "file_index" && source != "windows_search" {
        return None;
    }
    let items: Vec<Value> = answer
        .get("rows")?
        .as_array()?
        .iter()
        .map(|row| {
            json!({
                "path": row.get("path").cloned().unwrap_or(Value::Null),
                "name": row.get("name").cloned().unwrap_or(Value::Null),
                "is_dir": row.get("is_dir").cloned().unwrap_or(json!(false)),
                "bytes": row.get("bytes").cloned().unwrap_or(json!(0)),
            })
        })
        .collect();
    let total = items.len();
    let sampled_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Some(json!({
        "schema_version": 1,
        "operation": "find",
        "source": source,
        "sampled_at": sampled_at,
        "data": {
            "items": items,
            "limit": limit,
            "offset": 0,
            "total_matches": total,
            "has_more": total >= limit,
            "dates": {
                "available": false,
                "reason": "file names from the file index keep no dates",
            },
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn only_a_plain_first_page_is_answered() {
        let params = search_params(&words("a --ext .TXT --min-size 3"), 0, 5).unwrap_or_default();
        assert_eq!(params["extensions"][0], "txt");
        assert_eq!(params["minBytes"], 3);
        assert!(search_params(&words("a b"), 0, 5).is_none());
        assert!(search_params(&words("a --newer 1"), 0, 5).is_none());
        assert!(search_params(&words("a"), 5, 5).is_none());
        assert!(file_answer(&json!({"source": "walk", "rows": []}), 5).is_none());
    }
}
