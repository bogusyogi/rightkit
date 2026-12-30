//! The rules as TypeScript calls them: values in and out as JSON. Where an answer is a choice among the caller's own
//! objects, their positions are returned, so the caller keeps the same objects.

use js_sys::Function;
use serde_json::{json, Value};
use wasm_bindgen::prelude::*;

use super::{js, read, value, Res};
use crate::rules::forms::{self, Field, Viewport};
use crate::rules::frames::{self, FillTarget, FrameSnapshot, Summary};
use crate::rules::holds::{self, Captured, DocumentKey, Held};
use crate::rules::lockdown::{self, Event, LockState};
use crate::rules::login::{self, PageForm, PageReport};
use crate::rules::plan::{self, CardSelection, FillInput, FormBinding};
use crate::rules::{accounts, generate, page, sites, wire};

fn out<T: serde::Serialize>(v: Res<T>) -> Result<JsValue, JsValue> {
    Ok(js(&v?))
}

fn verdict<T: serde::Serialize>(name: &str, made: Result<T, impl AsRef<str>>) -> Value {
    match made {
        Ok(v) => {
            let mut object = json!({ "ok": true });
            if let Some(map) = object.as_object_mut() {
                map.insert(name.into(), serde_json::to_value(v).unwrap_or_default());
            }
            object
        }
        Err(reason) => json!({ "ok": false, "reason": reason.as_ref() }),
    }
}

// ---- lockdown ------------------------------------------------------------------------------------------------------

#[wasm_bindgen]
pub fn lock_parse_reply(raw: JsValue) -> JsValue {
    js(&lockdown::parsed_reply_json(&value(&raw)))
}

#[wasm_bindgen]
pub fn lock_next(state: JsValue, event: JsValue) -> Result<JsValue, JsValue> {
    let state: LockState = read(&state)?;
    let kind = super::get(&event, "type").as_string().unwrap_or_default();
    let raw = value(&super::get(&event, "raw"));
    let code = super::get(&event, "code").as_string().unwrap_or_default();
    let event = match kind.as_str() {
        "reply" => Event::Reply {
            raw: &raw,
            at: super::get(&event, "at").as_f64().unwrap_or(f64::NAN),
        },
        "failure" => Event::Failure { code: &code },
        _ => Event::HostLost,
    };
    Ok(js(&lockdown::next(&state, event)))
}

#[wasm_bindgen]
pub fn lock_guard(state: JsValue, now: f64) -> Result<JsValue, JsValue> {
    let state: LockState = read(&state)?;
    Ok(js(&match lockdown::guard(&state, now) {
        Ok(epoch) => json!({ "allow": true, "epoch": epoch }),
        Err(reason) => json!({ "allow": false, "reason": reason }),
    }))
}

#[wasm_bindgen]
pub fn lock_unchanged(before: JsValue, after: JsValue) -> Result<bool, JsValue> {
    Ok(lockdown::unchanged(&read(&before)?, &read(&after)?))
}

#[wasm_bindgen]
pub fn lock_must_purge(state: JsValue) -> Result<bool, JsValue> {
    Ok(lockdown::must_purge(&read(&state)?))
}

#[wasm_bindgen]
pub fn lock_banner(state: JsValue) -> Result<String, JsValue> {
    Ok(lockdown::banner(&read(&state)?).into())
}

// ---- frames --------------------------------------------------------------------------------------------------------

#[wasm_bindgen]
pub fn propose_origin(url: &str) -> JsValue {
    js(&verdict("origin", frames::propose_origin(url)))
}

#[wasm_bindgen]
pub fn check_fill_frame(
    top: JsValue,
    target: JsValue,
    ancestors: JsValue,
) -> Result<JsValue, JsValue> {
    let top: FrameSnapshot = read(&top)?;
    let target: FrameSnapshot = read(&target)?;
    let ancestors: Vec<FrameSnapshot> = read(&ancestors)?;
    Ok(js(&verdict(
        "target",
        frames::check_fill_frame(&top, &target, &ancestors),
    )))
}

#[wasm_bindgen]
pub fn frame_changed(before: JsValue, after: JsValue) -> Result<Option<String>, JsValue> {
    Ok(frames::frame_changed(&read(&before)?, &read(&after)?).map(str::to_string))
}

#[wasm_bindgen]
pub fn tab_agrees_with_top(tab: JsValue, top: JsValue) -> Result<bool, JsValue> {
    let top: FrameSnapshot = read(&top)?;
    let status = super::get(&tab, "status").as_string();
    let url = super::get(&tab, "url").as_string();
    Ok(frames::tab_agrees_with_top(
        status.as_deref(),
        url.as_deref(),
        &top,
    ))
}

#[wasm_bindgen]
pub fn propose_update(username: &str, offered: JsValue) -> Result<JsValue, JsValue> {
    let offered: Vec<Summary> = read(&offered)?;
    Ok(js(&frames::propose_update(username, &offered)
        .map(|s| json!({ "id": s.id, "title": s.title }))))
}

#[wasm_bindgen]
pub fn valid_capture_fields(username: JsValue, password: JsValue) -> bool {
    match (username.as_string(), password.as_string()) {
        (Some(u), Some(p)) => frames::valid_capture_fields(&u, &p),
        _ => false,
    }
}

// ---- forms ---------------------------------------------------------------------------------------------------------

#[wasm_bindgen]
pub fn autocomplete_tokens(text: &str) -> JsValue {
    js(&forms::autocomplete_tokens(text))
}

/// The positions of the fields that are fill targets.
#[wasm_bindgen]
pub fn fill_target_positions(fields: JsValue, viewport: JsValue) -> Result<JsValue, JsValue> {
    let fields: Vec<Field> = read(&fields)?;
    let viewport: Viewport = read(&viewport)?;
    let kept: Vec<usize> = fields
        .iter()
        .enumerate()
        .filter(|(_, f)| forms::is_fill_target(f, viewport))
        .map(|(at, _)| at)
        .collect();
    Ok(js(&kept))
}

#[wasm_bindgen]
pub fn mixed_roots(targets: JsValue) -> Result<bool, JsValue> {
    let targets: Vec<Field> = read(&targets)?;
    Ok(forms::mixed_roots(&targets))
}

#[wasm_bindgen]
pub fn card_role_of(field: JsValue) -> Result<Option<String>, JsValue> {
    Ok(forms::card_role_of(&read(&field)?).map(str::to_string))
}

#[wasm_bindgen]
pub fn address_role_of(field: JsValue) -> Result<Option<String>, JsValue> {
    Ok(forms::address_role_of(&read(&field)?).map(str::to_string))
}

#[wasm_bindgen]
pub fn classify_form(fields: JsValue, viewport: JsValue) -> Result<String, JsValue> {
    let fields: Vec<Field> = read(&fields)?;
    Ok(forms::classify_form(&fields, read(&viewport)?).into())
}

// ---- login ---------------------------------------------------------------------------------------------------------

#[wasm_bindgen]
pub fn parse_page_report(raw: JsValue) -> JsValue {
    js(&login::parse_page_report(&value(&raw)))
}

#[wasm_bindgen]
pub fn binding_for(form: JsValue, target: JsValue) -> Result<JsValue, JsValue> {
    let form: PageForm = read(&form)?;
    out(Ok(login::binding_for(&form, &read(&target)?)))
}

#[wasm_bindgen]
pub fn username_key_for(
    fields: JsValue,
    password_key: &str,
    viewport: JsValue,
) -> Result<Option<String>, JsValue> {
    let fields: Vec<Field> = read(&fields)?;
    Ok(login::username_key_for(
        &fields,
        password_key,
        read(&viewport)?,
    ))
}

#[wasm_bindgen]
pub fn username_key_on_page(
    page: JsValue,
    form_id: &str,
    password_key: &str,
) -> Result<Option<String>, JsValue> {
    let page: PageReport = read(&page)?;
    Ok(login::username_key_on_page(&page, form_id, password_key))
}

#[wasm_bindgen]
pub fn choose_login(page: JsValue, target: JsValue) -> Result<JsValue, JsValue> {
    let page: PageReport = read(&page)?;
    let target: FillTarget = read(&target)?;
    Ok(js(&match login::choose_login(&page, &target) {
        Ok(l) => {
            json!({ "ok": true, "formId": l.form_id, "passwordKey": l.password_key, "usernameKey": l.username_key })
        }
        Err(reason) => json!({ "ok": false, "reason": reason }),
    }))
}

#[wasm_bindgen]
pub fn form_of_kind(
    page: JsValue,
    target: JsValue,
    kinds: JsValue,
    refusal: &str,
) -> Result<JsValue, JsValue> {
    let page: PageReport = read(&page)?;
    let target: FillTarget = read(&target)?;
    let kinds: Vec<String> = read(&kinds)?;
    Ok(js(&match login::form_of_kind(&page, &target, &kinds) {
        Some(form) => json!({ "ok": true, "formId": form }),
        None => json!({ "ok": false, "reason": refusal }),
    }))
}

/// `plan(input)` is the caller's card or address plan; the verdict it gave for the accepted form is returned as it is.
#[wasm_bindgen]
pub fn plan_on_page(
    before: JsValue,
    after: JsValue,
    target: JsValue,
    plan: Function,
) -> Result<JsValue, JsValue> {
    let before: PageReport = read(&before)?;
    let after: PageReport = read(&after)?;
    let target: FillTarget = read(&target)?;
    let mut thrown = None;
    let made = login::plan_on_page(&before, &after, &target, |input| {
        let given = plan.call1(&JsValue::NULL, &js(input)).map_err(|e| {
            thrown = Some(e);
            "failed".to_string()
        })?;
        if super::get(&given, "ok").as_bool() == Some(true) {
            Ok(given)
        } else {
            Err(super::get(&given, "reason").as_string().unwrap_or_default())
        }
    });
    if let Some(error) = thrown {
        return Err(error);
    }
    Ok(made.unwrap_or_else(|reason| js(&json!({ "ok": false, "reason": reason }))))
}

// ---- plans ---------------------------------------------------------------------------------------------------------

#[wasm_bindgen]
pub fn check_binding(binding: JsValue) -> Result<Option<String>, JsValue> {
    // A non-finite id crosses JSON as null: refused like any other unusable binding.
    Ok(match read::<FormBinding>(&binding) {
        Ok(b) => plan::check_binding(&b).map(str::to_string),
        Err(_) => Some("bad_binding".into()),
    })
}

#[wasm_bindgen]
pub fn binding_matches_target(binding: JsValue, target: JsValue) -> Result<bool, JsValue> {
    Ok(plan::binding_matches_target(
        &read(&binding)?,
        &read(&target)?,
    ))
}

#[wasm_bindgen]
pub fn binding_unchanged(before: JsValue, after: JsValue) -> Result<bool, JsValue> {
    let before: FormBinding = read(&before)?;
    Ok(before == read(&after)?)
}

/// `{ok, positions}` over the input's fields, or `{ok: false, reason}`.
#[wasm_bindgen]
pub fn guard_form(input: JsValue) -> Result<JsValue, JsValue> {
    let input: FillInput = read(&input)?;
    let made = plan::guard_form(&input.binding, &input.target, &input.fields, input.viewport).map(
        |targets| {
            input
                .fields
                .iter()
                .enumerate()
                .filter(|(_, f)| targets.iter().any(|t| std::ptr::eq(*t, *f)))
                .map(|(at, _)| at)
                .collect::<Vec<_>>()
        },
    );
    Ok(js(&verdict("positions", made)))
}

#[wasm_bindgen]
pub fn plain_text(text: &str, max: f64) -> bool {
    plan::plain_text(text, max as usize)
}

#[wasm_bindgen]
pub fn plan_card(input: JsValue, selection: JsValue, labels: JsValue) -> Result<JsValue, JsValue> {
    let input: FillInput = read(&input)?;
    let selection: CardSelection = read(&selection)?;
    Ok(js(&verdict(
        "plan",
        plan::plan_card(&input, &selection, &value(&labels)),
    )))
}

#[wasm_bindgen]
pub fn plan_address(
    input: JsValue,
    selection: JsValue,
    labels: JsValue,
) -> Result<JsValue, JsValue> {
    let input: FillInput = read(&input)?;
    Ok(js(&verdict(
        "plan",
        plan::plan_address(&input, &value(&selection), &value(&labels)),
    )))
}

#[wasm_bindgen]
pub fn choose_accounts(username: &str, offered: JsValue) -> Result<JsValue, JsValue> {
    let offered: Vec<Summary> = read(&offered)?;
    out(Ok(accounts::choose_accounts(username, &offered)))
}

// ---- what is held in memory ----------------------------------------------------------------------------------------

#[wasm_bindgen]
#[derive(Default)]
pub struct PendingStore(holds::PendingStore);

fn tabs(list: Vec<i64>) -> JsValue {
    js(&list)
}

#[wasm_bindgen]
impl PendingStore {
    #[wasm_bindgen(constructor)]
    pub fn new() -> PendingStore {
        PendingStore::default()
    }
    pub fn set(&mut self, tab: f64, captured: JsValue) -> Result<(), JsValue> {
        let captured: Captured = read(&captured)?;
        self.0.set(tab as i64, captured);
        Ok(())
    }
    pub fn get(&mut self, tab: f64, now: f64, origin: &str) -> JsValue {
        js(&self.0.get(tab as i64, now, origin))
    }
    pub fn drop_tab(&mut self, tab: f64) -> bool {
        self.0.drop_tab(tab as i64)
    }
    pub fn navigated(&mut self, tab: f64, origin: Option<String>) -> bool {
        self.0.navigated(tab as i64, origin.as_deref())
    }
    pub fn clear(&mut self) -> JsValue {
        tabs(self.0.clear())
    }
    pub fn size(&self) -> usize {
        self.0.size()
    }
    pub fn expired(&self, now: f64) -> JsValue {
        tabs(self.0.expired(now))
    }
}

#[wasm_bindgen]
#[derive(Default)]
pub struct DocumentSecretStore(holds::DocumentSecretStore);

#[wasm_bindgen]
impl DocumentSecretStore {
    #[wasm_bindgen(constructor)]
    pub fn new() -> DocumentSecretStore {
        DocumentSecretStore::default()
    }
    pub fn hold(
        &mut self,
        key: JsValue,
        source: &str,
        username: &str,
        password: &str,
        now: f64,
    ) -> Result<bool, JsValue> {
        let key: DocumentKey = read(&key)?;
        Ok(self.0.hold(key, source, username, password, now))
    }
    pub fn take(&mut self, key: JsValue, now: f64) -> Result<JsValue, JsValue> {
        let key: DocumentKey = read(&key)?;
        out(Ok(self.0.take(&key, now)))
    }
    pub fn restore(&mut self, key: JsValue, held: JsValue, now: f64) -> Result<bool, JsValue> {
        let key: DocumentKey = read(&key)?;
        let held: Held = read(&held)?;
        Ok(self.0.restore(&key, held, now))
    }
    pub fn navigated(
        &mut self,
        tab: f64,
        document: Option<String>,
        origin: Option<String>,
    ) -> bool {
        self.0
            .navigated(tab as i64, document.as_deref(), origin.as_deref())
    }
    pub fn drop_tab(&mut self, tab: f64) -> bool {
        self.0.drop_tab(tab as i64)
    }
    pub fn clear(&mut self) -> JsValue {
        tabs(self.0.clear())
    }
    pub fn expired(&self, now: f64) -> JsValue {
        tabs(self.0.expired(now))
    }
    pub fn size(&self) -> usize {
        self.0.size()
    }
}

#[wasm_bindgen]
#[derive(Default)]
pub struct SignInFlows(accounts::SignInFlows);

#[wasm_bindgen]
impl SignInFlows {
    #[wasm_bindgen(constructor)]
    pub fn new() -> SignInFlows {
        SignInFlows::default()
    }
    pub fn begin(&mut self, key: JsValue, now: f64) -> Result<(), JsValue> {
        self.0.begin(read(&key)?, now);
        Ok(())
    }
    pub fn advance(&mut self, key: JsValue, username: &str, now: f64) -> Result<bool, JsValue> {
        Ok(self.0.advance(&read(&key)?, username, now))
    }
    pub fn current(&mut self, key: JsValue, now: f64) -> Result<JsValue, JsValue> {
        let key: DocumentKey = read(&key)?;
        out(Ok(self.0.current(&key, now)))
    }
    pub fn finish(&mut self, key: JsValue) -> Result<bool, JsValue> {
        Ok(self.0.finish(&read(&key)?))
    }
    pub fn navigated(
        &mut self,
        tab: f64,
        document: Option<String>,
        origin: Option<String>,
    ) -> bool {
        self.0
            .navigated(tab as i64, document.as_deref(), origin.as_deref())
    }
    pub fn drop_tab(&mut self, tab: f64) -> bool {
        self.0.drop_tab(tab as i64)
    }
    pub fn clear(&mut self) -> JsValue {
        tabs(self.0.clear())
    }
    pub fn size(&self) -> usize {
        self.0.size()
    }
}

// ---- sites and generation ------------------------------------------------------------------------------------------

#[wasm_bindgen]
pub fn host_class(host: &str) -> String {
    sites::host_class(host).into()
}

#[wasm_bindgen]
pub fn site_verdict(rules: JsValue, url: &str) -> Result<JsValue, JsValue> {
    Ok(js(&match sites::site_verdict(&read(&rules)?, url) {
        Ok(()) => json!({ "ok": true }),
        Err(reason) => json!({ "ok": false, "reason": reason }),
    }))
}

#[wasm_bindgen]
pub fn disable_site(rules: JsValue, host: &str) -> Result<JsValue, JsValue> {
    Ok(js(&verdict(
        "rules",
        sites::disable_site(&read(&rules)?, host),
    )))
}

#[wasm_bindgen]
pub fn enable_site(rules: JsValue, host: &str) -> Result<JsValue, JsValue> {
    out(Ok(sites::enable_site(&read(&rules)?, host)))
}

#[wasm_bindgen]
pub fn opt_in_origin(rules: JsValue, url: &str) -> Result<JsValue, JsValue> {
    Ok(js(&verdict(
        "rules",
        sites::opt_in_origin(&read(&rules)?, url),
    )))
}

#[wasm_bindgen]
pub fn withdraw_opt_in(rules: JsValue, origin: &str) -> Result<JsValue, JsValue> {
    out(Ok(sites::withdraw_opt_in(&read(&rules)?, origin)))
}

#[wasm_bindgen]
pub fn parse_related_table(text: &str) -> JsValue {
    js(&sites::parsed_table_json(text))
}

#[wasm_bindgen]
pub fn related_origins(table: JsValue, origin: &str) -> Result<JsValue, JsValue> {
    out(Ok(sites::related_origins(&read(&table)?, origin)))
}

#[wasm_bindgen]
pub fn policy_for(field: JsValue) -> Result<JsValue, JsValue> {
    Ok(js(&generate::policy_json(&read(&field)?)))
}

// ---- the page and the wire -----------------------------------------------------------------------------------------

#[wasm_bindgen]
pub fn classify_hit(facts: JsValue) -> Result<String, JsValue> {
    Ok(page::classify_hit(&read(&facts)?).into())
}

#[wasm_bindgen]
pub fn place_refusal(place: JsValue, expected_origin: &str) -> Result<Option<String>, JsValue> {
    Ok(page::place_refusal(&read(&place)?, expected_origin).map(str::to_string))
}

#[wasm_bindgen]
pub fn same_facts(seen: JsValue, expected: JsValue) -> bool {
    page::same_facts(&value(&seen), &value(&expected))
}

#[wasm_bindgen]
pub fn form_unchanged(
    connected: Option<bool>,
    seen: Option<String>,
    described: Option<String>,
    expected: Option<String>,
) -> bool {
    page::form_unchanged(
        connected,
        seen.as_deref(),
        described.as_deref(),
        expected.as_deref(),
    )
}

#[wasm_bindgen]
pub fn judge_write_refusal(reply: JsValue, message: JsValue) -> Option<String> {
    page::judge_write_refusal(&value(&reply), &value(&message)).map(str::to_string)
}

#[wasm_bindgen]
pub fn visible_to_person(facts: JsValue) -> Result<bool, JsValue> {
    Ok(page::visible_to_person(&read(&facts)?))
}

#[wasm_bindgen]
pub fn origin_of(url: &str) -> String {
    page::origin_of(url)
}

#[wasm_bindgen]
pub fn submit_target_of(action: &str, buttons: JsValue) -> Result<String, JsValue> {
    let buttons: Vec<page::SubmitButton> = read(&buttons)?;
    Ok(page::submit_target_of(action, &buttons))
}

#[wasm_bindgen]
pub fn captured_password(values: JsValue) -> Result<Option<String>, JsValue> {
    let values: Vec<String> = read(&values)?;
    let values: Vec<&str> = values.iter().map(String::as_str).collect();
    Ok(page::captured_password(&values).map(str::to_string))
}

/// A submitted form as the page sent it, judged: `{username, password}`, or null when it is not a capture.
#[wasm_bindgen]
pub fn judge_capture(message: JsValue) -> Result<JsValue, JsValue> {
    let capture = page::judge_capture(&value(&message)).map_err(super::refusal)?;
    Ok(js(&capture.map(
        |c| json!({ "username": c.username, "password": c.password }),
    )))
}

#[wasm_bindgen]
pub fn page_expectations(
    raw: JsValue,
    form_id: &str,
    keys: JsValue,
    origin: Option<String>,
) -> Result<JsValue, JsValue> {
    let keys: Vec<String> = read(&keys)?;
    let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
    let built = match origin.as_deref() {
        Some(origin) => page::expectations_for_origin(&value(&raw), form_id, &keys, origin),
        None => page::expectations(&value(&raw), form_id, &keys),
    };
    Ok(js(&built))
}

#[wasm_bindgen]
pub fn page_params(target: JsValue) -> Result<JsValue, JsValue> {
    out(Ok(wire::page_params(&read(&target)?)))
}

#[wasm_bindgen]
pub fn capture_params(
    target: JsValue,
    captured: JsValue,
    update: JsValue,
) -> Result<JsValue, JsValue> {
    let username = super::get(&captured, "username")
        .as_string()
        .unwrap_or_default();
    let password = super::get(&captured, "password")
        .as_string()
        .unwrap_or_default();
    out(Ok(wire::capture_params(
        &read(&target)?,
        &username,
        &password,
        &value(&update),
    )))
}

#[wasm_bindgen]
pub fn captured_username(message: JsValue) -> Result<String, JsValue> {
    wire::captured_username(&value(&message)).map_err(super::refusal)
}

#[wasm_bindgen]
pub fn summaries_of(found: JsValue, max: f64) -> JsValue {
    js(&wire::summaries_of(&value(&found), max as usize))
}

#[wasm_bindgen]
pub fn profile_choices_of(found: JsValue, max: f64) -> JsValue {
    js(&wire::profile_choices_of(&value(&found), max as usize))
}

#[wasm_bindgen]
pub fn valid_item_id(id: JsValue, max: f64) -> bool {
    wire::valid_item_id(&value(&id), max as usize).is_some()
}

/// The constants TypeScript also names, so a test can hold the two together.
#[wasm_bindgen]
pub fn constants() -> JsValue {
    use crate::rules::routing::types;
    js(&json!({
        "FRESH_MS": lockdown::FRESH_MS as u32,
        "PENDING_TTL_MS": holds::PENDING_TTL_MS as u32,
        "HOLD_TTL_MS": holds::HOLD_TTL_MS as u32,
        "FLOW_TTL_MS": accounts::FLOW_TTL_MS as u32,
        "MAX_OFFERED_ACCOUNTS": accounts::MAX_OFFERED_ACCOUNTS,
        "MIN_FILL_SIDE": forms::MIN_FILL_SIDE as u32,
        "MAX_FORMS": login::MAX_FORMS, "MAX_FIELDS": login::MAX_FIELDS, "MAX_FIELD_TEXT": login::MAX_FIELD_TEXT,
        "FORMLESS_FORM_ID": login::FORMLESS_FORM_ID,
        "MAX_PASSWORD_BYTES": frames::MAX_PASSWORD_BYTES, "MAX_USERNAME_CHARS": frames::MAX_USERNAME_CHARS,
        "MAX_SELECTION_ID_CHARS": plan::MAX_ID_CHARS,
        "MAX_SITE_RULE_ENTRIES": sites::MAX_SITE_RULE_ENTRIES,
        "RELATED_TABLE_VERSION": sites::RELATED_TABLE_VERSION,
        "MAX_RELATED_TABLE_BYTES": sites::MAX_RELATED_TABLE_BYTES,
        "ASCII_SYMBOLS": generate::ASCII_SYMBOLS,
        "DEFAULT_MIN_LENGTH": generate::DEFAULT_MIN_LENGTH, "DEFAULT_MAX_LENGTH": generate::DEFAULT_MAX_LENGTH,
        "MAX_LENGTH_CEILING": generate::MAX_LENGTH_CEILING, "MAX_RULES_CHARS": generate::MAX_RULES_CHARS,
        "MIN_VISIBLE_OPACITY": page::MIN_VISIBLE_OPACITY,
        "APPROVAL_WAIT_MS": super::fill::APPROVAL_WAIT_MS as u32, "APPROVAL_POLL_MS": super::fill::APPROVAL_POLL_MS as u32,
        "PAGE_MESSAGES": { "lock": types::LOCK, "lockState": types::LOCK_STATE, "describe": types::DESCRIBE,
            "write": types::WRITE, "fill": types::FILL_PAGE, "captured": types::CAPTURED },
        "POPUP_MESSAGES": { "state": types::STATE, "fill": types::FILL, "card": types::CARD, "address": types::ADDRESS,
            "save": types::SAVE, "dismiss": types::DISMISS, "never": types::NEVER },
        "POPUP_VAULT_MESSAGE": types::VAULT,
    }))
}
