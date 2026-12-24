//! Template parameters: the host's definitions, the value checks, and the one-pass fill.
//!
//! A template's HTML holds `{{id}}` tokens. [`fill`] replaces each token from left to right in
//! a single pass, so a value that contains `{{other}}` stays as typed and is never replaced again.

use super::ProjectError;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Longest text parameter, in characters.
pub const TEXT_MAX_CHARS: usize = 200;

/// The kind of a parameter's value. Each kind has its own check in [`check_params`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ParamKind {
    /// Any string up to [`TEXT_MAX_CHARS`] characters.
    Text,
    /// `#rgb` or `#rrggbb`.
    Color,
    /// A finite decimal number.
    Number,
}

impl ParamKind {
    /// The name the host and its callers see.
    pub fn name(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Color => "color",
            Self::Number => "number",
        }
    }
}

/// One exposed control of a template.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParamDef {
    pub id: String,
    pub label: String,
    #[serde(rename = "type")]
    pub kind: ParamKind,
    pub default: String,
}

/// A template as the host defines it: its copy, its HTML and its controls.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TemplateDef {
    pub id: String,
    pub name: String,
    pub description: String,
    /// The composition HTML, with `{{id}}` tokens for the parameters.
    pub html: String,
    pub width: u32,
    pub height: u32,
    pub duration_s: f64,
    pub fps: u32,
    /// Transparent output: the composition has no opaque background and the renderer emits alpha.
    #[serde(default)]
    pub alpha: bool,
    #[serde(default)]
    pub params: Vec<ParamDef>,
}

/// Checks the given values against the template's parameters and returns each declared
/// parameter's HTML-escaped value, defaults included.
///
/// A parameter that is not given takes its default. A value that fails its kind's check is refused,
/// and so is a given name the template does not declare.
pub fn check_params(
    template: &TemplateDef,
    given: &BTreeMap<String, Value>,
) -> Result<BTreeMap<String, String>, ProjectError> {
    let mut out = BTreeMap::new();
    for p in &template.params {
        // A string is taken as it is, a number as its JSON text (`5` is "5"). Any other value is refused.
        let raw: String = match given.get(&p.id) {
            None => p.default.clone(),
            Some(Value::String(s)) => s.clone(),
            Some(Value::Number(n)) => n.to_string(),
            Some(_) => return Err(ProjectError::ParamType { id: p.id.clone() }),
        };
        let ok = match p.kind {
            ParamKind::Color => {
                let h = raw.strip_prefix('#').unwrap_or("");
                matches!(h.len(), 3 | 6) && h.chars().all(|c| c.is_ascii_hexdigit())
            }
            ParamKind::Number => raw.parse::<f64>().is_ok_and(f64::is_finite),
            ParamKind::Text => raw.chars().count() <= TEXT_MAX_CHARS,
        };
        if !ok {
            return Err(ProjectError::InvalidParam {
                id: p.id.clone(),
                kind: p.kind.name(),
            });
        }
        out.insert(p.id.clone(), escape_html(&raw));
    }
    if let Some(k) = given
        .keys()
        .find(|k| !template.params.iter().any(|p| &p.id == *k))
    {
        return Err(ProjectError::UnknownParam {
            template: template.id.clone(),
            param: k.clone(),
        });
    }
    Ok(out)
}

/// Escapes the five characters that end a text node or a quoted attribute, so a value cannot
/// close either quote style.
pub fn escape_html(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// Replaces each `{{key}}` in `html` whose key is in `values`, reading left to right once.
///
/// Inserted text is never scanned again. A `{{key}}` with no value stays as written.
pub fn fill(html: &str, values: &BTreeMap<String, String>) -> String {
    let mut out = String::with_capacity(html.len());
    let mut i = 0;
    while i < html.len() {
        let rest = &html[i..];
        if rest.starts_with("{{") {
            let hit = values.iter().find(|(k, _)| {
                rest[2..].starts_with(k.as_str()) && rest[2 + k.len()..].starts_with("}}")
            });
            if let Some((k, v)) = hit {
                out.push_str(v);
                i += 2 + k.len() + 2;
                continue;
            }
        }
        let ch = rest.chars().next().unwrap_or_default();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn def(params: Vec<ParamDef>) -> TemplateDef {
        TemplateDef {
            id: "t".into(),
            name: "T".into(),
            description: "".into(),
            html: "{{a}} {{b}}".into(),
            width: 1920,
            height: 1080,
            duration_s: 3.0,
            fps: 30,
            alpha: false,
            params,
        }
    }

    fn p(id: &str, kind: ParamKind, default: &str) -> ParamDef {
        ParamDef {
            id: id.into(),
            label: id.into(),
            kind,
            default: default.into(),
        }
    }

    fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, Value> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), Value::String(v.to_string())))
            .collect()
    }

    fn strings(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn values(pairs: &[(&str, Value)]) -> BTreeMap<String, Value> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    #[test]
    fn a_json_number_is_taken_as_its_text_as_the_app_did() {
        let t = def(vec![p("seconds", ParamKind::Number, "1")]);
        let out = check_params(&t, &values(&[("seconds", serde_json::json!(5))])).unwrap();
        assert_eq!(out["seconds"], "5");
    }

    #[test]
    fn a_non_string_non_number_value_is_refused_with_invalid_param() {
        let t = def(vec![p("a", ParamKind::Text, "")]);
        for bad in [
            serde_json::json!({"seconds": 5}),
            serde_json::json!(null),
            serde_json::json!(true),
        ] {
            let err = check_params(&t, &values(&[("a", bad)])).unwrap_err();
            assert_eq!(err.code(), "invalid_param");
        }
    }

    #[test]
    fn an_apostrophe_cannot_close_a_single_quoted_attribute() {
        assert_eq!(escape_html("a'b"), "a&#39;b");
        let t = def(vec![p("a", ParamKind::Text, "")]);
        let out = check_params(&t, &map(&[("a", "x' onload='y")])).unwrap();
        assert!(!out["a"].contains('\''));
    }

    #[test]
    fn fill_replaces_each_token_once_and_never_rescans_a_value() {
        let values = strings(&[("a", "{{b}}"), ("b", "X")]);
        // Whatever the map order, a value that spells a token stays as typed.
        for _ in 0..50 {
            assert_eq!(fill("{{a}} {{b}}", &values), "{{b}} X");
        }
    }

    #[test]
    fn fill_leaves_an_unknown_token_and_a_triple_brace_as_written() {
        let values = strings(&[("x", "V")]);
        assert_eq!(fill("{{nope}} {{x}}", &values), "{{nope}} V");
        assert_eq!(fill("{{{x}}}", &values), "{V}");
    }

    #[test]
    fn fill_handles_multibyte_text_and_an_unclosed_token() {
        let values = strings(&[("x", "V")]);
        assert_eq!(fill("héllo {{x}} {{open", &values), "héllo V {{open");
    }

    #[test]
    fn a_missing_param_takes_its_default_and_is_escaped() {
        let t = def(vec![p("a", ParamKind::Text, "<b>&")]);
        let out = check_params(&t, &BTreeMap::new()).unwrap();
        assert_eq!(out["a"], "&lt;b&gt;&amp;");
    }

    #[test]
    fn colour_needs_a_hash_and_three_or_six_hex_digits() {
        let t = def(vec![p("a", ParamKind::Color, "#fff")]);
        assert!(check_params(&t, &map(&[("a", "#00A0ff")])).is_ok());
        for bad in ["fff", "#ffff", "#gggggg", "#"] {
            assert_eq!(
                check_params(&t, &map(&[("a", bad)])),
                Err(ProjectError::InvalidParam {
                    id: "a".into(),
                    kind: "color"
                }),
                "{bad}"
            );
        }
    }

    #[test]
    fn number_must_be_finite() {
        let t = def(vec![p("a", ParamKind::Number, "1")]);
        assert!(check_params(&t, &map(&[("a", "-2.5e3")])).is_ok());
        for bad in ["NaN", "inf", "x", ""] {
            assert!(check_params(&t, &map(&[("a", bad)])).is_err(), "{bad}");
        }
    }

    #[test]
    fn text_is_capped_at_two_hundred_characters() {
        let t = def(vec![p("a", ParamKind::Text, "")]);
        let at_cap = "é".repeat(200);
        let over_cap = "é".repeat(201);
        assert!(check_params(&t, &map(&[("a", at_cap.as_str())])).is_ok());
        assert!(check_params(&t, &map(&[("a", over_cap.as_str())])).is_err());
    }

    #[test]
    fn an_undeclared_name_is_refused() {
        let t = def(vec![p("a", ParamKind::Text, "")]);
        assert_eq!(
            check_params(&t, &map(&[("zzz", "1")])),
            Err(ProjectError::UnknownParam {
                template: "t".into(),
                param: "zzz".into()
            })
        );
    }
}
