//! 1Password CSV (the export 1Password 7 and 8 write). Only logins, secure notes and the columns below are in a CSV:
//! 1Password's own CSV export leaves out other item types and custom fields, so a source that needs them should use 1PUX.
//! Columns are found by header name; a column that is not read and holds data is reported as unmapped.

use rightkit_password_vault::ItemKind;

use crate::assemble::{source_ref, Collector, Work};
use crate::error::{Error, Result};
use crate::model::{ImportBatch, Limits, SourceFormat};
use crate::table::{cell, parse, Header};

fn truthy(text: &str) -> bool {
    matches!(
        text.trim().to_lowercase().as_str(),
        "true" | "1" | "yes" | "y"
    )
}

pub(crate) fn import(bytes: &[u8], limits: &Limits) -> Result<ImportBatch> {
    let rows = parse(bytes, limits)?;
    let mut rows = rows.iter();
    let head = rows
        .next()
        .ok_or_else(|| Error::format("line 1", "the file is empty"))?;
    let mut h = Header::new(head);
    let title_col = h
        .find(&["title", "name"])
        .ok_or_else(|| Error::format("line 1", "the header has no `Title` column"))?;
    let url = h.find(&["url", "website", "login url"]);
    let username = h.find(&["username", "login username"]);
    let password = h.find(&["password", "login password"]);
    let otp = h.find(&["otpauth", "one-time password", "otp", "totp"]);
    let notes = h.find(&["notes", "note"]);
    let tags = h.find(&["tags"]);
    let favorite = h.find(&["favorite"]);
    let archived = h.find(&["archived"]);
    let kind_col = h.find(&["type", "category"]);
    let folder = h.find(&["folder", "vault"]);

    let mut c = Collector::new(SourceFormat::OnePasswordCsv, *limits);
    for row in rows {
        let record = row.record();
        let title = cell(row, Some(title_col));
        if row.cells.len() != h.len() {
            c.reject(
                "unknown",
                source_ref(&record, title),
                format!("expected {} columns, found {}", h.len(), row.cells.len()),
            )?;
            continue;
        }
        let g = |idx: Option<usize>| cell(row, idx);
        let login_data = [url, username, password, otp]
            .iter()
            .any(|i| !g(*i).is_empty());
        let ty = g(kind_col).trim().to_lowercase();
        let kind = match ty.as_str() {
            "" | "login" | "password" => {
                if login_data || g(notes).is_empty() {
                    ItemKind::Login
                } else {
                    ItemKind::Note
                }
            }
            "secure note" | "note" | "securenote" => ItemKind::Note,
            "credit card" | "creditcard" | "card" => ItemKind::Card,
            "identity" => ItemKind::Identity,
            other => {
                let shown: String = other
                    .chars()
                    .filter(|ch| ch.is_ascii_graphic() || *ch == ' ')
                    .take(40)
                    .collect();
                c.reject(
                    "unknown",
                    source_ref(&record, title),
                    format!("unsupported item type `{shown}` (a CSV export does not carry it; use 1PUX)"),
                )?;
                continue;
            }
        };
        let unmapped = h.unmapped_in(row);
        if !login_data && g(notes).is_empty() && unmapped.is_empty() && ty.is_empty() {
            c.reject(
                "unknown",
                source_ref(&record, title),
                "the row has a title but no content to import",
            )?;
            continue;
        }
        let mut w = Work::new(&record, title, kind);
        w.username = Some(g(username).to_string());
        w.url(g(url));
        w.secret("password", g(password));
        w.secret("totp_seed", g(otp));
        w.secret("note", g(notes));
        w.field("tags", g(tags));
        if truthy(g(favorite)) {
            w.field("favorite", "true");
        }
        if truthy(g(archived)) {
            w.field("archived", "true");
            w.flag("archived_in_source");
        }
        w.folder = Some(g(folder).trim().to_string());
        w.unmapped_all(unmapped);
        c.accept(w)?;
    }
    c.note("Passkeys are not carried by a 1Password CSV: any site that used a 1Password passkey must be registered again (or exported as FIDO Credential Exchange).");
    Ok(c.finish())
}
