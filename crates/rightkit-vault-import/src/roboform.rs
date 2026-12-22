//! RoboForm CSV export: `Name,Url,Login,Pwd,MatchUrl,Note,Folder`. Columns are found by header name. A row with a
//! login, a password or a URL is a login; a row with only a note is a note. A `MatchUrl` that differs from the URL is a
//! match rule, which the vault does not apply: it is listed as unmapped and the item is flagged.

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
    let name = h.find(&["name", "title"]);
    let url = h.find(&["url", "website"]);
    let login = h.find(&["login", "username"]);
    let password = h.find(&["pwd", "password"]).ok_or_else(|| {
        Error::format(
            "line 1",
            "the header has no `Pwd` column: this is not a RoboForm export",
        )
    })?;
    let match_url = h.find(&["matchurl"]);
    let note = h.find(&["note", "notes"]);
    let folder = h.find(&["folder"]);

    let mut c = Collector::new(SourceFormat::RoboformCsv, *limits);
    for row in rows {
        let record = row.record();
        let g = |idx: Option<usize>| cell(row, idx);
        let url_text = g(url).trim();
        let shown = if g(name).trim().is_empty() {
            url_text
        } else {
            g(name)
        };
        if row.cells.len() != h.len() {
            c.reject(
                "unknown",
                source_ref(&record, shown),
                format!("expected {} columns, found {}", h.len(), row.cells.len()),
            )?;
            continue;
        }
        let is_login = !url_text.is_empty()
            || !g(login).is_empty()
            || !g(Some(password)).is_empty();
        let kind = if is_login {
            ItemKind::Login
        } else if !g(note).is_empty() {
            ItemKind::Note
        } else {
            c.reject(
                "unknown",
                source_ref(&record, shown),
                "the row has a name but no content to import",
            )?;
            continue;
        };
        let mut w = Work::new(&record, shown, kind);
        w.username = Some(g(login).to_string());
        w.url(url_text);
        w.secret("password", g(Some(password)));
        w.secret("note", g(note));
        let matched = g(match_url).trim();
        if !matched.is_empty() && !matched.eq_ignore_ascii_case(url_text) {
            w.flag("match_rule_dropped");
            w.unmapped("MatchUrl");
        }
        w.folder = Some(g(folder).trim().to_string());
        w.unmapped_all(h.unmapped_in(row));
        c.accept(w)?;
    }
    c.note("A passkey is not imported from this RoboForm CSV: a site that used one must be registered again.");
    Ok(c.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ImportedItem;

    const GOOD: &str = "Name,Url,Login,Pwd,MatchUrl,Note,Folder\n\
Example,https://example.com/login,ada,correct-horse-42,https://example.com,,Work\n\
Bank,https://bank.example.org,bob,bank-pass-long-1,https://*.example.org,security question,Finance\n\
Wifi,,,,,network key 1234,Home\n";

    fn limits() -> Limits {
        Limits::default()
    }

    fn titled<'a>(batch: &'a ImportBatch, title: &str) -> Option<&'a ImportedItem> {
        batch.items.iter().find(|i| i.title == title)
    }

    #[test]
    fn a_roboform_export_imports_logins_and_notes_with_their_folders() -> Result<()> {
        let batch = import(GOOD.as_bytes(), &limits())?;
        assert_eq!(batch.report.format, "roboform_csv");
        assert_eq!(batch.items.len(), 3);
        assert!(batch.report.totals_reconcile);
        let example = titled(&batch, "Example").ok_or(Error::Invalid {
            what: "test item",
            reason: "Example is missing",
        })?;
        assert_eq!(example.folder.as_deref(), Some("Work"));
        assert!(example.origins.iter().any(|o| o.contains("example.com")));
        assert_eq!(
            example.secrets.get("password").map(|s| s.expose()),
            Some("correct-horse-42")
        );
        let wifi = titled(&batch, "Wifi").ok_or(Error::Invalid {
            what: "test item",
            reason: "Wifi is missing",
        })?;
        assert_eq!(wifi.kind, ItemKind::Note);
        Ok(())
    }

    #[test]
    fn a_match_url_that_differs_is_flagged_and_listed_as_unmapped() -> Result<()> {
        let batch = import(GOOD.as_bytes(), &limits())?;
        let bank = titled(&batch, "Bank").ok_or(Error::Invalid {
            what: "test item",
            reason: "Bank is missing",
        })?;
        assert!(batch
            .report
            .flagged
            .iter()
            .any(|f| f.item.title == bank.title && f.flags.iter().any(|x| x == "match_rule_dropped")));
        assert!(batch
            .report
            .unmapped
            .iter()
            .any(|u| u.item.title == bank.title && u.fields.iter().any(|x| x == "MatchUrl")));
        Ok(())
    }

    #[test]
    fn a_file_without_a_pwd_column_is_refused_by_name() -> Result<()> {
        let text = "Name,Url,Login\nExample,https://example.com,ada\n";
        let refused = import(text.as_bytes(), &limits());
        assert!(matches!(refused, Err(Error::Format { .. })));
        Ok(())
    }

    #[test]
    fn a_row_with_the_wrong_cell_count_is_rejected() -> Result<()> {
        let text = "Name,Url,Login,Pwd\nExample,https://example.com,ada\n";
        let batch = import(text.as_bytes(), &limits())?;
        assert!(batch.items.is_empty());
        assert_eq!(batch.report.rejected.len(), 1);
        assert!(batch.report.totals_reconcile);
        Ok(())
    }

    #[test]
    fn an_input_over_the_byte_limit_is_refused() -> Result<()> {
        let small = Limits {
            max_bytes: 30,
            ..Limits::default()
        };
        let refused = import(GOOD.as_bytes(), &small);
        assert!(matches!(refused, Err(Error::TooLarge { .. })));
        Ok(())
    }
}
