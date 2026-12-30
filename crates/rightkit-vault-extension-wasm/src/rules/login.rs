//! The page report is checked by type and size; the login form, password field and user name field are chosen; a card or
//! identity fill needs a form of its kind; a plan is made from the first form that accepts it and is still the same place.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::forms::{self, Field, Rect, Viewport};
use super::frames::FillTarget;
use super::js_len;
use super::plan::{guard_form, FillInput, FormBinding};

pub const MAX_FORMS: usize = 100;
pub const MAX_FIELDS: usize = 300;
pub const MAX_FIELD_TEXT: usize = 2048;
const MAX_FORM_ID_CHARS: usize = 128;
const MAX_NAME_CHARS: usize = 256;
const MAX_TYPE_CHARS: usize = 32;
/// The formId of the fields that are in no form. The page agent uses the same name.
pub const FORMLESS_FORM_ID: &str = "document";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageForm {
    pub form_id: String,
    pub form_action: Option<String>,
    pub fields: Vec<Field>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageReport {
    pub viewport: Viewport,
    pub forms: Vec<PageForm>,
    pub document_order: Vec<String>,
}

fn short(record: &Map<String, Value>, name: &str, max: usize) -> Option<String> {
    let text = record.get(name)?.as_str()?;
    (js_len(text) <= max).then(|| text.to_string())
}

fn finite(record: &Map<String, Value>, name: &str) -> Option<f64> {
    record.get(name)?.as_f64().filter(|n| n.is_finite())
}

fn parse_field(raw: &Value) -> Option<Field> {
    let r = raw.as_object()?;
    let key = short(r, "key", MAX_FIELD_TEXT).filter(|k| !k.is_empty())?;
    let rect = r.get("box")?.as_object()?;
    Some(Field {
        key,
        kind: short(r, "type", MAX_TYPE_CHARS)?,
        autocomplete: short(r, "autocomplete", MAX_FIELD_TEXT)?,
        name: short(r, "name", MAX_NAME_CHARS)?,
        id: short(r, "id", MAX_NAME_CHARS)?,
        visible: r.get("visible")?.as_bool()?,
        enabled: r.get("enabled")?.as_bool()?,
        rect: Rect {
            x: finite(rect, "x")?,
            y: finite(rect, "y")?,
            width: finite(rect, "width")?,
            height: finite(rect, "height")?,
        },
        in_open_shadow_root: r.get("inOpenShadowRoot")?.as_bool()?,
    })
}

/// Each field key exactly once, and no other key.
fn checked_order(raw: &Value, forms: &[PageForm]) -> Option<Vec<String>> {
    let raw = raw.as_array()?;
    let all: Vec<&str> = forms
        .iter()
        .flat_map(|f| f.fields.iter().map(|field| field.key.as_str()))
        .collect();
    let known: HashSet<&str> = all.iter().copied().collect();
    if raw.len() > MAX_FIELDS || known.len() != all.len() || raw.len() != all.len() {
        return None;
    }
    let mut seen = HashSet::new();
    raw.iter()
        .map(|key| {
            let key = key.as_str()?;
            (known.contains(key) && seen.insert(key)).then(|| key.to_string())
        })
        .collect()
}

/// The report, or `None` when any part of it is not as described.
pub fn parse_page_report(raw: &Value) -> Option<PageReport> {
    let record = raw.as_object()?;
    let viewport = record.get("viewport")?.as_object()?;
    let viewport = Viewport {
        width: finite(viewport, "width")?,
        height: finite(viewport, "height")?,
    };
    let forms = record.get("forms")?.as_array()?;
    if forms.len() > MAX_FORMS {
        return None;
    }
    let mut out = Vec::new();
    for form in forms {
        let form = form.as_object()?;
        let form_id = short(form, "formId", MAX_FORM_ID_CHARS).filter(|id| !id.is_empty())?;
        let form_action = match form.get("formAction")? {
            Value::Null => None,
            _ => Some(short(form, "formAction", MAX_FIELD_TEXT)?),
        };
        let fields = form.get("fields")?.as_array()?;
        if fields.len() > MAX_FIELDS {
            return None;
        }
        out.push(PageForm {
            form_id,
            form_action,
            fields: fields.iter().map(parse_field).collect::<Option<_>>()?,
        });
    }
    let document_order = checked_order(record.get("documentOrder")?, &out)?;
    Some(PageReport {
        viewport,
        forms: out,
        document_order,
    })
}

pub fn binding_for(form: &PageForm, target: &FillTarget) -> FormBinding {
    FormBinding {
        tab_id: target.tab_id as f64,
        frame_id: target.frame_id as f64,
        document_id: target.document_id.clone(),
        origin: target.origin.clone(),
        form_id: form.form_id.clone(),
        form_action: form.form_action.clone(),
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Login {
    pub form_id: String,
    pub password_key: String,
    pub username_key: Option<String>,
}

/// The last text-like fill target before the password, in document order.
pub fn username_key_for<'a>(
    fields: impl IntoIterator<Item = &'a Field>,
    password_key: &str,
    viewport: Viewport,
) -> Option<String> {
    let mut found = None;
    for field in fields {
        if field.key == password_key {
            return found;
        }
        if matches!(field.kind.to_lowercase().as_str(), "text" | "email" | "tel")
            && forms::is_fill_target(field, viewport)
        {
            found = Some(field.key.clone());
        }
    }
    None
}

/// A password in a form takes its user name from that form; one in no form, from the whole page in document order.
pub fn username_key_on_page(
    page: &PageReport,
    form_id: &str,
    password_key: &str,
) -> Option<String> {
    if form_id != FORMLESS_FORM_ID {
        let form = page.forms.iter().find(|f| f.form_id == form_id)?;
        return username_key_for(&form.fields, password_key, page.viewport);
    }
    let by_key: HashMap<&str, &Field> = page
        .forms
        .iter()
        .flat_map(|f| f.fields.iter())
        .map(|f| (f.key.as_str(), f))
        .collect();
    let ordered = page
        .document_order
        .iter()
        .filter_map(|key| by_key.get(key.as_str()).copied());
    username_key_for(ordered, password_key, page.viewport)
}

/// The first sign-in or change-password form with a password to fill. It must pass the common guard and hold exactly one
/// password fill target.
pub fn choose_login(page: &PageReport, target: &FillTarget) -> Result<Login, &'static str> {
    for form in &page.forms {
        let kind = forms::classify_form(&form.fields, page.viewport);
        if kind != "sign-in" && kind != "change-password" {
            continue;
        }
        if !forms::fill_targets(&form.fields, page.viewport)
            .iter()
            .any(|f| forms::is_password(f))
        {
            continue;
        }
        let targets = guard_form(
            &binding_for(form, target),
            target,
            &form.fields,
            page.viewport,
        )?;
        let mut passwords = targets.into_iter().filter(|f| forms::is_password(f));
        let (Some(only), None) = (passwords.next(), passwords.next()) else {
            return Err("ambiguous_fields");
        };
        return Ok(Login {
            form_id: form.form_id.clone(),
            password_key: only.key.clone(),
            username_key: username_key_on_page(page, &form.form_id, &only.key),
        });
    }
    Err("no_login_form")
}

/// The first form of one of the kinds that passes the common guard for this place.
pub fn form_of_kind(page: &PageReport, target: &FillTarget, kinds: &[String]) -> Option<String> {
    page.forms
        .iter()
        .find(|form| {
            let kind = forms::classify_form(&form.fields, page.viewport);
            kinds.iter().any(|k| k == kind)
                && guard_form(
                    &binding_for(form, target),
                    target,
                    &form.fields,
                    page.viewport,
                )
                .is_ok()
        })
        .map(|form| form.form_id.clone())
}

/// The first form the plan accepts. It must still be the place it was before the host was asked.
pub fn plan_on_page<P>(
    before: &PageReport,
    after: &PageReport,
    target: &FillTarget,
    mut plan: impl FnMut(&FillInput) -> Result<P, String>,
) -> Result<P, String> {
    let mut first = None;
    for form in &after.forms {
        let input = FillInput {
            binding: binding_for(form, target),
            target: target.clone(),
            fields: form.fields.clone(),
            viewport: after.viewport,
        };
        match plan(&input) {
            Err(reason) => {
                first.get_or_insert(reason);
            }
            Ok(made) => {
                let same = before
                    .forms
                    .iter()
                    .find(|f| f.form_id == form.form_id)
                    .is_some_and(|earlier| binding_for(earlier, target) == input.binding);
                return if same {
                    Ok(made)
                } else {
                    Err("binding_changed".into())
                };
            }
        }
    }
    Err(first.unwrap_or_else(|| "nothing_to_fill".into()))
}
