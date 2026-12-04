//! NordPass CSV. The column set is not published by NordPass (`09_NordPass_Migration.md` section 1): the first ten
//! columns are from a third-party guide, the rest from observed exports, so the reader works from the header row,
//! not from positions, and reports any column it does not know that holds data. Whether one-time-code seeds are
//! in the export is unknown; if a column carries one it appears in `unmapped` by name.

use rightkit_password_vault::ItemKind;

use crate::assemble::{source_ref, Collector, Work};
use crate::error::{Error, Result};
use crate::model::{ImportBatch, Limits, SourceFormat};
use crate::table::{cell, parse, split_urls, Header};

pub(crate) fn import(bytes: &[u8], limits: &Limits) -> Result<ImportBatch> {
    let rows = parse(bytes, limits)?;
    let mut rows = rows.iter();
    let head = rows
        .next()
        .ok_or_else(|| Error::format("line 1", "the file is empty"))?;
    let mut h = Header::new(head);
    let name = h
        .find(&["name", "title"])
        .ok_or_else(|| Error::format("line 1", "the header has no `name` column"))?;
    let url = h.find(&["url", "website"]);
    let more_urls = h.find(&["additional_urls"]);
    let username = h.find(&["username"]);
    let password = h.find(&["password"]);
    let note = h.find(&["note", "notes"]);
    let holder = h.find(&["cardholdername"]);
    let number = h.find(&["cardnumber"]);
    let cvc = h.find(&["cvc"]);
    let pin = h.find(&["pin"]);
    let expiry = h.find(&["expirydate"]);
    let zip = h.find(&["zipcode"]);
    let folder = h.find(&["folder"]);
    let kind_col = h.find(&["type"]);
    let full_name = h.find(&["full_name"]);
    let phone = h.find(&["phone_number"]);
    let email = h.find(&["email"]);
    let address1 = h.find(&["address1"]);
    let address2 = h.find(&["address2"]);
    let city = h.find(&["city"]);
    let country = h.find(&["country"]);
    let state = h.find(&["state"]);

    let mut c = Collector::new(SourceFormat::NordPassCsv, *limits);
    for row in rows {
        let record = row.record();
        let title = cell(row, Some(name));
        if row.cells.len() != h.len() {
            c.reject(
                "unknown",
                source_ref(&record, title),
                format!("expected {} columns, found {}", h.len(), row.cells.len()),
            )?;
            continue;
        }
        let g = |idx: Option<usize>| cell(row, idx);
        let ty = g(kind_col).trim().to_lowercase();
        let unmapped = h.unmapped_in(row);
        let identity_data = [
            full_name, phone, email, address1, address2, city, country, state,
        ]
        .iter()
        .any(|i| !g(*i).is_empty());
        let login_data = [url, more_urls, username, password]
            .iter()
            .any(|i| !g(*i).is_empty());
        let kind = match ty.as_str() {
            "" => {
                if !g(number).is_empty() {
                    Some(ItemKind::Card)
                } else if identity_data && !login_data {
                    Some(ItemKind::Identity)
                } else if login_data {
                    Some(ItemKind::Login)
                } else if !g(note).is_empty() {
                    Some(ItemKind::Note)
                } else {
                    None
                }
            }
            "password" | "login" | "logins" | "website" => Some(ItemKind::Login),
            "note" | "notes" | "secure_note" | "secure note" => Some(ItemKind::Note),
            "credit_card" | "creditcard" | "credit card" | "card" | "payment_card" => {
                Some(ItemKind::Card)
            }
            "identity" | "personal_info" | "personal info" | "personal_information" => {
                Some(ItemKind::Identity)
            }
            "folder" => {
                c.reject(
                    "unknown",
                    source_ref(&record, title),
                    "folder marker row, not an item",
                )?;
                continue;
            }
            other => {
                let shown: String = other
                    .chars()
                    .filter(|ch| ch.is_ascii_graphic())
                    .take(40)
                    .collect();
                c.reject(
                    "unknown",
                    source_ref(&record, title),
                    format!("unsupported item type `{shown}`"),
                )?;
                continue;
            }
        };
        let Some(kind) = kind else {
            c.reject(
                "unknown",
                source_ref(&record, title),
                "the row has a name but no content to import",
            )?;
            continue;
        };
        let mut w = Work::new(&record, title, kind);
        w.username = Some(g(username).to_string());
        w.url(g(url));
        for extra in split_urls(g(more_urls)) {
            w.url(&extra);
        }
        w.secret("password", g(password));
        w.secret("note", g(note));
        w.field("cardholder", g(holder));
        w.secret("number", g(number));
        w.secret("cvc", g(cvc));
        w.secret("pin", g(pin));
        w.field("expiry", g(expiry));
        w.field("zipcode", g(zip));
        w.field("full_name", g(full_name));
        w.field("phone_number", g(phone));
        w.field("email", g(email));
        w.field("address1", g(address1));
        w.field("address2", g(address2));
        w.field("city", g(city));
        w.field("state", g(state));
        w.field("country", g(country));
        w.folder = Some(g(folder).trim().to_string());
        w.unmapped_all(unmapped);
        c.accept(w)?;
    }
    c.note("NordPass does not export passkeys: any site that used a NordPass passkey must be registered again (09_NordPass_Migration.md step 5).");
    Ok(c.finish())
}
