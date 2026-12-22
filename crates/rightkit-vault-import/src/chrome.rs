//! Chrome, Edge, Brave and Opera password exports. All four write `name,url,username,password,note`. The columns are
//! found by header name, so their order does not matter. A row with a different number of cells than the header is
//! rejected with both counts, never guessed into columns.

use rightkit_password_vault::ItemKind;

use crate::assemble::{source_ref, Collector, Work};
use crate::error::{Error, Result};
use crate::model::{ImportBatch, Limits, SourceFormat};
use crate::table::{cell, parse, Header};

/// Read one browser password export. `format` names which browser wrote it and is kept in the report.
pub(crate) fn import(format: SourceFormat, bytes: &[u8], limits: &Limits) -> Result<ImportBatch> {
    let rows = parse(bytes, limits)?;
    let mut rows = rows.iter();
    let head = rows
        .next()
        .ok_or_else(|| Error::format("line 1", "the file is empty"))?;
    let mut h = Header::new(head);
    let name = h.find(&["name", "title"]);
    let url = h.find(&["url"]);
    let username = h.find(&["username"]);
    let password = h.find(&["password"]).ok_or_else(|| {
        Error::format(
            "line 1",
            "the header has no `password` column: this is not a browser password export",
        )
    })?;
    let note = h.find(&["note", "notes"]);

    let mut c = Collector::new(format, *limits);
    for row in rows {
        let record = row.record();
        let g = |idx: Option<usize>| cell(row, idx);
        let url_text = g(url).trim();
        let title = if g(name).trim().is_empty() {
            url_text
        } else {
            g(name)
        };
        if row.cells.len() != h.len() {
            c.reject(
                "login",
                source_ref(&record, title),
                format!("expected {} columns, found {}", h.len(), row.cells.len()),
            )?;
            continue;
        }
        let mut w = Work::new(&record, title, ItemKind::Login);
        w.username = Some(g(username).to_string());
        w.url(url_text);
        w.secret("password", g(Some(password)));
        w.secret("note", g(note));
        w.unmapped_all(h.unmapped_in(row));
        c.accept(w)?;
    }
    c.note("This browser CSV is read as logins only: a passkey is not imported from it and must be registered again.");
    Ok(c.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ImportedItem;

    const GOOD: &str = "name,url,username,password,note\n\
Example,https://example.com/login,ada,correct-horse-42,recovery words\n\
Plain,http://insecure.example.org,bob,hunter22,\n";

    fn limits() -> Limits {
        Limits::default()
    }

    fn titled<'a>(batch: &'a ImportBatch, title: &str) -> Option<&'a ImportedItem> {
        batch.items.iter().find(|i| i.title == title)
    }

    fn secret<'a>(item: &'a ImportedItem, name: &str) -> Option<&'a str> {
        item.secrets.get(name).map(|s| s.expose())
    }

    #[test]
    fn a_chrome_export_imports_each_login_with_its_secrets() -> Result<()> {
        let batch = import(SourceFormat::ChromeCsv, GOOD.as_bytes(), &limits())?;
        assert_eq!(batch.report.format, "chrome_csv");
        assert_eq!(batch.items.len(), 2);
        assert!(batch.report.totals_reconcile);
        let example = titled(&batch, "Example").ok_or(Error::Invalid {
            what: "test item",
            reason: "Example is missing",
        })?;
        assert_eq!(example.username.as_deref(), Some("ada"));
        assert_eq!(secret(example, "password"), Some("correct-horse-42"));
        assert_eq!(secret(example, "note"), Some("recovery words"));
        assert!(example.origins.iter().any(|o| o.contains("example.com")));
        Ok(())
    }

    #[test]
    fn an_http_url_is_flagged_and_kept_as_text_not_an_origin() -> Result<()> {
        let batch = import(SourceFormat::EdgeCsv, GOOD.as_bytes(), &limits())?;
        let plain = titled(&batch, "Plain").ok_or(Error::Invalid {
            what: "test item",
            reason: "Plain is missing",
        })?;
        assert!(plain.origins.is_empty());
        assert!(plain
            .fields
            .values()
            .any(|v| v == "http://insecure.example.org"));
        assert!(batch
            .report
            .flagged
            .iter()
            .any(|f| f.flags.iter().any(|x| x == "url_not_https")));
        Ok(())
    }

    #[test]
    fn columns_are_found_by_header_name_in_any_order() -> Result<()> {
        let text = "url,password,username,name\nhttps://example.com,pw-one-two-3,ada,Example\n";
        let batch = import(SourceFormat::BraveCsv, text.as_bytes(), &limits())?;
        let item = titled(&batch, "Example").ok_or(Error::Invalid {
            what: "test item",
            reason: "Example is missing",
        })?;
        assert_eq!(item.username.as_deref(), Some("ada"));
        assert_eq!(secret(item, "password"), Some("pw-one-two-3"));
        Ok(())
    }

    #[test]
    fn a_file_without_a_password_column_is_refused_by_name() -> Result<()> {
        let text = "name,url,username\nExample,https://example.com,ada\n";
        let refused = import(SourceFormat::OperaCsv, text.as_bytes(), &limits());
        assert!(matches!(refused, Err(Error::Format { .. })));
        Ok(())
    }

    #[test]
    fn a_row_with_the_wrong_cell_count_is_rejected_with_both_counts() -> Result<()> {
        let text = "name,url,username,password,note\nShort,https://example.com,ada\n";
        let batch = import(SourceFormat::ChromeCsv, text.as_bytes(), &limits())?;
        assert!(batch.items.is_empty());
        assert_eq!(batch.report.rejected.len(), 1);
        assert!(batch
            .report
            .rejected
            .iter()
            .any(|r| r.reason == "expected 5 columns, found 3"));
        assert!(batch.report.totals_reconcile);
        Ok(())
    }

    #[test]
    fn an_input_over_the_byte_limit_is_refused_before_parsing() -> Result<()> {
        let small = Limits {
            max_bytes: 16,
            ..Limits::default()
        };
        let refused = import(SourceFormat::ChromeCsv, GOOD.as_bytes(), &small);
        assert!(matches!(refused, Err(Error::TooLarge { .. })));
        Ok(())
    }
}
