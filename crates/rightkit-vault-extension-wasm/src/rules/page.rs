//! What the page's facts mean. The content script only reads facts and writes values; whether a field is visible to a
//! person, where a form sends its fields, which password a submitted form captures, and what the page must still see at
//! the moment of a write are decided here.

use std::collections::HashSet;

use serde::Deserialize;
use serde_json::{json, Map, Value};
use url::Url;

use super::login::{self, FORMLESS_FORM_ID, MAX_FIELDS};

/// Below this opacity a field is not shown to a person.
pub const MIN_VISIBLE_OPACITY: f64 = 0.1;
/// The longest value written into, or captured from, a page.
pub const MAX_VALUE_CHARS: usize = 1024;
/// Input types that are never a field.
const SKIPPED_TYPES: [&str; 8] = [
    "hidden", "submit", "button", "reset", "image", "file", "checkbox", "radio",
];
/// Input types whose values may carry a user name or password on submit capture.
const CAPTURABLE_TYPES: [&str; 4] = ["text", "email", "tel", "password"];

/// Raw DOM hit-test booleans at a field's centre, read mechanically by the content script.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HitFacts {
    pub present: bool,
    pub same: bool,
    pub inside: bool,
    pub label: bool,
}

/// Classifies raw DOM hit-test booleans into a visibility hit verdict (`none`, `self`, `inside`, `label`, `other`).
pub fn classify_hit(f: &HitFacts) -> &'static str {
    if !f.present {
        "none"
    } else if f.same {
        "self"
    } else if f.inside {
        "inside"
    } else if f.label {
        "label"
    } else {
        "other"
    }
}

/// Parses `facts.hit` as either raw [`HitFacts`] from the content script or a string verdict from legacy callers.
fn hit_from_value(value: &Value) -> Option<(String, HitFacts)> {
    if let Some(text) = value.as_str() {
        let raw = match text {
            "none" => HitFacts {
                present: false,
                same: false,
                inside: false,
                label: false,
            },
            "self" => HitFacts {
                present: true,
                same: true,
                inside: false,
                label: false,
            },
            "inside" => HitFacts {
                present: true,
                same: false,
                inside: true,
                label: false,
            },
            "label" => HitFacts {
                present: true,
                same: false,
                inside: false,
                label: true,
            },
            _ => HitFacts {
                present: true,
                same: false,
                inside: false,
                label: false,
            },
        };
        return Some((text.to_string(), raw));
    }
    let raw: HitFacts = serde_json::from_value(value.clone()).ok()?;
    Some((classify_hit(&raw).to_string(), raw))
}

/// Document-placement facts read mechanically by the content script.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaceSnapshot {
    pub locked: bool,
    pub top_frame: bool,
    pub origin: String,
    pub visibility: String,
}

/// The last line of the frame-change defence: refuses a write when the document is locked, framed, navigated or hidden.
pub fn place_refusal(place: &PlaceSnapshot, expected_origin: &str) -> Option<&'static str> {
    if place.locked {
        Some("locked")
    } else if !place.top_frame {
        Some("not_top_frame")
    } else if place.origin != expected_origin {
        Some("navigated")
    } else if place.visibility != "visible" {
        Some("not_visible")
    } else {
        None
    }
}

/// Canonical stamp string for an acceptable document placement at `origin`.
pub fn place_stamp(origin: &str) -> String {
    json!([false, true, origin, "visible"]).to_string()
}

/// True when a form is still connected and its submit snapshot still matches both the description and expectation.
/// Formless writes (`None` on all four) have no form element and are unchanged.
pub fn form_unchanged(
    connected: Option<bool>,
    seen: Option<&str>,
    described: Option<&str>,
    expected: Option<&str>,
) -> bool {
    match (connected, seen, described, expected) {
        (None, None, None, None) => true,
        (Some(true), Some(s), Some(d), Some(e)) => s == d && s == e,
        _ => false,
    }
}

/// Canonical stamp string for an unchanged, connected form snapshot (`None` for formless `"document"` writes).
pub fn form_stamp(form: Option<&str>) -> Option<String> {
    form.map(|snapshot| json!([true, snapshot]).to_string())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisibilityFacts {
    pub input_type: String,
    pub aria_hidden: bool,
    pub display: String,
    pub visibility: String,
    pub opacity: String,
    pub hit: String,
}

/// The number at the start of a text, as `Number.parseFloat` reads a computed opacity; `None` when there is none.
fn leading_number(text: &str) -> Option<f64> {
    let text = text.trim_start();
    (1..=text.len())
        .rev()
        .filter(|end| text.is_char_boundary(*end))
        .find_map(|end| text[..end].parse::<f64>().ok())
}

/// The opacity a person sees. `chain` is a `;` separated list of the computed opacity and filter of the field and of
/// everything it is drawn inside: opacities multiply, and so does each `opacity()` in a filter. Another filter is ignored.
fn seen_opacity(chain: &str) -> f64 {
    chain
        .split(';')
        .map(|part| {
            if part.contains("opacity(") {
                part.split("opacity(")
                    .skip(1)
                    .filter_map(leading_number)
                    .product::<f64>()
            } else {
                leading_number(part).unwrap_or(1.0)
            }
        })
        .product()
}

/// Shown, not transparent, not hidden from assistive technology, and the topmost thing at its centre is the field, part
/// of it, or its label.
pub fn visible_to_person(f: &VisibilityFacts) -> bool {
    f.input_type != "hidden"
        && !f.aria_hidden
        && f.display != "none"
        && f.visibility == "visible"
        && seen_opacity(&f.opacity) >= MIN_VISIBLE_OPACITY
        && matches!(f.hit.as_str(), "self" | "inside" | "label")
}

/// The origin of a URL, or "" when it does not parse.
pub fn origin_of(url: &str) -> String {
    Url::parse(url)
        .map(|u| u.origin().ascii_serialization())
        .unwrap_or_default()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmitButton {
    pub in_form: bool,
    #[serde(rename = "type")]
    pub kind: String,
    pub form_action: Option<String>,
}

/// The form's own action, unless one of its submit buttons names a target on another origin: that target is reported in
/// place of the form's, so the form is refused.
pub fn submit_target_of(action: &str, buttons: &[SubmitButton]) -> String {
    buttons
        .iter()
        .filter(|b| b.in_form && (b.kind == "submit" || b.kind == "image"))
        .filter_map(|b| b.form_action.as_deref())
        .find(|target| origin_of(target) != origin_of(action))
        .unwrap_or(action)
        .to_string()
}

/// One password, or two equal ones. `None` when the form is not a capture.
pub fn captured_password<'a>(values: &[&'a str]) -> Option<&'a str> {
    let first = *values.first()?;
    (!first.is_empty() && values.len() <= 2 && values.iter().all(|v| *v == first)).then_some(first)
}

/// Raw field facts decoded for visibility judgement and canonical comparison.
fn raw_facts_of(facts: &Value) -> Option<(VisibilityFacts, bool, bool, HitFacts)> {
    let text = |name: &str| facts.get(name).and_then(Value::as_str).map(str::to_string);
    let flag = |name: &str| facts.get(name).and_then(Value::as_bool);
    let disabled = flag("disabled")?;
    let read_only = flag("readOnly")?;
    let (hit, hit_raw) = hit_from_value(facts.get("hit")?)?;
    Some((
        VisibilityFacts {
            input_type: text("type")?,
            aria_hidden: flag("ariaHidden")?,
            display: text("display")?,
            visibility: text("visibility")?,
            opacity: text("opacity")?,
            hit,
        },
        disabled,
        read_only,
        hit_raw,
    ))
}

/// The facts of one field the page compares again at the moment of a write.
fn facts_of(field: &Value) -> Option<(VisibilityFacts, bool)> {
    let (vis, disabled, read_only, _) = raw_facts_of(field.get("facts")?)?;
    Some((vis, !disabled && !read_only))
}

/// Canonical stamp string for a field's raw DOM facts, compared mechanically by the content script before a write.
pub fn facts_stamp(facts: &Value) -> Option<String> {
    let (vis, disabled, read_only, hit_raw) = raw_facts_of(facts)?;
    Some(
        json!([
            vis.input_type,
            disabled,
            read_only,
            vis.aria_hidden,
            vis.display,
            vis.visibility,
            vis.opacity,
            hit_raw.present,
            hit_raw.same,
            hit_raw.inside,
            hit_raw.label,
        ])
        .to_string(),
    )
}

/// True when the field's facts seen at write time still match what the background judged.
pub fn same_facts(seen: &Value, expected: &Value) -> bool {
    let (Some((s_vis, s_dis, s_ro, _)), Some((e_vis, e_dis, e_ro, _))) =
        (raw_facts_of(seen), raw_facts_of(expected))
    else {
        return false;
    };
    s_dis == e_dis
        && s_ro == e_ro
        && s_vis.input_type == e_vis.input_type
        && s_vis.aria_hidden == e_vis.aria_hidden
        && s_vis.display == e_vis.display
        && s_vis.visibility == e_vis.visibility
        && s_vis.opacity == e_vis.opacity
        && s_vis.hit == e_vis.hit
}

/// One field as the rules read it: the page's reading, judged.
fn judged(raw: &Value) -> Option<Value> {
    let (facts, enabled) = facts_of(raw)?;
    let get = |name: &str| raw.get(name).cloned().unwrap_or(Value::Null);
    Some(json!({
        "key": get("key"),
        "type": facts.input_type,
        "autocomplete": get("autocomplete"),
        "name": get("name"),
        "id": get("id"),
        "visible": visible_to_person(&facts),
        "enabled": enabled,
        "box": get("box"),
        "inOpenShadowRoot": false,
    }))
}

/// The fields among the inputs the page listed: the first [`MAX_FIELDS`] that are of a type a person types into.
fn listed(raw: &Value) -> Option<Vec<&Value>> {
    let fields = raw.get("fields")?.as_array()?;
    Some(
        fields
            .iter()
            .filter(|f| {
                let kind = f
                    .pointer("/facts/type")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                !SKIPPED_TYPES.contains(&kind)
            })
            .take(MAX_FIELDS)
            .collect(),
    )
}

/// A form's submit snapshot is `[action, [type, formAction | null]...]` as JSON text.
fn target_of_snapshot(snapshot: &str) -> Option<String> {
    let parts: Vec<Value> = serde_json::from_str(snapshot).ok()?;
    let mut parts = parts.into_iter();
    let action = parts.next()?.as_str()?.to_string();
    let buttons: Vec<SubmitButton> = parts
        .map(|b| {
            Some(SubmitButton {
                in_form: true,
                kind: b.get(0)?.as_str()?.to_string(),
                form_action: b.get(1)?.as_str().map(str::to_string),
            })
        })
        .collect::<Option<_>>()?;
    Some(submit_target_of(&action, &buttons))
}

/// True when the form's submit snapshot lists a button that submits it.
pub fn has_submit_control(raw: &Value, form_id: &str) -> bool {
    raw.get("forms")
        .and_then(|forms| forms.get(form_id))
        .and_then(Value::as_str)
        .and_then(|snapshot| serde_json::from_str::<Vec<Value>>(snapshot).ok())
        .is_some_and(|parts| {
            parts.iter().skip(1).any(|button| {
                matches!(
                    button.get(0).and_then(Value::as_str),
                    Some("submit" | "image")
                )
            })
        })
}

/// True only when the reported facts show that a person can neither see nor reach the element: not rendered, without
/// size, fully transparent, or marked `aria-hidden` and taken out of the tab order. Below the fold, scrolled away and
/// covered are all within reach, and so is anything the description does not say enough about.
fn hidden_from_person(element: &Value) -> bool {
    let fact = |name: &str| element.get("facts").and_then(|facts| facts.get(name));
    let text = |name: &str| fact(name).and_then(Value::as_str);
    let side = |name: &str| {
        let size = element.get("box").and_then(|rect| rect.get(name));
        size.and_then(Value::as_f64)
    };
    text("display") == Some("none")
        || text("visibility").is_some_and(|value| value != "visible")
        || side("width").is_some_and(|width| width <= 0.0)
        || side("height").is_some_and(|height| height <= 0.0)
        || text("opacity").is_some_and(|chain| seen_opacity(chain) <= 0.0)
        || (fact("ariaHidden").and_then(Value::as_bool) == Some(true)
            && element.get("tabIndex").and_then(Value::as_i64) == Some(-1))
}

/// Whether the page has a password field a person could see or reach.
pub fn password_in_reach(raw: &Value) -> bool {
    let password =
        |field: &Value| field.pointer("/facts/type").and_then(Value::as_str) == Some("password");
    raw.get("fields")
        .and_then(Value::as_array)
        .is_none_or(|fields| {
            fields
                .iter()
                .any(|field| password(field) && !hidden_from_person(field))
        })
}

/// Whether the form holds a text area or a list a person could see or reach. `otherControls` describes each one; a
/// description without it (an older page script), or an entry that does not say its form, counts as holding one.
pub fn has_other_controls(raw: &Value, form_id: &str) -> bool {
    raw.get("otherControls")
        .and_then(Value::as_array)
        .is_none_or(|controls| {
            controls.iter().any(|control| {
                let form = control.get("formId").and_then(Value::as_str);
                form.is_none_or(|form| form == form_id) && !hidden_from_person(control)
            })
        })
}

/// The write for a user name step: one field, the user name. It takes no password, so it can carry none. The step was
/// judged with no password field in the person's reach, so the page must also see, as it writes, no password field but
/// those judged, each as it was (`expect.passwords`, key to stamp).
pub fn user_name_write(step: &login::UserStep, raw: &Value, origin: &str, username: &str) -> Value {
    let key = step.username_key.as_str();
    let mut expect = expectations_for_origin(raw, &step.form_id, &[key], origin);
    let passwords: Vec<&str> = raw
        .get("fields")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|f| f.pointer("/facts/type").and_then(Value::as_str) == Some("password"))
        .filter_map(|f| f.get("key").and_then(Value::as_str))
        .collect();
    let stamps = expectations(raw, &step.form_id, &passwords)
        .get("stamps")
        .cloned();
    if let Some(expect) = expect.as_object_mut() {
        expect.insert("passwords".into(), stamps.unwrap_or_else(|| json!({})));
    }
    json!({
        "type": super::routing::types::WRITE,
        "origin": origin,
        "formId": step.form_id,
        "steps": [{ "fieldKey": key, "value": username }],
        "expect": expect,
    })
}

/// The page's description facts as the report the login rules read, or `None` when it is not as described. The report
/// is still checked by type and size by [`login::parse_page_report`].
pub fn judge_report(raw: &Value) -> Option<Value> {
    let fields = listed(raw)?;
    let mut forms: Vec<(String, Vec<Value>)> = Vec::new();
    let mut order = Vec::new();
    for raw_field in fields {
        let form_id = raw_field.get("formId")?.as_str()?.to_string();
        let field = judged(raw_field)?;
        order.push(field.get("key")?.clone());
        match forms.iter_mut().find(|(id, _)| *id == form_id) {
            Some(form) => form.1.push(field),
            None => forms.push((form_id, vec![field])),
        }
    }
    let snapshots = raw.get("forms")?.as_object()?;
    let forms: Vec<Value> = forms
        .into_iter()
        .map(|(form_id, fields)| {
            let action = if form_id == FORMLESS_FORM_ID {
                None
            } else {
                Some(target_of_snapshot(snapshots.get(&form_id)?.as_str()?)?)
            };
            Some(json!({ "formId": form_id, "formAction": action, "fields": fields }))
        })
        .collect::<Option<_>>()?;
    Some(json!({ "viewport": raw.get("viewport")?, "forms": forms, "documentOrder": order }))
}

/// What the page must still see when it writes: each named field's facts and canonical stamps, and the form's submit
/// snapshot, exactly as they were when this description was judged.
pub fn expectations(raw: &Value, form_id: &str, keys: &[&str]) -> Value {
    let wanted: HashSet<&str> = keys.iter().copied().collect();
    let mut fields = Map::new();
    let mut stamps = Map::new();
    for f in raw
        .get("fields")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(key) = f.get("key").and_then(Value::as_str) else {
            continue;
        };
        if !wanted.contains(key) {
            continue;
        }
        let Some(facts) = f.get("facts") else {
            continue;
        };
        fields.insert(key.to_string(), facts.clone());
        if let Some(stamp) = facts_stamp(facts) {
            stamps.insert(key.to_string(), Value::String(stamp));
        }
    }
    let form = raw
        .get("forms")
        .and_then(|f| f.get(form_id))
        .cloned()
        .unwrap_or(Value::Null);
    let form_stamp = form_stamp(form.as_str())
        .map(Value::String)
        .unwrap_or(Value::Null);
    json!({
        "fields": fields,
        "stamps": stamps,
        "form": form,
        "formStamp": form_stamp,
    })
}

/// Expectations bound to `origin`, carrying the placement stamp the content script checks mechanically before writing.
pub fn expectations_for_origin(raw: &Value, form_id: &str, keys: &[&str], origin: &str) -> Value {
    let mut out = expectations(raw, form_id, keys);
    if let Some(map) = out.as_object_mut() {
        map.insert("place".into(), Value::String(place_stamp(origin)));
    }
    out
}

/// Classifies a refused page-agent reply (`{ ok: false, snapshot }`) against the message sent to it.
pub fn judge_write_refusal(reply: &Value, message: &Value) -> Option<&'static str> {
    if reply.get("ok").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let snapshot = reply.get("snapshot")?;
    let place: PlaceSnapshot = serde_json::from_value(snapshot.get("place")?.clone()).ok()?;
    let kind = message.get("type").and_then(Value::as_str).unwrap_or("");
    if kind == super::routing::types::DESCRIBE {
        return place.locked.then_some("locked");
    }
    let origin = message.get("origin").and_then(Value::as_str).unwrap_or("");
    if let Some(reason) = place_refusal(&place, origin) {
        return Some(reason);
    }
    let form_id = message.get("formId").and_then(Value::as_str).unwrap_or("");
    let expect = message.get("expect")?;
    let expected_fields = expect.get("fields");
    let form_connected = snapshot.get("formConnected").and_then(Value::as_bool);
    let form_snapshot = snapshot.get("formSnapshot").and_then(Value::as_str);
    let described_form = snapshot.get("describedForm").and_then(Value::as_str);
    let expected_form = expect.get("form").and_then(Value::as_str);
    let seen_fields = snapshot.get("fields");

    let check_field = |key: &str| -> Option<&'static str> {
        let Some(entry) = seen_fields.and_then(|f| f.get(key)) else {
            return Some("stale_field");
        };
        let entry_form = entry.get("formId").and_then(Value::as_str);
        let Some(seen) = entry.get("facts").filter(|v| !v.is_null()) else {
            return Some("stale_field");
        };
        if entry_form != Some(form_id) {
            return Some("stale_field");
        }
        let expected = expected_fields
            .and_then(|f| f.get(key))
            .unwrap_or(&Value::Null);
        if !same_facts(seen, expected) {
            return Some("field_not_usable");
        }
        None
    };

    if kind == super::routing::types::FILL_PAGE {
        let password_key = message
            .get("passwordKey")
            .and_then(Value::as_str)
            .unwrap_or("");
        if let Some(reason) = check_field(password_key) {
            return Some(reason);
        }
        if !form_unchanged(form_connected, form_snapshot, described_form, expected_form) {
            return Some("form_changed");
        }
        return None;
    }

    if kind == super::routing::types::WRITE {
        if snapshot.get("formKnown").and_then(Value::as_bool) != Some(true) {
            return Some("stale_form");
        }
        if !form_unchanged(form_connected, form_snapshot, described_form, expected_form) {
            return Some("form_changed");
        }
        if let Some(steps) = message.get("steps").and_then(Value::as_array) {
            for step in steps {
                let key = step.get("fieldKey").and_then(Value::as_str).unwrap_or("");
                if let Some(reason) = check_field(key) {
                    return Some(reason);
                }
            }
        }
        return None;
    }

    None
}

/// True when a login fill failed solely because the optional `usernameKey` changed while placement, form,
/// and `passwordKey` all remained valid: Rust then instructs the content script to write the password alone.
pub fn login_password_only_fallback(reply: &Value, message: &Value) -> bool {
    if reply.get("ok").and_then(Value::as_bool) == Some(true) {
        return false;
    }
    if message.get("type").and_then(Value::as_str) != Some(super::routing::types::FILL_PAGE) {
        return false;
    }
    let has_username = message
        .get("usernameKey")
        .and_then(Value::as_str)
        .is_some_and(|k| !k.is_empty());
    has_username && judge_write_refusal(reply, message).is_none()
}

/// Keeps only submitted values belonging to input types that can carry a user name or password (`text`, `email`, `tel`,
/// `password`). Hidden and other input values sent by the mechanical content script are discarded here.
pub fn filter_capture_values(fields: &[&Value], values: &Map<String, Value>) -> Map<String, Value> {
    let allowed: HashSet<&str> = fields
        .iter()
        .filter_map(|f| {
            let kind = f.pointer("/facts/type").and_then(Value::as_str)?;
            let key = f.get("key").and_then(Value::as_str)?;
            CAPTURABLE_TYPES.contains(&kind).then_some(key)
        })
        .collect();
    values
        .iter()
        .filter(|(k, _)| allowed.contains(k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

pub struct Capture {
    pub username: String,
    pub password: String,
}

/// The user name of a submitted login: the field the rules choose from the submitted form's own judged description.
pub fn captured_username(
    report: &login::PageReport,
    password_key: &str,
    values: &Map<String, Value>,
) -> String {
    login::username_key_on_page(report, "submitted", password_key)
        .and_then(|key| values.get(&key)?.as_str().map(str::to_string))
        .unwrap_or_default()
}

/// A submitted form as the page sent it (`{viewport, fields, documentOrder, values}`) judged: the captured password, the
/// field it is in, and the user name. `Ok(None)` is a form that is not a capture; `Err` is a message that is not one.
pub fn judge_capture(message: &Value) -> Result<Option<Capture>, &'static str> {
    const BAD: &str = "bad_message";
    let values = message
        .get("values")
        .and_then(Value::as_object)
        .ok_or(BAD)?;
    let raw_fields = listed(message).ok_or(BAD)?;
    let filtered = filter_capture_values(&raw_fields, values);
    let fields: Vec<Value> = raw_fields
        .into_iter()
        .map(judged)
        .collect::<Option<_>>()
        .ok_or(BAD)?;
    let order: Vec<Value> = fields
        .iter()
        .filter_map(|f| f.get("key").cloned())
        .collect();
    let report = json!({
        "viewport": message.get("viewport").ok_or(BAD)?,
        "forms": [{ "formId": "submitted", "formAction": null, "fields": fields }],
        "documentOrder": order,
    });
    let report = login::parse_page_report(&report).ok_or(BAD)?;
    let passwords: Vec<(&str, &str)> = report
        .forms
        .iter()
        .flat_map(|f| f.fields.iter())
        .filter(|f| f.kind == "password" && f.visible && f.enabled)
        .filter_map(|f| {
            let value = filtered.get(&f.key)?.as_str()?;
            (!value.is_empty()).then_some((f.key.as_str(), value))
        })
        .collect();
    let texts: Vec<&str> = passwords.iter().map(|p| p.1).collect();
    let (Some(password), Some(first)) = (captured_password(&texts), passwords.first()) else {
        return Ok(None);
    };
    let short: Map<String, Value> = filtered
        .iter()
        .filter(|(_, v)| {
            v.as_str()
                .is_some_and(|s| super::js_len(s) <= MAX_VALUE_CHARS)
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    Ok(Some(Capture {
        username: captured_username(&report, first.0, &short),
        password: password.to_string(),
    }))
}
