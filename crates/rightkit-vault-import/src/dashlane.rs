//! Dashlane CSV exports. Dashlane writes one CSV per kind of item (passwords, secure notes, payment cards and
//! identities), so the kind is read from the header row and each file is imported on its own. Columns are found by
//! header name, in any order. Extra usernames and the category are kept as custom fields.

use rightkit_password_vault::ItemKind;

use crate::assemble::{source_ref, Collector, Work};
use crate::error::{Error, Result};
use crate::model::{ImportBatch, Limits, SourceFormat};
use crate::table::{cell, parse, Header, Row};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sheet {
    Passwords,
    Cards,
    Identities,
    Notes,
}

/// Whether the header row has one of `names` (lower case, trimmed).
fn has(head: &Row, names: &[&str]) -> bool {
    head.cells
        .iter()
        .any(|c| names.contains(&c.trim().to_lowercase().as_str()))
}

fn sheet_of(head: &Row) -> Option<Sheet> {
    if has(head, &["password"]) {
        Some(Sheet::Passwords)
    } else if has(head, &["cardnumber", "card number", "ccnumber", "number"])
        && has(
            head,
            &[
                "expirationdate",
                "expiration date",
                "expirydate",
                "expiry date",
                "securitycode",
                "security code",
                "cvv",
                "cvc",
            ],
        )
    {
        Some(Sheet::Cards)
    } else if has(head, &["firstname", "lastname", "email"]) {
        Some(Sheet::Identities)
    } else if has(head, &["title"]) && has(head, &["note", "content"]) {
        Some(Sheet::Notes)
    } else {
        None
    }
}

pub(crate) fn import(bytes: &[u8], limits: &Limits) -> Result<ImportBatch> {
    let all = parse(bytes, limits)?;
    let (head, body) = all
        .split_first()
        .ok_or_else(|| Error::format("line 1", "the file is empty"))?;
    let sheet = sheet_of(head).ok_or_else(|| {
        Error::format(
            "line 1",
            "the header matches no Dashlane export (passwords, payment cards, identities or notes)",
        )
    })?;
    let mut h = Header::new(head);
    let mut c = Collector::new(SourceFormat::DashlaneCsv, *limits);
    match sheet {
        Sheet::Passwords => passwords(&mut c, &mut h, body)?,
        Sheet::Cards => cards(&mut c, &mut h, body)?,
        Sheet::Identities => identities(&mut c, &mut h, body)?,
        Sheet::Notes => notes(&mut c, &mut h, body)?,
    }
    c.note("Each Dashlane CSV holds one kind of item: import each file on its own.");
    Ok(c.finish())
}

fn passwords(c: &mut Collector, h: &mut Header, body: &[Row]) -> Result<()> {
    let title = h.find(&["title", "name"]);
    let url = h.find(&["url", "website"]);
    let username = h.find(&["username", "login"]);
    let username2 = h.find(&["username2"]);
    let username3 = h.find(&["username3"]);
    let password = h.find(&["password"]);
    let note = h.find(&["note", "notes"]);
    let otp = h.find(&["otpsecret", "otp"]);
    let category = h.find(&["category"]);
    for row in body {
        let record = row.record();
        let g = |idx: Option<usize>| cell(row, idx);
        let url_text = g(url).trim();
        let shown = if g(title).trim().is_empty() {
            url_text
        } else {
            g(title)
        };
        if row.cells.len() != h.len() {
            c.reject(
                "login",
                source_ref(&record, shown),
                format!("expected {} columns, found {}", h.len(), row.cells.len()),
            )?;
            continue;
        }
        let mut w = Work::new(&record, shown, ItemKind::Login);
        w.username = Some(g(username).to_string());
        w.url(url_text);
        w.secret("password", g(password));
        w.secret("note", g(note));
        w.secret("totp_seed", g(otp));
        w.custom_field("username2", g(username2));
        w.custom_field("username3", g(username3));
        w.custom_field("category", g(category));
        w.unmapped_all(h.unmapped_in(row));
        c.accept(w)?;
    }
    Ok(())
}

fn cards(c: &mut Collector, h: &mut Header, body: &[Row]) -> Result<()> {
    let title = h.find(&["title", "name"]);
    let holder = h.find(&["name on card", "cardholdername", "cardholder"]);
    let number = h.find(&["cardnumber", "card number", "ccnumber", "number"]);
    let code = h.find(&["securitycode", "security code", "cvv", "cvc"]);
    let expiry = h.find(&[
        "expirationdate",
        "expiration date",
        "expirydate",
        "expiry date",
    ]);
    let pin = h.find(&["pin"]);
    let note = h.find(&["note", "notes"]);
    for row in body {
        let record = row.record();
        let g = |idx: Option<usize>| cell(row, idx);
        if row.cells.len() != h.len() {
            c.reject(
                "card",
                source_ref(&record, g(title)),
                format!("expected {} columns, found {}", h.len(), row.cells.len()),
            )?;
            continue;
        }
        let mut w = Work::new(&record, g(title), ItemKind::Card);
        w.field("cardholder", g(holder));
        w.secret("number", g(number));
        w.secret("cvc", g(code));
        w.field("expiry", g(expiry));
        w.secret("pin", g(pin));
        w.secret("note", g(note));
        w.unmapped_all(h.unmapped_in(row));
        c.accept(w)?;
    }
    Ok(())
}

fn identities(c: &mut Collector, h: &mut Header, body: &[Row]) -> Result<()> {
    let title = h.find(&["title", "name"]);
    let first = h.find(&["firstname", "first name"]);
    let middle = h.find(&["middlename", "middle name"]);
    let last = h.find(&["lastname", "last name"]);
    let email = h.find(&["email"]);
    let phone = h.find(&["phonenumber", "phone number", "phone"]);
    let address = h.find(&["address", "address1", "address line 1"]);
    let address2 = h.find(&["address2", "address line 2"]);
    let city = h.find(&["city"]);
    let state = h.find(&["state"]);
    let zip = h.find(&["zipcode", "zip code", "zip"]);
    let country = h.find(&["country"]);
    for row in body {
        let record = row.record();
        let g = |idx: Option<usize>| cell(row, idx);
        if row.cells.len() != h.len() {
            c.reject(
                "identity",
                source_ref(&record, g(title)),
                format!("expected {} columns, found {}", h.len(), row.cells.len()),
            )?;
            continue;
        }
        let full_name = [g(first), g(middle), g(last)]
            .into_iter()
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect::<Vec<&str>>()
            .join(" ");
        let shown = if g(title).trim().is_empty() {
            full_name.as_str()
        } else {
            g(title)
        };
        let mut w = Work::new(&record, shown, ItemKind::Identity);
        w.field("full_name", &full_name);
        w.field("email", g(email));
        w.field("phone_number", g(phone));
        w.field("address1", g(address));
        w.field("address2", g(address2));
        w.field("city", g(city));
        w.field("state", g(state));
        w.field("zipcode", g(zip));
        w.field("country", g(country));
        w.unmapped_all(h.unmapped_in(row));
        c.accept(w)?;
    }
    Ok(())
}

fn notes(c: &mut Collector, h: &mut Header, body: &[Row]) -> Result<()> {
    let title = h.find(&["title", "name"]);
    let note = h.find(&["content", "note", "notes"]);
    let category = h.find(&["category"]);
    for row in body {
        let record = row.record();
        let g = |idx: Option<usize>| cell(row, idx);
        if row.cells.len() != h.len() {
            c.reject(
                "note",
                source_ref(&record, g(title)),
                format!("expected {} columns, found {}", h.len(), row.cells.len()),
            )?;
            continue;
        }
        let mut w = Work::new(&record, g(title), ItemKind::Note);
        w.secret("note", g(note));
        w.custom_field("category", g(category));
        w.unmapped_all(h.unmapped_in(row));
        c.accept(w)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ImportedItem;

    const PASSWORDS: &str =
        "username,username2,username3,title,password,note,url,category,otpSecret\n\
ada,ada.alt,,Example,correct-horse-42,recovery words,https://example.com,Work,JBSWY3DPEHPK3PXP\n";

    fn limits() -> Limits {
        Limits::default()
    }

    fn first(batch: &ImportBatch) -> Result<&ImportedItem> {
        batch.items.first().ok_or(Error::Invalid {
            what: "test item",
            reason: "the batch has no item",
        })
    }

    #[test]
    fn a_password_sheet_keeps_the_extra_usernames_as_custom_fields() -> Result<()> {
        let batch = import(PASSWORDS.as_bytes(), &limits())?;
        assert_eq!(batch.report.format, "dashlane_csv");
        let item = first(&batch)?;
        assert_eq!(item.kind, ItemKind::Login);
        assert_eq!(item.username.as_deref(), Some("ada"));
        assert_eq!(
            item.fields.get("custom.username2").map(String::as_str),
            Some("ada.alt")
        );
        assert_eq!(
            item.secrets.get("password").map(|s| s.expose()),
            Some("correct-horse-42")
        );
        assert!(item.secrets.contains_key("totp_seed"));
        assert!(batch.report.totals_reconcile);
        Ok(())
    }

    #[test]
    fn a_payment_card_sheet_is_told_apart_by_its_header() -> Result<()> {
        let text = "title,name on card,number,security code,expiry date,pin\n\
Travel card,Ada Lovelace,4000000000000002,123,12/2030,\n";
        let batch = import(text.as_bytes(), &limits())?;
        let item = first(&batch)?;
        assert_eq!(item.kind, ItemKind::Card);
        assert_eq!(
            item.fields.get("cardholder").map(String::as_str),
            Some("Ada Lovelace")
        );
        assert_eq!(
            item.fields.get("expiry").map(String::as_str),
            Some("12/2030")
        );
        assert_eq!(
            item.secrets.get("number").map(|s| s.expose()),
            Some("4000000000000002")
        );
        assert_eq!(item.secrets.get("cvc").map(|s| s.expose()), Some("123"));
        Ok(())
    }

    #[test]
    fn an_identity_sheet_joins_the_name_parts_and_keeps_the_email() -> Result<()> {
        let text = "title,firstname,middlename,lastname,email,phonenumber\n\
Home,Ada,,Lovelace,ada@example.com,+44 20 0000 0000\n";
        let batch = import(text.as_bytes(), &limits())?;
        let item = first(&batch)?;
        assert_eq!(item.kind, ItemKind::Identity);
        assert_eq!(
            item.fields.get("full_name").map(String::as_str),
            Some("Ada Lovelace")
        );
        assert_eq!(
            item.fields.get("email").map(String::as_str),
            Some("ada@example.com")
        );
        Ok(())
    }

    #[test]
    fn a_secure_note_sheet_keeps_its_content_as_a_secret() -> Result<()> {
        let text = "title,note,category\nWifi,network key 1234,Home\n";
        let batch = import(text.as_bytes(), &limits())?;
        let item = first(&batch)?;
        assert_eq!(item.kind, ItemKind::Note);
        assert_eq!(
            item.secrets.get("note").map(|s| s.expose()),
            Some("network key 1234")
        );
        Ok(())
    }

    #[test]
    fn a_header_that_matches_no_dashlane_sheet_is_refused() -> Result<()> {
        let refused = import(b"foo,bar\n1,2\n", &limits());
        assert!(matches!(refused, Err(Error::Format { .. })));
        Ok(())
    }

    #[test]
    fn a_row_with_the_wrong_cell_count_is_rejected() -> Result<()> {
        let text = "username,title,password\nada,Example\n";
        let batch = import(text.as_bytes(), &limits())?;
        assert!(batch.items.is_empty());
        assert_eq!(batch.report.rejected.len(), 1);
        assert!(batch.report.totals_reconcile);
        Ok(())
    }

    #[test]
    fn an_input_over_the_byte_limit_is_refused() -> Result<()> {
        let small = Limits {
            max_bytes: 24,
            ..Limits::default()
        };
        let refused = import(PASSWORDS.as_bytes(), &small);
        assert!(matches!(refused, Err(Error::TooLarge { .. })));
        Ok(())
    }
}
