//! Dashlane CSV exports. Dashlane writes one CSV per kind of item (`credentials`, `securenotes`, `payments`, `ids`,
//! `personalInfo`), so the kind is read from the header row and each file is imported on its own. Columns are found
//! by header name, in any order. Extra usernames and the category are kept as custom fields.
//!
//! The header names are those of the export code Dashlane publishes: snake case in
//! <https://github.com/Dashlane/dashlane-web-extension> (`DataManagement/Export/Services`), camel case in
//! <https://github.com/Dashlane/android-apps> (`csvexport/model/ExportSchema.kt`).

use rightkit_password_vault::ItemKind;

use crate::assemble::{source_ref, Collector, Work};
use crate::error::{Error, Result};
use crate::model::{ImportBatch, Limits, SourceFormat};
use crate::table::{cell, parse, Header, Row};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sheet {
    Passwords,
    Payments,
    Documents,
    PersonalInfo,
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
    } else if has(head, &["type"]) && has(head, &["cc_number", "ccnumber"]) {
        Some(Sheet::Payments)
    } else if has(head, &["type"])
        && has(head, &["number"])
        && has(head, &["issue_date", "issuedate"])
    {
        Some(Sheet::Documents)
    } else if has(head, &["type"]) && has(head, &["item_name", "itemname"]) {
        Some(Sheet::PersonalInfo)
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
            "the header matches no Dashlane export (passwords, payments, IDs, personal info or notes)",
        )
    })?;
    let mut h = Header::new(head);
    let mut c = Collector::new(SourceFormat::DashlaneCsv, *limits);
    match sheet {
        Sheet::Passwords => passwords(&mut c, &mut h, body)?,
        Sheet::Payments => payments(&mut c, &mut h, body)?,
        Sheet::Documents => documents(&mut c, &mut h, body)?,
        Sheet::PersonalInfo => personal_info(&mut c, &mut h, body)?,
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
    let username = h.find(&["username", "user_name", "login"]);
    let username2 = h.find(&["username2", "user_name_2"]);
    let username3 = h.find(&["username3", "user_name_3"]);
    let password = h.find(&["password"]);
    let note = h.find(&["note", "notes"]);
    let otp = h.find(&["otpurl", "otpsecret", "otp"]);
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
        // The Android export writes the word `null` for an item without a one-time code.
        if g(otp) != "null" {
            w.secret("totp_seed", g(otp));
        }
        w.custom_field("username2", g(username2));
        w.custom_field("username3", g(username3));
        w.custom_field("category", g(category));
        w.unmapped_all(h.unmapped_in(row));
        c.accept(w)?;
    }
    Ok(())
}

/// `YYYY-MM`, when the two cells are a month and a four-digit year.
fn expiry_of(month: &str, year: &str) -> Option<String> {
    match (month.trim().parse::<u32>(), year.trim().parse::<u32>()) {
        (Ok(month @ 1..=12), Ok(year @ 1000..=9999)) => Some(format!("{year}-{month:02}")),
        _ => None,
    }
}

/// The first of `names` that is not blank, or `fallback`.
fn title_of<'a>(names: &[&'a str], fallback: &'a str) -> &'a str {
    names
        .iter()
        .copied()
        .find(|n| !n.trim().is_empty())
        .unwrap_or(fallback)
}

/// `payments.csv`: payment cards, and bank accounts, which are kept as notes.
fn payments(c: &mut Collector, h: &mut Header, body: &[Row]) -> Result<()> {
    let kind = h.find(&["type"]);
    let account_name = h.find(&["account_name", "accountname"]);
    let account_holder = h.find(&["account_holder", "accountholder"]);
    let card_number = h.find(&["cc_number", "ccnumber"]);
    let code = h.find(&["code"]);
    let month = h.find(&["expiration_month", "expirationmonth"]);
    let year = h.find(&["expiration_year", "expirationyear"]);
    let routing = h.find(&["routing_number", "routingnumber"]);
    let account_number = h.find(&["account_number", "accountnumber"]);
    let country = h.find(&["country"]);
    let bank = h.find(&["issuing_bank", "issuingbank"]);
    let note = h.find(&["note"]);
    let name = h.find(&["name"]);
    for row in body {
        let record = row.record();
        let g = |idx: Option<usize>| cell(row, idx);
        if row.cells.len() != h.len() {
            c.reject(
                "unknown",
                source_ref(&record, g(name)),
                format!("expected {} columns, found {}", h.len(), row.cells.len()),
            )?;
            continue;
        }
        let mut w = match g(kind).trim() {
            "payment_card" => {
                let title = title_of(&[g(name)], "Payment card");
                let mut w = Work::new(&record, title, ItemKind::Card);
                // On a card row `account_name` is the owner named on the card.
                w.field("cardholder", g(account_name));
                w.secret("number", g(card_number));
                w.secret("cvc", g(code));
                match expiry_of(g(month), g(year)) {
                    Some(expiry) => w.field("expiry", &expiry),
                    None => {
                        w.custom_field("expiration_month", g(month));
                        w.custom_field("expiration_year", g(year));
                    }
                }
                w
            }
            "bank" => {
                let title = title_of(&[g(name), g(account_name)], "Bank account");
                let mut w = Work::new(&record, title, ItemKind::Note);
                w.custom_field("account_name", g(account_name));
                w.custom_secret("cc_number", g(card_number));
                w.custom_secret("code", g(code));
                w.custom_field("expiration_month", g(month));
                w.custom_field("expiration_year", g(year));
                w
            }
            _ => {
                c.reject(
                    "unknown",
                    source_ref(&record, g(name)),
                    "the row's type is neither payment_card nor bank",
                )?;
                continue;
            }
        };
        w.custom_field("account_holder", g(account_holder));
        w.custom_field("routing_number", g(routing));
        w.custom_secret("account_number", g(account_number));
        w.custom_field("country", g(country));
        w.custom_field("issuing_bank", g(bank));
        w.secret("note", g(note));
        w.unmapped_all(h.unmapped_in(row));
        c.accept(w)?;
    }
    Ok(())
}

/// `ids.csv`: identity cards, passports, driving licences, social security and tax numbers. `name` is the holder.
fn documents(c: &mut Collector, h: &mut Header, body: &[Row]) -> Result<()> {
    let kind = h.find(&["type"]);
    let number = h.find(&["number"]);
    let holder = h.find(&["name"]);
    let issued = h.find(&["issue_date", "issuedate"]);
    let expires = h.find(&["expiration_date", "expirationdate"]);
    let place = h.find(&["place_of_issue", "placeofissue"]);
    let state = h.find(&["state"]);
    for row in body {
        let record = row.record();
        let g = |idx: Option<usize>| cell(row, idx);
        if row.cells.len() != h.len() {
            c.reject(
                "identity",
                source_ref(&record, g(holder)),
                format!("expected {} columns, found {}", h.len(), row.cells.len()),
            )?;
            continue;
        }
        let (label, secret) = match g(kind).trim() {
            "card" => ("ID card", "id_card_number"),
            "passport" => ("Passport", "passport_number"),
            "license" => ("Driving licence", "license_number"),
            "social_security" => ("Social security number", "ssn"),
            "tax_number" => ("Tax number", "tax_number"),
            _ => ("ID document", "document_number"),
        };
        let title = match g(holder).trim() {
            "" => label.to_string(),
            name => format!("{label} - {name}"),
        };
        let mut w = Work::new(&record, &title, ItemKind::Identity);
        w.secret(secret, g(number));
        w.field("full_name", g(holder));
        w.custom_field("issue_date", g(issued));
        w.custom_field("expiration_date", g(expires));
        w.custom_field("place_of_issue", g(place));
        w.field("state", g(state));
        w.unmapped_all(h.unmapped_in(row));
        c.accept(w)?;
    }
    Ok(())
}

/// `personalInfo.csv`: one row per name, email, phone number, address, company or website, told apart by `type`.
/// A row fills only the columns of its own kind, so one mapping serves them all.
fn personal_info(c: &mut Collector, h: &mut Header, body: &[Row]) -> Result<()> {
    let kind = h.find(&["type"]);
    // Here `title` is a form of address, not the name of the item.
    let honorific = h.find(&["title"]);
    let first = h.find(&["first_name", "firstname"]);
    let middle = h.find(&["middle_name", "middlename"]);
    let last = h.find(&["last_name", "lastname"]);
    let email = h.find(&["email"]);
    let item_name = h.find(&["item_name", "itemname"]);
    let phone = h.find(&["phone_number", "phonenumber"]);
    let address = h.find(&["address"]);
    let country = h.find(&["country"]);
    let state = h.find(&["state"]);
    let city = h.find(&["city"]);
    let zip = h.find(&["zip"]);
    let url = h.find(&["url"]);
    let others: Vec<(&str, Option<usize>)> = [
        ("login", "login"),
        ("date_of_birth", "dateofbirth"),
        ("place_of_birth", "placeofbirth"),
        ("email_type", "emailtype"),
        ("address_recipient", "addressrecipient"),
        ("address_building", "addressbuilding"),
        ("address_apartment", "addressapartment"),
        ("address_floor", "addressfloor"),
        ("address_door_code", "addressdoorcode"),
        ("job_title", "jobtitle"),
    ]
    .into_iter()
    .map(|(snake, camel)| (snake, h.find(&[snake, camel])))
    .collect();
    for row in body {
        let record = row.record();
        let g = |idx: Option<usize>| cell(row, idx);
        if row.cells.len() != h.len() {
            c.reject(
                "identity",
                source_ref(&record, g(item_name)),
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
        let title = title_of(
            &[
                g(item_name),
                &full_name,
                g(email),
                g(phone),
                g(address),
                g(url),
            ],
            "Personal info",
        );
        let mut w = Work::new(&record, title, ItemKind::Identity);
        w.custom_field("type", g(kind));
        w.custom_field("title", g(honorific));
        w.field("full_name", &full_name);
        w.field("email", g(email));
        w.field("phone_number", g(phone));
        w.field("address1", g(address));
        w.field("city", g(city));
        w.field("state", g(state));
        w.field("zipcode", g(zip));
        w.field("country", g(country));
        w.url(g(url));
        for (label, idx) in &others {
            w.custom_field(label, g(*idx));
        }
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
    fn the_published_password_header_keeps_the_one_time_code() -> Result<()> {
        let text = "username,username2,username3,title,password,note,url,category,otpUrl\n\
ada,,,Made up,made-up-pw,,https://example.com,,otpauth://totp/?secret=aaaa\n";
        let batch = import(text.as_bytes(), &limits())?;
        assert_eq!(
            first(&batch)?.secrets.get("totp_seed").map(|s| s.expose()),
            Some("otpauth://totp/?secret=aaaa")
        );
        assert!(batch.report.unmapped.is_empty());

        let text = "user_name,title,password,otp\nada,Made up,made-up-pw,null\n";
        let batch = import(text.as_bytes(), &limits())?;
        let item = first(&batch)?;
        assert_eq!(item.username.as_deref(), Some("ada"));
        assert!(!item.secrets.contains_key("totp_seed"));
        Ok(())
    }

    #[test]
    fn a_payments_sheet_holds_cards_and_bank_accounts() -> Result<()> {
        let text = "type,account_name,account_holder,cc_number,code,expiration_month,expiration_year,routing_number,account_number,country,issuing_bank,note,name\n\
bank,Savings,Ada,,,,,MADEUPBIC,MADEUPIBAN,,,,\n\
payment_card,Ada Lovelace,,4000000000000002,123,3,2030,,,,,,Travel card\n";
        let batch = import(text.as_bytes(), &limits())?;
        assert_eq!(batch.items.len(), 2);
        let bank = &batch.items[0];
        assert_eq!(bank.kind, ItemKind::Note);
        assert_eq!(bank.title, "Savings");
        assert_eq!(
            bank.secrets
                .get("custom.account_number")
                .map(|s| s.expose()),
            Some("MADEUPIBAN")
        );
        let card = &batch.items[1];
        assert_eq!(card.kind, ItemKind::Card);
        assert_eq!(card.title, "Travel card");
        assert_eq!(
            card.fields.get("expiry").map(String::as_str),
            Some("2030-03")
        );
        assert_eq!(
            card.secrets.get("number").map(|s| s.expose()),
            Some("4000000000000002")
        );
        assert_eq!(card.secrets.get("cvc").map(|s| s.expose()), Some("123"));
        assert!(batch.report.unmapped.is_empty());
        Ok(())
    }

    #[test]
    fn an_ids_sheet_keeps_the_numbers_secret_in_either_spelling() -> Result<()> {
        for header in [
            "type,number,name,issue_date,expiration_date,place_of_issue,state",
            "type,number,name,issueDate,expirationDate,placeOfIssue,state",
        ] {
            let text = format!("{header}\npassport,MADEUP1,Ada,2020-01-01,2030-01-01,London,\n");
            let batch = import(text.as_bytes(), &limits())?;
            let item = first(&batch)?;
            assert_eq!(item.kind, ItemKind::Identity);
            assert_eq!(item.title, "Passport - Ada");
            assert_eq!(
                item.secrets.get("passport_number").map(|s| s.expose()),
                Some("MADEUP1")
            );
            assert!(batch.report.unmapped.is_empty());
        }
        Ok(())
    }

    #[test]
    fn a_personal_info_sheet_titles_each_row_by_what_it_holds() -> Result<()> {
        let text = "type,title,first_name,last_name,email,item_name,phone_number,job_title\n\
name,MR,Ada,Lovelace,,,,\n\
email,,,,ada@example.com,Home mail,,\n\
number,,,,,,+44 20 0000 0000,\n\
company,,,,,Made Up Ltd,,Analyst\n";
        let batch = import(text.as_bytes(), &limits())?;
        let titles: Vec<&str> = batch.items.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Ada Lovelace",
                "Home mail",
                "+44 20 0000 0000",
                "Made Up Ltd"
            ]
        );
        assert_eq!(
            batch.items[3]
                .fields
                .get("custom.job_title")
                .map(String::as_str),
            Some("Analyst")
        );
        assert!(batch.report.rejected.is_empty());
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
