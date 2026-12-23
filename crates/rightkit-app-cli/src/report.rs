//! Text for a JSON report: values that may be missing, with the reason shown in their place.
//! Every string read from the report is escaped for a terminal.

use serde_json::Value;

use crate::text::{bytes, escape as esc};

pub fn text(v: &Value) -> String {
    match v {
        Value::Null => "unknown".into(),
        Value::String(s) => esc(s),
        other => esc(&other.to_string()),
    }
}

pub fn as_i128(v: &Value) -> Option<i128> {
    if let Some(n) = v.as_i64() {
        return Some(i128::from(n));
    }
    if let Some(n) = v.as_u64() {
        return Some(i128::from(n));
    }
    match v {
        Value::String(s) => s.trim().parse::<i128>().ok(),
        Value::Number(n) => n.to_string().parse::<i128>().ok(),
        _ => None,
    }
}

pub fn unavailable(reason: &str) -> String {
    if reason.is_empty() {
        "unavailable".into()
    } else {
        format!("unavailable ({})", esc(reason))
    }
}

pub fn reason_of(m: &Value) -> String {
    let mut parts = Vec::new();
    for key in ["label", "capability", "state", "reason"] {
        if let Some(s) = m[key].as_str()
            && !s.is_empty()
            && !parts.contains(&s)
        {
            parts.push(s);
        }
    }
    parts.join("; ")
}

#[derive(Clone, Copy)]
pub enum Kind {
    Bytes,
    Percent,
    Text,
}

pub fn fmt_value(v: &Value, kind: Kind) -> Option<String> {
    match (kind, v) {
        (_, Value::Null) => None,
        (Kind::Bytes, v) => v.as_u64().map(bytes),
        (Kind::Percent, v) => v.as_f64().map(|p| format!("{p:.1}%")),
        (Kind::Text, v) => Some(text(v)),
    }
}

pub fn metric(m: &Value, kind: Kind) -> String {
    if m.is_object() {
        match fmt_value(&m["value"], kind) {
            Some(s) => {
                let label = m["label"].as_str().unwrap_or("");
                if label.is_empty() {
                    s
                } else {
                    format!("{s} [{}]", esc(label))
                }
            }
            None => unavailable(&reason_of(m)),
        }
    } else {
        fmt_value(m, kind).unwrap_or_else(|| unavailable("not reported"))
    }
}

pub fn opt_bytes(v: &Value, reason: &str) -> String {
    v.as_u64().map(bytes).unwrap_or_else(|| unavailable(reason))
}

pub fn items(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or(&[])
}

pub fn bounded<T>(out: &mut String, rows: &[T], max: usize, mut row: impl FnMut(&mut String, &T)) {
    for r in rows.iter().take(max) {
        row(out, r);
    }
    if rows.len() > max {
        out.push_str(&format!("  … {} more not shown\n", rows.len() - max));
    }
}

pub fn strings(v: &Value) -> Vec<String> {
    items(v).iter().map(text).collect()
}

pub fn collect_omitted(v: &Value, path: &str, found: &mut Vec<(String, u64)>) {
    match v {
        Value::Object(map) => {
            for (k, child) in map {
                let here = format!("{path}.{k}");
                if k.starts_with("omitted")
                    && let Some(n) = child.as_u64()
                {
                    if n > 0 {
                        found.push((here, n));
                    }
                } else {
                    collect_omitted(child, &here, found);
                }
            }
        }
        Value::Array(list) => {
            for (i, child) in list.iter().enumerate().take(64) {
                collect_omitted(child, &format!("{path}[{i}]"), found);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_missing_metric_says_why_and_a_present_one_carries_its_label() {
        let gone = json!({"value": null, "state": "off", "reason": "off"});
        assert_eq!(metric(&gone, Kind::Percent), "unavailable (off)");
        let there = json!({"value": 12.5, "label": "est"});
        assert_eq!(metric(&there, Kind::Percent), "12.5% [est]");
    }

    #[test]
    fn omitted_counts_are_found_below_the_root() {
        let mut found = Vec::new();
        collect_omitted(
            &json!({"a": [{"omitted_rows": 3, "omitted": 0}]}),
            "data",
            &mut found,
        );
        assert_eq!(found, [("data.a[0].omitted_rows".to_string(), 3)]);
    }
}
