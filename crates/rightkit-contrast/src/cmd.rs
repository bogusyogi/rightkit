//! Engine commands over this crate (feature `engine-commands`): `color.contrast`, `color.oklch`,
//! `color.oklch_to_hex` and `color.audit`. All are pure reads, so a dry run answers the same.

use serde_json::{json, Map, Value};

use crate::{
    check_pair, contrast_ratio, from_oklch, to_oklch, Oklch, Rgb, AAA_NORMAL, AA_LARGE, AA_NORMAL,
};

/// The methods [`handle_method`] answers.
pub const METHODS: &[&str] = &[
    "color.contrast",
    "color.oklch",
    "color.oklch_to_hex",
    "color.audit",
];

/// A refusal: a stable code and a sentence for the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CmdError {
    pub code: &'static str,
    pub message: String,
}

fn bad(message: impl Into<String>) -> CmdError {
    CmdError {
        code: "bad_input",
        message: message.into(),
    }
}

/// `Some(result)` when `method` is one of [`METHODS`].
pub fn handle_method(method: &str, params: &Value) -> Option<Result<Value, CmdError>> {
    match method {
        "color.contrast" => Some(contrast(params)),
        "color.oklch" => Some(oklch(params)),
        "color.oklch_to_hex" => Some(oklch_to_hex(params)),
        "color.audit" => Some(audit(params)),
        _ => None,
    }
}

/// `#RGB` or `#RRGGBB`, the `#` optional. The given text is returned beside the colour.
fn colour<'a>(value: &'a Value, key: &str) -> Result<(&'a str, Rgb), CmdError> {
    let text = value[key]
        .as_str()
        .ok_or_else(|| bad(format!("`{key}` must be a hex colour string")))?;
    let trimmed = text.trim();
    let digits = trimmed.strip_prefix('#').unwrap_or(trimmed);
    let parsed = if matches!(digits.len(), 3 | 6) {
        Rgb::from_hex(&format!("#{digits}"))
    } else {
        None
    };
    match parsed {
        Some(rgb) => Ok((text, rgb)),
        None => Err(bad(format!("bad hex: {text}"))),
    }
}

fn number(params: &Value, key: &str) -> Result<f64, CmdError> {
    params[key]
        .as_f64()
        .ok_or_else(|| bad(format!("`{key}` must be a number")))
}

fn round(n: f64, places: i32) -> f64 {
    let p = 10f64.powi(places);
    (n * p).round() / p
}

fn contrast(params: &Value) -> Result<Value, CmdError> {
    let (fg_text, fg) = colour(params, "fg")?;
    let (bg_text, bg) = colour(params, "bg")?;
    let ratio = contrast_ratio(fg, bg);
    Ok(json!({
        "fg": fg_text,
        "bg": bg_text,
        "ratio": round(ratio, 2),
        "AA_normal": ratio >= AA_NORMAL,
        "AA_large_or_ui": ratio >= AA_LARGE,
        "AAA_normal": ratio >= AAA_NORMAL,
    }))
}

fn oklch(params: &Value) -> Result<Value, CmdError> {
    let (hex, rgb) = colour(params, "hex")?;
    let c = to_oklch(rgb);
    Ok(json!({"hex": hex, "L": round(c.l, 4), "C": round(c.c, 4), "H": round(c.h, 2)}))
}

fn oklch_to_hex(params: &Value) -> Result<Value, CmdError> {
    let colour = Oklch {
        l: number(params, "L")?,
        c: number(params, "C")?,
        h: number(params, "H")?,
    };
    let out = from_oklch(colour);
    Ok(json!({
        "L": colour.l,
        "C": colour.c,
        "H": colour.h,
        "hex": out.rgb.to_hex().to_ascii_lowercase(),
        "inGamut": out.in_gamut,
    }))
}

/// Every pair `{name?, fg, bg, min?}` in `pairs` against its minimum (4.5 when it names none).
/// Any pair below its minimum refuses the call (`contrast_below_minimum`), so a command line
/// exits non-zero; the message carries the whole table.
fn audit(params: &Value) -> Result<Value, CmdError> {
    let pairs = params["pairs"]
        .as_array()
        .ok_or_else(|| bad("`pairs` must be an array of {name, fg, bg, min}"))?;
    let mut rows = Vec::with_capacity(pairs.len());
    let mut all_pass = true;
    for pair in pairs {
        let (fg_text, fg) = colour(pair, "fg")?;
        let (bg_text, bg) = colour(pair, "bg")?;
        let min = match &pair["min"] {
            Value::Null => AA_NORMAL,
            _ => number(pair, "min")?,
        };
        let check = check_pair(fg, bg, min);
        all_pass &= check.pass;
        let name = match &pair["name"] {
            Value::Null => Value::String(format!("{fg_text}/{bg_text}")),
            other => other.clone(),
        };
        let mut row = Map::new();
        row.insert("name".into(), name);
        row.insert("fg".into(), json!(fg_text));
        row.insert("bg".into(), json!(bg_text));
        row.insert("ratio".into(), json!(round(check.ratio, 2)));
        row.insert("min".into(), json!(min));
        row.insert("pass".into(), json!(check.pass));
        rows.push(Value::Object(row));
    }
    let report = json!({"rows": rows, "allPass": all_pass});
    if all_pass {
        Ok(report)
    } else {
        Err(CmdError {
            code: "contrast_below_minimum",
            message: format!("contrast audit failed: {report}"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(method: &str, params: Value) -> Result<Value, CmdError> {
        handle_method(method, &params).expect("known method")
    }

    #[test]
    fn contrast_grades_the_unrounded_ratio() {
        let out = run("color.contrast", json!({"fg": "#FF5630", "bg": "211D1A"})).unwrap();
        assert_eq!(out["ratio"], 5.28);
        assert_eq!(out["AA_normal"], true);
        assert_eq!(out["AAA_normal"], false);
    }

    #[test]
    fn audit_refuses_when_any_pair_is_below_its_minimum() {
        let err = run(
            "color.audit",
            json!({"pairs": [
                {"name": "body", "fg": "#777", "bg": "#fff"},
                {"fg": "#000", "bg": "#fff", "min": 7},
            ]}),
        )
        .unwrap_err();
        assert_eq!(err.code, "contrast_below_minimum");
        assert!(err.message.contains("\"ratio\":4.48"), "{}", err.message);
        assert!(err.message.contains("#000/#fff"), "{}", err.message);

        let ok = run(
            "color.audit",
            json!({"pairs": [{"fg": "#000", "bg": "#fff"}]}),
        )
        .unwrap();
        assert_eq!(ok["allPass"], true);
        assert_eq!(ok["rows"][0]["min"], 4.5);
    }

    #[test]
    fn bad_input_is_refused() {
        for (method, params) in [
            ("color.contrast", json!({"fg": "#FFFF", "bg": "#000"})),
            ("color.oklch", json!({"hex": "red"})),
            ("color.oklch_to_hex", json!({"L": 0.5, "C": "x", "H": 1})),
            ("color.audit", json!({"pairs": {}})),
            (
                "color.audit",
                json!({"pairs": [{"fg": "#000", "bg": "#fff", "min": "4"}]}),
            ),
        ] {
            assert_eq!(
                run(method, params).unwrap_err().code,
                "bad_input",
                "{method}"
            );
        }
        assert!(handle_method("color.nope", &json!({})).is_none());
    }
}
