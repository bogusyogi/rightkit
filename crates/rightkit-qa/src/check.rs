//! Assertions over a step's JSON result: a small path syntax (`a.b[0].c`,
//! `list[*].name`) plus value predicates, and `${...}` interpolation of saved
//! results into later steps.
use crate::util::{err, Error, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// Resolve a path. `[*]` fans out into an array of the remaining path's values.
pub fn select(root: &Value, path: &str) -> Option<Value> {
    let mut cur = vec![root.clone()];
    let mut fanned = false;
    for seg in split_path(path) {
        let mut next = vec![];
        for v in cur {
            match seg.as_str() {
                "[*]" => {
                    fanned = true;
                    if let Some(a) = v.as_array() {
                        next.extend(a.iter().cloned());
                    }
                }
                s if s.starts_with('[') => {
                    let i: usize = s[1..s.len() - 1].parse().ok()?;
                    next.push(v.get(i)?.clone());
                }
                key => {
                    if let Some(x) = v.get(key) {
                        next.push(x.clone());
                    } else if fanned {
                        continue;
                    } else {
                        return None;
                    }
                }
            }
        }
        cur = next;
    }
    Some(if fanned {
        Value::Array(cur)
    } else {
        cur.into_iter().next()?
    })
}

fn split_path(path: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut chars = path.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '.' => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            '[' => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                let mut idx = String::from("[");
                for d in chars.by_ref() {
                    idx.push(d);
                    if d == ']' {
                        break;
                    }
                }
                out.push(idx);
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// One assertion. `path` empty/absent targets the whole result.
///
/// Every bound and operand below may be written as `"${name.path}"`; the scenario executor
/// interpolates them before [`check`] runs (`scenario::resolve_expect`), so a number saved by an
/// earlier step can be the bound. A bound is a number, or a string that holds one.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct Expect {
    pub path: Option<String>,
    pub eq: Option<Value>,
    pub ne: Option<Value>,
    /// The value, as a number, is at least this.
    pub gte: Option<Value>,
    /// The value, as a number, is at most this.
    pub lte: Option<Value>,
    /// String contains substring, or array contains element.
    pub contains: Option<Value>,
    /// String does not contain the substring, or array does not contain the element.
    pub not_contains: Option<Value>,
    pub exists: Option<bool>,
    /// The array, string (bytes) or object (keys) holds at least this many entries.
    pub len_gte: Option<Value>,
    /// ... and at most this many.
    pub len_lte: Option<Value>,
    pub len_eq: Option<Value>,
    pub not_empty: Option<bool>,
    /// The value is a box (`{x, y, width, height}`, `[x, y, w, h]`, or an element that has a
    /// `box`) that lies inside this box, given in the same shapes, to within half a pixel.
    pub box_inside: Option<Value>,
    /// The value is a box (same shapes) that does not intersect this box: they are apart on the
    /// x axis or on the y axis. Edges that only touch are disjoint, and an overlap of half a pixel
    /// or less is forgiven, as for `box_inside`.
    pub box_disjoint: Option<Value>,
}

fn to_f64(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

fn to_usize(v: &Value) -> Option<usize> {
    let n = to_f64(v)?;
    (n >= 0.0 && n.fract() == 0.0 && n <= usize::MAX as f64).then_some(n as usize)
}

/// Slack for `box_inside` and `box_disjoint`: layout rounds to fractions of a pixel.
const BOX_SLACK: f64 = 0.5;

/// A box as `(x, y, width, height)`: an object with `x`, `y`, `width`, `height` (`left`, `top`,
/// `w`, `h` also read), an array of four numbers, or an element object that carries one as `box`.
pub fn parse_box(v: &Value) -> Option<(f64, f64, f64, f64)> {
    if let Some(inner) = v.get("box").filter(|b| !b.is_null()) {
        return parse_box(inner);
    }
    if let Some(a) = v.as_array() {
        let n: Vec<f64> = a.iter().filter_map(to_f64).collect();
        return (a.len() == 4 && n.len() == 4).then(|| (n[0], n[1], n[2], n[3]));
    }
    let f = |keys: &[&str]| keys.iter().find_map(|k| v.get(*k).and_then(to_f64));
    Some((
        f(&["x", "left"])?,
        f(&["y", "top"])?,
        f(&["width", "w"])?,
        f(&["height", "h"])?,
    ))
}

fn bound_number(label: &str, op: &str, v: &Value) -> Result<f64> {
    to_f64(v).ok_or_else(|| Error(format!("{label}: {op} needs a number, got {v}")))
}

fn bound_count(label: &str, op: &str, v: &Value) -> Result<usize> {
    to_usize(v).ok_or_else(|| Error(format!("{label}: {op} needs a count, got {v}")))
}

fn declared_beyond_exists(e: &Expect) -> bool {
    e.eq.is_some()
        || e.ne.is_some()
        || e.gte.is_some()
        || e.lte.is_some()
        || e.contains.is_some()
        || e.not_contains.is_some()
        || e.len_gte.is_some()
        || e.len_lte.is_some()
        || e.len_eq.is_some()
        || e.not_empty.is_some()
        || e.box_inside.is_some()
        || e.box_disjoint.is_some()
}

pub fn check(result: &Value, e: &Expect) -> Result<()> {
    let label = e.path.clone().unwrap_or_else(|| "<result>".into());
    let got = match e.path.as_deref().filter(|p| !p.is_empty()) {
        Some(p) => select(result, p),
        None => Some(result.clone()),
    };
    let declared = e.eq.is_some()
        || e.ne.is_some()
        || e.gte.is_some()
        || e.lte.is_some()
        || e.contains.is_some()
        || e.not_contains.is_some()
        || e.exists.is_some()
        || e.len_gte.is_some()
        || e.len_lte.is_some()
        || e.len_eq.is_some()
        || e.not_empty.is_some()
        || e.box_inside.is_some()
        || e.box_disjoint.is_some();
    if !declared {
        return err(format!(
            "{label}: expectation declares no constraint (a bare path asserts nothing)"
        ));
    }
    if let Some(want) = e.exists {
        if got.is_some() != want {
            return err(format!("{label}: exists={} expected {want}", got.is_some()));
        }
        if !want {
            // Absence was asserted; no other constraint can apply to a missing value.
            return if declared_beyond_exists(e) {
                err(format!(
                    "{label}: exists=false cannot be combined with value constraints"
                ))
            } else {
                Ok(())
            };
        }
    }
    let Some(got) = got else {
        return err(format!(
            "{label}: path not found in {}",
            crate::util::tail(&result.to_string(), 400)
        ));
    };
    if let Some(v) = &e.eq {
        if &got != v && !(got.is_number() && v.is_number() && got.as_f64() == v.as_f64()) {
            return err(format!("{label}: expected {v}, got {got}"));
        }
    }
    if let Some(v) = &e.ne {
        if &got == v {
            return err(format!("{label}: expected not {v}"));
        }
    }
    if let Some(bound) = &e.gte {
        let min = bound_number(&label, "gte", bound)?;
        match to_f64(&got) {
            Some(n) if n >= min => {}
            _ => return err(format!("{label}: expected >= {min}, got {got}")),
        }
    }
    if let Some(bound) = &e.lte {
        let max = bound_number(&label, "lte", bound)?;
        match to_f64(&got) {
            Some(n) if n <= max => {}
            _ => return err(format!("{label}: expected <= {max}, got {got}")),
        }
    }
    if let Some(needle) = &e.contains {
        let ok = match (&got, needle) {
            (Value::String(s), Value::String(n)) => s.contains(n.as_str()),
            (Value::Array(a), n) => a.contains(n),
            _ => false,
        };
        if !ok {
            return err(format!(
                "{label}: expected to contain {needle}, got {}",
                crate::util::tail(&got.to_string(), 400)
            ));
        }
    }
    if let Some(needle) = &e.not_contains {
        let found = match (&got, needle) {
            (Value::String(s), Value::String(n)) => s.contains(n.as_str()),
            (Value::Array(a), n) => a.contains(n),
            _ => {
                return err(format!(
                    "{label}: not_contains needs a string and a string, or an array, got {}",
                    crate::util::tail(&got.to_string(), 400)
                ))
            }
        };
        if found {
            return err(format!(
                "{label}: expected not to contain {needle}, got {}",
                crate::util::tail(&got.to_string(), 400)
            ));
        }
    }
    let len = match &got {
        Value::Array(a) => Some(a.len()),
        Value::String(s) => Some(s.len()),
        Value::Object(o) => Some(o.len()),
        _ => None,
    };
    if let Some(bound) = &e.len_gte {
        let n = bound_count(&label, "len_gte", bound)?;
        if len.map(|l| l >= n) != Some(true) {
            return err(format!("{label}: expected length >= {n}, got {len:?}"));
        }
    }
    if let Some(bound) = &e.len_lte {
        let n = bound_count(&label, "len_lte", bound)?;
        if len.map(|l| l <= n) != Some(true) {
            return err(format!("{label}: expected length <= {n}, got {len:?}"));
        }
    }
    if let Some(bound) = &e.len_eq {
        let n = bound_count(&label, "len_eq", bound)?;
        if len != Some(n) {
            return err(format!("{label}: expected length {n}, got {len:?}"));
        }
    }
    if e.not_empty == Some(false) && !(len == Some(0) || got.is_null()) {
        return err(format!("{label}: expected empty"));
    }
    if e.not_empty == Some(true) && (len == Some(0) || got.is_null()) {
        return err(format!("{label}: expected non-empty"));
    }
    if let Some(outer) = &e.box_inside {
        let (ox, oy, ow, oh) = parse_box(outer)
            .ok_or_else(|| Error(format!("{label}: box_inside needs a box, got {outer}")))?;
        let (x, y, w, h) = parse_box(&got).ok_or_else(|| {
            Error(format!(
                "{label}: box_inside needs a box to test, got {}",
                crate::util::tail(&got.to_string(), 400)
            ))
        })?;
        let inside = x >= ox - BOX_SLACK
            && y >= oy - BOX_SLACK
            && x + w <= ox + ow + BOX_SLACK
            && y + h <= oy + oh + BOX_SLACK;
        if !inside {
            return err(format!(
                "{label}: box [{x}, {y}, {w}, {h}] is not inside [{ox}, {oy}, {ow}, {oh}]"
            ));
        }
    }
    if let Some(other) = &e.box_disjoint {
        let (ox, oy, ow, oh) = parse_box(other)
            .ok_or_else(|| Error(format!("{label}: box_disjoint needs a box, got {other}")))?;
        let (x, y, w, h) = parse_box(&got).ok_or_else(|| {
            Error(format!(
                "{label}: box_disjoint needs a box to test, got {}",
                crate::util::tail(&got.to_string(), 400)
            ))
        })?;
        let apart = x + w <= ox + BOX_SLACK
            || ox + ow <= x + BOX_SLACK
            || y + h <= oy + BOX_SLACK
            || oy + oh <= y + BOX_SLACK;
        if !apart {
            return err(format!(
                "{label}: box [{x}, {y}, {w}, {h}] intersects [{ox}, {oy}, {ow}, {oh}]"
            ));
        }
    }
    Ok(())
}

pub fn check_all(result: &Value, expects: &[Expect]) -> Result<()> {
    for e in expects {
        check(result, e)?;
    }
    Ok(())
}

/// Replace `${name.path}` references with saved values. A string that is exactly
/// one placeholder keeps the saved value's JSON type.
pub fn interpolate(v: &Value, vars: &BTreeMap<String, Value>) -> Result<Value> {
    Ok(match v {
        Value::String(s) => interpolate_str(s, vars)?,
        Value::Array(a) => Value::Array(
            a.iter()
                .map(|x| interpolate(x, vars))
                .collect::<Result<_>>()?,
        ),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, x)| Ok((k.clone(), interpolate(x, vars)?)))
                .collect::<Result<_>>()?,
        ),
        other => other.clone(),
    })
}

fn lookup(name: &str, vars: &BTreeMap<String, Value>) -> Result<Value> {
    let (head, rest) = name
        .split_once('.')
        .map(|(h, r)| (h, Some(r)))
        .unwrap_or((name, None));
    let base = vars
        .get(head)
        .ok_or_else(|| crate::util::Error(format!("unknown variable ${{{name}}}")))?;
    match rest {
        None => Ok(base.clone()),
        Some(p) => select(base, p)
            .ok_or_else(|| crate::util::Error(format!("variable path not found: ${{{name}}}"))),
    }
}

fn interpolate_str(s: &str, vars: &BTreeMap<String, Value>) -> Result<Value> {
    if let Some(inner) = s.strip_prefix("${").and_then(|r| r.strip_suffix('}')) {
        if !inner.contains("${") {
            return lookup(inner, vars);
        }
    }
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("${") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        let Some(end) = after.find('}') else {
            return err(format!("unterminated ${{ in {s}"));
        };
        match lookup(&after[..end], vars)? {
            Value::String(t) => out.push_str(&t),
            other => out.push_str(&other.to_string()),
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(json!(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ex(path: &str) -> Expect {
        Expect {
            path: Some(path.into()),
            ..Default::default()
        }
    }

    #[test]
    fn selects_nested_indexed_and_fanned_paths() {
        let v = json!({"json": {"contract_version": 3, "capabilities": [{"name": "generate"}, {"name": "job.wait"}]}});
        assert_eq!(select(&v, "json.contract_version"), Some(json!(3)));
        assert_eq!(
            select(&v, "json.capabilities[1].name"),
            Some(json!("job.wait"))
        );
        assert_eq!(
            select(&v, "json.capabilities[*].name"),
            Some(json!(["generate", "job.wait"]))
        );
        assert_eq!(select(&v, "json.nope"), None);
    }

    #[test]
    fn predicates() {
        let v = json!({"n": 3, "s": "hello world", "a": ["x", "y"], "e": []});
        assert!(check(
            &v,
            &Expect {
                gte: Some(json!(2)),
                ..ex("n")
            }
        )
        .is_ok());
        assert!(check(
            &v,
            &Expect {
                gte: Some(json!(4)),
                ..ex("n")
            }
        )
        .is_err());
        assert!(check(
            &v,
            &Expect {
                contains: Some(json!("world")),
                ..ex("s")
            }
        )
        .is_ok());
        assert!(check(
            &v,
            &Expect {
                contains: Some(json!("y")),
                ..ex("a")
            }
        )
        .is_ok());
        assert!(check(
            &v,
            &Expect {
                eq: Some(json!(3.0)),
                ..ex("n")
            }
        )
        .is_ok());
        assert!(check(
            &v,
            &Expect {
                exists: Some(false),
                ..ex("zzz")
            }
        )
        .is_ok());
        assert!(check(
            &v,
            &Expect {
                not_empty: Some(true),
                ..ex("e")
            }
        )
        .is_err());
        assert!(check(
            &v,
            &Expect {
                len_gte: Some(json!(2)),
                ..ex("a")
            }
        )
        .is_ok());
    }

    #[test]
    fn every_declared_constraint_is_evaluated() {
        let v = json!({"s": "actual", "n": 3});
        // exists=true must not short-circuit the value constraint.
        assert!(check(
            &v,
            &Expect {
                exists: Some(true),
                eq: Some(json!("expected")),
                ..ex("s")
            }
        )
        .is_err());
        assert!(check(
            &v,
            &Expect {
                exists: Some(true),
                eq: Some(json!("actual")),
                ..ex("s")
            }
        )
        .is_ok());
        assert!(check(
            &v,
            &Expect {
                exists: Some(true),
                gte: Some(json!(5)),
                ..ex("n")
            }
        )
        .is_err());
        assert!(check(
            &v,
            &Expect {
                exists: Some(false),
                eq: Some(json!("x")),
                ..ex("zzz")
            }
        )
        .is_err());
        assert!(
            check(&v, &Expect { ..ex("s") }).is_err(),
            "a bare path asserts nothing and must not pass"
        );
        assert!(check(
            &v,
            &Expect {
                not_empty: Some(false),
                ..ex("s")
            }
        )
        .is_err());
    }

    #[test]
    fn interpolation_keeps_types_for_whole_placeholders() {
        let vars = BTreeMap::from([("job".to_string(), json!({"json": {"id": "j1", "n": 4}}))]);
        assert_eq!(
            interpolate(&json!("${job.json.n}"), &vars).unwrap(),
            json!(4)
        );
        assert_eq!(
            interpolate(&json!("id=${job.json.id}!"), &vars).unwrap(),
            json!("id=j1!")
        );
        assert!(interpolate(&json!("${missing}"), &vars).is_err());
        assert_eq!(
            interpolate(&json!({"a": ["${job.json.id}"]}), &vars).unwrap(),
            json!({"a": ["j1"]})
        );
    }
}
