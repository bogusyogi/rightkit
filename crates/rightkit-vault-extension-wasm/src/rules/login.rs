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

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Login {
    pub form_id: String,
    /// Where the form sends, for [`same_step`]; the page is told nothing of it.
    #[serde(skip)]
    pub form_action: Option<String>,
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
            form_action: form.form_action.clone(),
            password_key: only.key.clone(),
            username_key: username_key_on_page(page, &form.form_id, &only.key),
        });
    }
    Err("no_login_form")
}

/// A page that asks for the user name first and the password on a later page or step.
#[derive(Debug, PartialEq, Eq)]
pub struct UserStep {
    pub form_id: String,
    pub form_action: Option<String>,
    pub username_key: String,
}

/// What a login fill writes into this page.
#[derive(Debug)]
pub enum Chosen {
    Password(Login),
    /// The user name alone. No password is ever written for it.
    UserName(UserStep),
}

/// A password form as [`choose_login`] picks it, or else a user name step. `raw` is the page's own description: the
/// step also needs to know the page's address, each form's buttons and whether it holds other controls.
pub fn choose_fill(
    page: &PageReport,
    raw: &Value,
    target: &FillTarget,
) -> Result<Chosen, &'static str> {
    match choose_login(page, target) {
        Err("no_login_form") => choose_user_step(page, raw, target).map(Chosen::UserName),
        other => other.map(Chosen::Password),
    }
}

/// What was chosen before the host was asked must still be what is chosen after: the same fields of the same form going
/// to the same place, and neither kind turns into the other.
pub fn same_step(before: &Chosen, after: &Chosen) -> Result<(), &'static str> {
    match (before, after) {
        (Chosen::Password(before), Chosen::Password(after)) if before == after => Ok(()),
        (Chosen::UserName(before), Chosen::UserName(after)) if before == after => Ok(()),
        _ => Err("binding_changed"),
    }
}

/// The one form that asks for a user name and nothing else, on a page with no password field in the person's reach and
/// no one-time code. It passes the same guard as a password form. In doubt the answer is that there is none.
fn choose_user_step(
    page: &PageReport,
    raw: &Value,
    target: &FillTarget,
) -> Result<UserStep, &'static str> {
    // A password field below the fold or covered still means this is no name step. One hidden from the person does not:
    // some first steps carry one, and nothing is written into it.
    let password_in_reach = super::page::password_in_reach(raw);
    let asks_for_a_code = page
        .forms
        .iter()
        .flat_map(|form| forms::fill_targets(&form.fields, page.viewport))
        .any(|field| has_token(field, "one-time-code"));
    if password_in_reach || asks_for_a_code {
        return Err("no_login_form");
    }
    // The page's own address counts too: outside a form it is all there is. A page that does not say is not offered.
    let Some(address) = raw.get("address").and_then(Value::as_str).and_then(judged) else {
        return Err("no_login_form");
    };
    let mut found = None;
    for form in &page.forms {
        // A second field to type into makes it a sign-up, a contact form or something not understood.
        let targets = forms::fill_targets(&form.fields, page.viewport);
        let [only] = targets.as_slice() else {
            continue;
        };
        if !names_the_user(only, form, raw, &address) {
            continue;
        }
        guard_form(
            &binding_for(form, target),
            target,
            &form.fields,
            page.viewport,
        )?;
        let step = UserStep {
            form_id: form.form_id.clone(),
            form_action: form.form_action.clone(),
            username_key: only.key.clone(),
        };
        if found.replace(step).is_some() {
            return Err("ambiguous_fields");
        }
    }
    found.ok_or("no_login_form")
}

/// In the address a form sends to: it makes an account, a subscription, a search or a reset, not a sign-in.
const NOT_A_SIGN_IN: [&str; 33] = [
    "signup",
    "regist",
    "subscri",
    "newsletter",
    "createaccount",
    "enroll",
    "join",
    "search",
    "forgot",
    "reset",
    "recover",
    "lost",
    "retrieve",
    "remind",
    "password/new",
    "passwords/new",
    "password/email",
    "user/password",
    "users/password",
    "user/new",
    "users/new",
    "account/new",
    "accounts/new",
    "user/create",
    "users/create",
    "account/create",
    "accounts/create",
    "newaccount",
    "newuser",
    "getstarted",
    "activat",
    "contact",
    "comment",
];
/// In a field's name or id: it is not the name of the person signing in.
const NOT_THEIR_NAME: [&str; 14] = [
    "search",
    "query",
    "newsletter",
    "subscri",
    "signup",
    "regist",
    "newuser",
    "confirm",
    "invite",
    "friend",
    "lost",
    "forgot",
    "reset",
    "recover",
];
/// Names and ids that mean the user name and nothing else.
const USER_NAMES: [&str; 9] = [
    "username",
    "userid",
    "userlogin",
    "loginid",
    "loginname",
    "loginusername",
    "loginemail",
    "signinusername",
    "signinemail",
];

/// Lower case without the marks that only separate words.
fn squeezed(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .filter(|c| !matches!(c, '-' | '_' | '.' | '[' | ']' | ' '))
        .collect()
}

fn has_token(field: &Field, token: &str) -> bool {
    forms::autocomplete_tokens(&field.autocomplete)
        .iter()
        .any(|t| t == token)
}

/// The longest address that is judged. A longer one names no user name step.
const MAX_ADDRESS_BYTES: usize = 8192;
/// Query names, squeezed, that say where the person goes after the sign-in.
const RETURN_PARAMETERS: [&str; 17] = [
    "continue",
    "return",
    "returnto",
    "returnurl",
    "redirect",
    "redirecturl",
    "redirecturi",
    "redirectto",
    "next",
    "followup",
    "goto",
    "dest",
    "destination",
    "url",
    "target",
    "service",
    "relaystate",
];

fn judged(address: &str) -> Option<url::Url> {
    (address.len() <= MAX_ADDRESS_BYTES)
        .then(|| url::Url::parse(address).ok())
        .flatten()
}

/// Whether the path, query or fragment of an address is one of [`NOT_A_SIGN_IN`]. The value of a return parameter that
/// is an address or a path says where the person goes after the sign-in, and nothing about this page.
fn is_other_business(address: &url::Url) -> bool {
    let query: String = address
        .query_pairs()
        .filter(|(name, value)| {
            let returns = RETURN_PARAMETERS.contains(&squeezed(name).as_str());
            !(returns && (value.starts_with('/') || value.contains("://")))
        })
        .map(|(name, value)| format!("{name}={value}&"))
        .collect();
    let rest = squeezed(&format!(
        "{}?{query}#{}",
        address.path(),
        address.fragment().unwrap_or_default()
    ));
    NOT_A_SIGN_IN.iter().any(|word| rest.contains(word))
}

/// `autocomplete="username"`; `autocomplete="email"` in a form that sends to a sign-in address; or, with a submit
/// control, a name that can mean nothing else. Only the first counts outside a form.
fn names_the_user(field: &Field, form: &PageForm, raw: &Value, address: &url::Url) -> bool {
    let kind = field.kind.to_lowercase();
    // A text area or a list to choose from makes it a comment or contact form.
    if !matches!(kind.as_str(), "" | "text" | "email" | "tel")
        || super::page::has_other_controls(raw, &form.form_id)
    {
        return false;
    }
    let names = [squeezed(&field.name), squeezed(&field.id)];
    if names
        .iter()
        .any(|name| NOT_THEIR_NAME.iter().any(|word| name.contains(word)))
        // A hidden field for a new password still says sign-up.
        || form
            .fields
            .iter()
            .any(|f| forms::is_password(f) && has_token(f, "new-password"))
    {
        return false;
    }
    // An address too long to judge says nothing good.
    let action = match form.form_action.as_deref() {
        Some(action) if action.len() > MAX_ADDRESS_BYTES => return false,
        action => action.and_then(judged),
    };
    if is_other_business(address) || action.as_ref().is_some_and(is_other_business) {
        return false;
    }
    if has_token(field, "username") {
        return true;
    }
    // Any other kind of value the page declares for the field is taken at its word.
    let says_otherwise = forms::autocomplete_tokens(&field.autocomplete)
        .iter()
        .any(|t| !matches!(t.as_str(), "email" | "on" | "off" | "webauthn"));
    if says_otherwise || form.form_id == FORMLESS_FORM_ID {
        return false;
    }
    if has_token(field, "email") {
        let signs_in_there = action.as_ref().is_some_and(|action| {
            action.path().split('/').map(squeezed).any(|part| {
                ["login", "signin", "logon"]
                    .iter()
                    .any(|word| part.contains(word))
                    || matches!(
                        part.as_str(),
                        "session" | "sessions" | "auth" | "authenticate" | "sso"
                    )
            })
        });
        if signs_in_there {
            return true;
        }
    }
    names.iter().any(|name| USER_NAMES.contains(&name.as_str()))
        && super::page::has_submit_control(raw, &form.form_id)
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
