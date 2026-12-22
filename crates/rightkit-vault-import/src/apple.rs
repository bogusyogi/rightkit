//! Apple Passwords (iCloud Keychain) CSV export: `Title,URL,Username,Password,Notes,OTPAuth`. Columns are found by
//! header name. The OTPAuth column is a one-time-password URI or seed and is kept as the TOTP seed.

use rightkit_password_vault::ItemKind;

use crate::assemble::{source_ref, Collector, Work};
use crate::error::{Error, Result};
use crate::model::{ImportBatch, Limits, SourceFormat};
use crate::table::{cell, parse, Header};

pub(crate) fn import(bytes: &[u8], limits: &Limits) -> Result<ImportBatch> {
    let rows = parse(bytes, limits)?;
    let mut rows = rows.iter();
    let head = rows
        .next()
        .ok_or_else(|| Error::format("line 1", "the file is empty"))?;
    let mut h = Header::new(head);
    let title = h.find(&["title", "name"]).ok_or_else(|| {
        Error::format(
            "line 1",
            "the header has no `Title` column: this is not an Apple Passwords export",
        )
    })?;
    let url = h.find(&["url", "website"]);
    let username = h.find(&["username"]);
    let password = h.find(&["password"]).ok_or_else(|| {
        Error::format(
            "line 1",
            "the header has no `Password` column: this is not an Apple Passwords export",
        )
    })?;
    let notes = h.find(&["notes", "note"]);
    let otp = h.find(&["otpauth"]);

    let mut c = Collector::new(SourceFormat::AppleCsv, *limits);
    for row in rows {
        let record = row.record();
        let g = |idx: Option<usize>| cell(row, idx);
        let url_text = g(url).trim();
        let name = g(Some(title)).trim();
        let shown = if name.is_empty() { url_text } else { name };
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
        w.secret("password", g(Some(password)));
        w.secret("note", g(notes));
        w.secret("totp_seed", g(otp));
        w.unmapped_all(h.unmapped_in(row));
        c.accept(w)?;
    }
    c.note("This Apple Passwords CSV carries logins only: a passkey is not in it and must be registered again.");
    Ok(c.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ImportedItem;

    const GOOD: &str = "Title,URL,Username,Password,Notes,OTPAuth\n\
Example,https://example.com,ada,correct-horse-42,recovery words,otpauth://totp/Example?secret=JBSWY3DPEHPK3PXP\n\
Forum,https://forum.example.net/login,bob,forum-pass-long,,\n";

    fn limits() -> Limits {
        Limits::default()
    }

    fn titled<'a>(batch: &'a ImportBatch, title: &str) -> Option<&'a ImportedItem> {
        batch.items.iter().find(|i| i.title == title)
    }

    #[test]
    fn an_apple_export_maps_notes_and_the_one_time_code_to_secrets() -> Result<()> {
        let batch = import(GOOD.as_bytes(), &limits())?;
        assert_eq!(batch.report.format, "apple_csv");
        assert_eq!(batch.items.len(), 2);
        assert!(batch.report.totals_reconcile);
        let example = titled(&batch, "Example").ok_or(Error::Invalid {
            what: "test item",
            reason: "Example is missing",
        })?;
        assert_eq!(example.username.as_deref(), Some("ada"));
        assert_eq!(
            example.secrets.get("password").map(|s| s.expose()),
            Some("correct-horse-42")
        );
        assert_eq!(
            example.secrets.get("note").map(|s| s.expose()),
            Some("recovery words")
        );
        assert!(example.secrets.contains_key("totp_seed"));
        Ok(())
    }

    #[test]
    fn a_missing_password_column_is_refused_by_name() -> Result<()> {
        let text = "Title,URL,Username\nExample,https://example.com,ada\n";
        let refused = import(text.as_bytes(), &limits());
        assert!(matches!(refused, Err(Error::Format { .. })));
        Ok(())
    }

    #[test]
    fn a_row_with_extra_cells_is_rejected_not_shifted_into_columns() -> Result<()> {
        let text =
            "Title,URL,Username,Password\nExample,https://example.com,ada,pw-one-two-3,extra\n";
        let batch = import(text.as_bytes(), &limits())?;
        assert!(batch.items.is_empty());
        assert_eq!(batch.report.rejected.len(), 1);
        assert!(batch.report.totals_reconcile);
        Ok(())
    }

    #[test]
    fn an_input_over_the_byte_limit_is_refused() -> Result<()> {
        let small = Limits {
            max_bytes: 20,
            ..Limits::default()
        };
        let refused = import(GOOD.as_bytes(), &small);
        assert!(matches!(refused, Err(Error::TooLarge { .. })));
        Ok(())
    }
}
