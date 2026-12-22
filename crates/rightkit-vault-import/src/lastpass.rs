//! LastPass CSV export: `url,username,password,totp,extra,name,grouping,fav`. LastPass writes a secure note as a row
//! whose URL is the marker `http://sn`, with the note text in `extra`. The marker is not stored; the row becomes a note.
//! `grouping` is the folder and `fav` marks a favourite.

use rightkit_password_vault::ItemKind;

use crate::assemble::{source_ref, Collector, Work};
use crate::error::{Error, Result};
use crate::model::{ImportBatch, Limits, SourceFormat};
use crate::table::{cell, parse, Header};

/// The URL LastPass writes for a secure note.
const NOTE_MARKER: &str = "http://sn";

fn truthy(text: &str) -> bool {
    matches!(
        text.trim().to_lowercase().as_str(),
        "1" | "true" | "yes" | "y"
    )
}

pub(crate) fn import(bytes: &[u8], limits: &Limits) -> Result<ImportBatch> {
    let rows = parse(bytes, limits)?;
    let mut rows = rows.iter();
    let head = rows
        .next()
        .ok_or_else(|| Error::format("line 1", "the file is empty"))?;
    let mut h = Header::new(head);
    let url = h.find(&["url"]).ok_or_else(|| {
        Error::format(
            "line 1",
            "the header has no `url` column: this is not a LastPass export",
        )
    })?;
    let username = h.find(&["username"]);
    let password = h.find(&["password"]).ok_or_else(|| {
        Error::format(
            "line 1",
            "the header has no `password` column: this is not a LastPass export",
        )
    })?;
    let totp = h.find(&["totp"]);
    let extra = h.find(&["extra"]);
    let name = h.find(&["name"]).ok_or_else(|| {
        Error::format(
            "line 1",
            "the header has no `name` column: this is not a LastPass export",
        )
    })?;
    let grouping = h.find(&["grouping"]);
    let fav = h.find(&["fav"]);

    let mut c = Collector::new(SourceFormat::LastpassCsv, *limits);
    let mut saw_note = false;
    for row in rows {
        let record = row.record();
        let g = |idx: Option<usize>| cell(row, idx);
        let url_text = g(Some(url)).trim();
        let title = g(Some(name));
        if row.cells.len() != h.len() {
            c.reject(
                "login",
                source_ref(&record, title),
                format!("expected {} columns, found {}", h.len(), row.cells.len()),
            )?;
            continue;
        }
        let is_note = url_text.eq_ignore_ascii_case(NOTE_MARKER);
        let kind = if is_note {
            saw_note = true;
            ItemKind::Note
        } else {
            ItemKind::Login
        };
        let mut w = Work::new(&record, title, kind);
        w.username = Some(g(username).to_string());
        if !is_note {
            w.url(url_text);
        }
        w.secret("password", g(Some(password)));
        w.secret("totp_seed", g(totp));
        w.secret("note", g(extra));
        if truthy(g(fav)) {
            w.field("favorite", "true");
        }
        w.folder = Some(g(grouping).trim().to_string());
        w.unmapped_all(h.unmapped_in(row));
        c.accept(w)?;
    }
    if saw_note {
        c.note("LastPass secure notes are marked by the URL `http://sn`; the marker is not stored and each note keeps its text.");
    }
    c.note("A passkey is not imported from this LastPass CSV: a site that used one must be registered again.");
    Ok(c.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ImportedItem;

    const GOOD: &str = "url,username,password,totp,extra,name,grouping,fav\n\
https://example.com,ada,correct-horse-42,JBSWY3DPEHPK3PXP,recovery words,Example,Work,1\n\
http://sn,,,,Passport 123456789,Passport,Travel,0\n";

    fn limits() -> Limits {
        Limits::default()
    }

    fn titled<'a>(batch: &'a ImportBatch, title: &str) -> Option<&'a ImportedItem> {
        batch.items.iter().find(|i| i.title == title)
    }

    #[test]
    fn a_lastpass_export_imports_logins_and_marker_rows_as_notes() -> Result<()> {
        let batch = import(GOOD.as_bytes(), &limits())?;
        assert_eq!(batch.report.format, "lastpass_csv");
        assert_eq!(batch.items.len(), 2);
        assert!(batch.report.totals_reconcile);
        let login = titled(&batch, "Example").ok_or(Error::Invalid {
            what: "test item",
            reason: "Example is missing",
        })?;
        assert_eq!(login.kind, ItemKind::Login);
        assert_eq!(login.folder.as_deref(), Some("Work"));
        assert!(login.origins.iter().any(|o| o.contains("example.com")));
        assert_eq!(
            login.secrets.get("password").map(|s| s.expose()),
            Some("correct-horse-42")
        );
        assert!(login.secrets.contains_key("totp_seed"));
        let note = titled(&batch, "Passport").ok_or(Error::Invalid {
            what: "test item",
            reason: "Passport is missing",
        })?;
        assert_eq!(note.kind, ItemKind::Note);
        assert!(note.origins.is_empty());
        assert!(!note.fields.values().any(|v| v.contains("http://sn")));
        assert_eq!(
            note.secrets.get("note").map(|s| s.expose()),
            Some("Passport 123456789")
        );
        Ok(())
    }

    #[test]
    fn a_missing_name_column_is_refused_by_name() -> Result<()> {
        let text = "url,username,password\nhttps://example.com,ada,pw\n";
        let refused = import(text.as_bytes(), &limits());
        assert!(matches!(refused, Err(Error::Format { .. })));
        Ok(())
    }

    #[test]
    fn a_short_row_is_rejected_and_counted() -> Result<()> {
        let text = "url,username,password,totp,extra,name,grouping,fav\nhttps://example.com,ada\n";
        let batch = import(text.as_bytes(), &limits())?;
        assert!(batch.items.is_empty());
        assert_eq!(batch.report.rejected.len(), 1);
        assert!(batch.report.totals_reconcile);
        Ok(())
    }

    #[test]
    fn an_input_over_the_byte_limit_is_refused() -> Result<()> {
        let small = Limits {
            max_bytes: 40,
            ..Limits::default()
        };
        let refused = import(GOOD.as_bytes(), &small);
        assert!(matches!(refused, Err(Error::TooLarge { .. })));
        Ok(())
    }
}
