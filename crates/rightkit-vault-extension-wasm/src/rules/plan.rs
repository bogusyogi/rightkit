//! The binding a fill plan is made for, the checks before any plan, and the card and address plans. A plan never contains
//! a submit: it lists field writes only.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::forms::{self, Field, Viewport};
use super::frames::{propose_origin, FillTarget};
use super::{js_len, no_controls};

pub const MAX_ID_CHARS: usize = 256;
const MAX_VALUE_CHARS: usize = 256;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormBinding {
    pub tab_id: f64,
    pub frame_id: f64,
    pub document_id: String,
    pub origin: String,
    pub form_id: String,
    pub form_action: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FillInput {
    pub binding: FormBinding,
    pub target: FillTarget,
    pub fields: Vec<Field>,
    pub viewport: Viewport,
}

/// One field write. The value is a secret: the TypeScript wrapper boxes it before anything sees the plan.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    pub field_key: String,
    pub role: String,
    pub label: String,
    pub value: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub field_key: String,
    pub role: String,
    pub label: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FillPlan {
    pub binding: FormBinding,
    pub selection_id: String,
    pub steps: Vec<Step>,
    pub preview: Vec<Preview>,
}

pub fn check_binding(binding: &FormBinding) -> Option<&'static str> {
    let safe = |n: f64| n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0;
    if !safe(binding.tab_id) || !safe(binding.frame_id) {
        return Some("bad_binding");
    }
    if binding.document_id.is_empty()
        || binding.form_id.is_empty()
        || js_len(&binding.form_id) > MAX_ID_CHARS
    {
        return Some("bad_binding");
    }
    if propose_origin(&binding.origin).as_deref() != Ok(binding.origin.as_str()) {
        return Some("bad_origin");
    }
    let action = binding.form_action.as_ref()?;
    match propose_origin(action) {
        Err("insecure_page") => Some("submit_not_https"),
        Err(_) => Some("submit_refused"),
        Ok(origin) if origin != binding.origin => Some("submit_cross_origin"),
        Ok(_) => None,
    }
}

pub fn binding_matches_target(binding: &FormBinding, target: &FillTarget) -> bool {
    binding.tab_id == target.tab_id as f64
        && binding.frame_id == target.frame_id as f64
        && binding.document_id == target.document_id
        && binding.origin == target.origin
}

/// The common gate for every plan.
pub fn guard_form<'a>(
    binding: &FormBinding,
    target: &FillTarget,
    fields: &'a [Field],
    viewport: Viewport,
) -> Result<Vec<&'a Field>, &'static str> {
    if let Some(bad) = check_binding(binding) {
        return Err(bad);
    }
    if !binding_matches_target(binding, target) {
        return Err("binding_not_verified");
    }
    let targets = forms::fill_targets(fields, viewport);
    if targets.is_empty() {
        return Err("no_fields");
    }
    if forms::mixed_roots(targets.iter().copied()) {
        return Err("mixed_roots");
    }
    Ok(targets)
}

/// Plain text: no control characters, at most `max` characters by code point.
pub fn plain_text(value: &str, max: usize) -> bool {
    value.chars().count() <= max && no_controls(value)
}

fn digits(text: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit())
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CardSelection {
    pub id: String,
    pub holder: String,
    pub number: String,
    pub expiry_month: String,
    pub expiry_year: String,
    pub cvc: String,
    pub cvc_selected: bool,
}

/// The values by role, or `None` when anything the plan would need is malformed.
fn card_values(s: &CardSelection) -> Option<Vec<(&'static str, String)>> {
    let number = s.number.replace([' ', '-'], "");
    let month = s.expiry_month.trim();
    let year = s.expiry_year.trim();
    let month_ok = digits(month, 1, 2) && matches!(month.parse::<u8>(), Ok(1..=12));
    if !digits(&number, 12, 19)
        || !month_ok
        || !(digits(year, 2, 2) || digits(year, 4, 4))
        || !plain_text(&s.holder, MAX_VALUE_CHARS)
    {
        return None;
    }
    let month = format!("{month:0>2}");
    let mut values = vec![
        ("number", number),
        ("expiry-month", month.clone()),
        ("expiry-year", year.to_string()),
        // The combined field is always MM/YY; the separate year field keeps the owner's value.
        ("expiry", format!("{month}/{}", &year[year.len() - 2..])),
        ("holder", s.holder.clone()),
    ];
    if s.cvc_selected {
        if !digits(&s.cvc, 3, 4) {
            return None;
        }
        values.push(("cvc", s.cvc.clone()));
    }
    Some(values)
}

fn label(labels: &Value, role: &str) -> String {
    labels
        .get(role)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn finish(
    binding: &FormBinding,
    selection_id: &str,
    writes: Vec<(String, &'static str, String)>,
    labels: &Value,
) -> Result<FillPlan, &'static str> {
    if writes.is_empty() {
        return Err("nothing_to_fill");
    }
    let mut steps = Vec::new();
    let mut preview = Vec::new();
    for (field_key, role, value) in writes {
        preview.push(Preview {
            field_key: field_key.clone(),
            role: role.into(),
            label: label(labels, role),
        });
        steps.push(Step {
            field_key,
            role: role.into(),
            label: label(labels, role),
            value,
        });
    }
    Ok(FillPlan {
        binding: binding.clone(),
        selection_id: selection_id.into(),
        steps,
        preview,
    })
}

/// A card fill, only for a form that classifies as a card form; the CVC only when the owner selected it.
pub fn plan_card(
    input: &FillInput,
    s: &CardSelection,
    labels: &Value,
) -> Result<FillPlan, &'static str> {
    if !plain_text(&s.id, MAX_ID_CHARS) || s.id.is_empty() {
        return Err("bad_selection");
    }
    let targets = guard_form(&input.binding, &input.target, &input.fields, input.viewport)?;
    if forms::classify_form(&input.fields, input.viewport) != "card" {
        return Err("not_card_form");
    }
    let values = card_values(s).ok_or("bad_selection")?;
    let writes = targets
        .into_iter()
        .filter_map(|field| {
            let role = forms::card_role_of(field)?;
            let value = &values.iter().find(|(r, _)| *r == role)?.1;
            (!value.is_empty()).then(|| (field.key.clone(), role, value.clone()))
        })
        .collect();
    finish(&input.binding, &s.id, writes, labels)
}

pub const ADDRESS_ROLES: [&str; 12] = [
    "fullName",
    "givenName",
    "familyName",
    "organization",
    "line1",
    "line2",
    "city",
    "region",
    "postalCode",
    "country",
    "email",
    "phone",
];

/// An address fill. A checkout form may carry address fields; a login, sign-up or change-password form may not.
pub fn plan_address(
    input: &FillInput,
    selection: &Value,
    labels: &Value,
) -> Result<FillPlan, &'static str> {
    let id = selection
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if id.is_empty() || !plain_text(id, MAX_ID_CHARS) {
        return Err("bad_selection");
    }
    let value_of = |role: &str| selection.get("values")?.get(role)?.as_str();
    if !ADDRESS_ROLES
        .iter()
        .all(|role| value_of(role).is_some_and(|v| plain_text(v, MAX_VALUE_CHARS)))
    {
        return Err("bad_selection");
    }
    let targets = guard_form(&input.binding, &input.target, &input.fields, input.viewport)?;
    if !matches!(
        forms::classify_form(&input.fields, input.viewport),
        "address" | "card"
    ) {
        return Err("not_address_form");
    }
    let writes = targets
        .into_iter()
        .filter_map(|field| {
            let role = forms::address_role_of(field)?;
            let value = value_of(role)?;
            (!value.is_empty()).then(|| (field.key.clone(), role, value.to_string()))
        })
        .collect();
    finish(&input.binding, id, writes, labels)
}
