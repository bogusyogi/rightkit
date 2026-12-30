//! What the browser extension may fill beside a login: a card or an identity the person picked in the extension.
//!
//! A card or an identity belongs to no site, so no origin can be matched; the page must still be one a login could be
//! filled on. `vault.fill.list` names the choices and holds no value but a card's last four digits and an address's city
//! and country. `vault.fill.reveal` answers for ONE chosen item, only with the fields a checkout or address form has: a
//! card's security code only when asked for, never its PIN, never a date of birth or any other field.
//!
//! No site binding means the page is only what the caller says it is, so every reveal waits for the owner in the window
//! ([`super::owner::consent`]): it answers `approval_pending` until then, and is asked again.

use super::*;
use crate::template::{addresses, Address};
use crate::{MatchPolicy, WebOrigin};

pub(super) const METHODS: &[&str] = &["vault.fill.list", "vault.fill.reveal"];

fn wanted(params: &Value) -> JobResult<ItemKind> {
    match text(params, "kind")? {
        "card" => Ok(ItemKind::Card),
        "identity" => Ok(ItemKind::Identity),
        _ => Err(refuse("invalid", "`kind` must be `card` or `identity`")),
    }
}

/// A page a login could be filled on: https, no address literal, no look-alike host.
fn page(params: &Value) -> JobResult<String> {
    WebOrigin::parse(text(params, "url")?, &MatchPolicy::default())
        .map(|page| page.to_string())
        .map_err(|_| refuse("origin_refused", "nothing is filled on that page"))
}

pub(super) fn call(
    requests: &mut owner::Requests,
    vault: &Vault,
    conn: u64,
    method: &str,
    params: &Value,
    now: u64,
) -> JobResult<Value> {
    let page = page(params)?;
    let kind = wanted(params)?;
    let hidden = agent_collection_id(vault)?;
    let items = vault
        .list()
        .map_err(vault_error)?
        .into_iter()
        .filter(|item| item.kind == kind && hidden.as_deref() != Some(item.collection.as_str()));
    if method == "vault.fill.list" {
        let choices: Vec<Value> = items.flat_map(|item| choices(&item)).collect();
        return Ok(json!({ "items": choices }));
    }
    let id = text(params, "id")?;
    let item = items
        .into_iter()
        .find(|item| item.id == id)
        .ok_or_else(|| refuse("no_match", "no such item can be filled"))?;
    let collection = collection_name(vault, &item.collection)?;
    let approve = |fields: &[String]| {
        let wanted: Vec<owner::Wanted> = fields
            .iter()
            .map(|field| owner::Wanted {
                item: item.id.clone(),
                title: item.title.clone(),
                username: None,
                collection: collection.clone(),
                field: field.clone(),
            })
            .collect();
        let asked = if kind == ItemKind::Card {
            "card"
        } else {
            "address"
        };
        owner::consent(requests, conn, &page, &wanted, asked, now)
    };
    match kind {
        ItemKind::Card => card(vault, &item, params, approve),
        _ => identity(&item, params, approve),
    }
}

fn field(item: &ItemSummary, name: &str) -> String {
    item.fields.get(name).cloned().unwrap_or_default()
}

/// Those of `names` the item has a value for, so the owner is shown everything that would leave.
fn filled(item: &ItemSummary, names: &[&str]) -> Vec<String> {
    names
        .iter()
        .filter(|name| {
            item.fields
                .get(**name)
                .is_some_and(|value| !value.is_empty())
        })
        .map(|name| (*name).to_string())
        .collect()
}

/// One choice for a card; one per address for an identity, or one without when it has none.
fn choices(item: &ItemSummary) -> Vec<Value> {
    let one = |label: String, address: Option<&str>| json!({ "id": item.id, "title": item.title, "label": label, "address": address });
    if item.kind == ItemKind::Card {
        return vec![one(field(item, "last_four"), None)];
    }
    let found = addresses(&item.fields);
    if found.is_empty() {
        return vec![one(field(item, "full_name"), None)];
    }
    found
        .iter()
        .map(|address| {
            let place = [address.city.as_str(), address.country.as_str()];
            let place: Vec<&str> = place.into_iter().filter(|p| !p.is_empty()).collect();
            one(place.join(", "), Some(&address.id))
        })
        .collect()
}

/// Month and year from an expiry as people write it (`4/31`, `04/2031`, `2031-04`, `0431`): two digits and four. Both are
/// empty when it cannot be read, so the form is left for the person rather than filled with a guess.
fn expiry(text: &str) -> (String, String) {
    let parts: Vec<&str> = text
        .split(|c: char| !c.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .collect();
    let (month, year) = match parts.as_slice() {
        [year, month] if year.len() == 4 => (*month, *year),
        [month, year] => (*month, *year),
        [run] if matches!(run.len(), 4 | 6) => run.split_at(2),
        _ => return Default::default(),
    };
    let year = match year.len() {
        2 => format!("20{year}"),
        4 => year.to_string(),
        _ => return Default::default(),
    };
    match month.parse::<u8>() {
        Ok(month @ 1..=12) => (format!("{month:02}"), year),
        _ => Default::default(),
    }
}

fn card(
    vault: &Vault,
    item: &ItemSummary,
    params: &Value,
    approve: impl FnOnce(&[String]) -> JobResult<()>,
) -> JobResult<Value> {
    let secret = |name: &str| -> JobResult<Zeroizing<String>> {
        if !item.secret_fields.iter().any(|f| f == name) {
            return Ok(Zeroizing::default());
        }
        let value = vault.reveal(&item.id, name).map_err(vault_error)?;
        Ok(Zeroizing::new(value.expose().to_string()))
    };
    if !item.secret_fields.iter().any(|f| f == "number") {
        return Err(refuse("no_secret", "the card has no number"));
    }
    let with_code = params.get("cvc").and_then(Value::as_bool).unwrap_or(false);
    let mut fields = vec!["number".to_string()];
    fields.extend(with_code.then(|| "cvc".to_string()));
    fields.extend(filled(item, &["cardholder", "expiry"]));
    approve(&fields)?;
    let number = secret("number")?;
    let code = if with_code {
        secret("cvc")?
    } else {
        Zeroizing::default()
    };
    let (month, year) = expiry(&field(item, "expiry"));
    Ok(json!({
        "holder": field(item, "cardholder"),
        "number": number.as_str(),
        "expiry_month": month,
        "expiry_year": year,
        "cvc": code.as_str(),
    }))
}

fn identity(
    item: &ItemSummary,
    params: &Value,
    approve: impl FnOnce(&[String]) -> JobResult<()>,
) -> JobResult<Value> {
    let address = match params.get("address") {
        None | Some(Value::Null) => Address::default(),
        Some(Value::String(id)) => addresses(&item.fields)
            .into_iter()
            .find(|address| address.id == *id)
            .ok_or_else(|| refuse("no_match", "the identity has no such address"))?,
        Some(_) => return Err(refuse("invalid", "`address` must be text")),
    };
    let named = if address.id.is_empty() {
        "identity".to_string()
    } else {
        format!("address.{}", address.id)
    };
    let mut fields = vec![named];
    fields.extend(filled(item, &["full_name", "email", "phone_number"]));
    approve(&fields)?;
    Ok(json!({
        "full_name": field(item, "full_name"),
        "email": field(item, "email"),
        "phone": field(item, "phone_number"),
        "line1": address.line1,
        "line2": address.line2,
        "city": address.city,
        "region": address.region,
        "postal_code": address.postal_code,
        "country": address.country,
    }))
}

#[cfg(test)]
#[path = "../../tests/private/engine_fill.rs"]
mod tests;
