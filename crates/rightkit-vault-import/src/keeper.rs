//! Keeper CSV export. The file has no header row, so columns are read by position: title, login, password, URL,
//! notes, then custom fields as name and value pairs. Every custom value is kept as a secret, because the file does
//! not say which ones are sensitive. A row with a custom name and no value is rejected, not guessed.

use rightkit_password_vault::ItemKind;

use crate::assemble::{source_ref, Collector, Work};
use crate::error::{Error, Result};
use crate::model::{ImportBatch, Limits, SourceFormat};
use crate::table::{parse, Cell, Row};

/// The cell at `idx`, or the empty string when the row is shorter.
fn at(row: &Row, idx: usize) -> &str {
    row.cells.get(idx).map(|c: &Cell| c.as_str()).unwrap_or("")
}

pub(crate) fn import(bytes: &[u8], limits: &Limits) -> Result<ImportBatch> {
    let rows = parse(bytes, limits)?;
    if rows.is_empty() {
        return Err(Error::format("line 1", "the file is empty"));
    }
    let mut c = Collector::new(SourceFormat::KeeperCsv, *limits);
    for row in &rows {
        let record = row.record();
        let title = at(row, 0);
        let login = at(row, 1);
        let password = at(row, 2);
        let url = at(row, 3).trim();
        let notes = at(row, 4);
        let custom = row.cells.get(5..).unwrap_or(&[]);
        if custom.len() % 2 != 0 {
            c.reject(
                "unknown",
                source_ref(&record, title),
                "a custom field has a name but no value",
            )?;
            continue;
        }
        let has_login = !login.is_empty() || !password.is_empty() || !url.is_empty();
        let kind = if has_login {
            ItemKind::Login
        } else if !notes.is_empty() || !custom.is_empty() {
            ItemKind::Note
        } else {
            c.reject(
                "unknown",
                source_ref(&record, title),
                "the row has a title but no content to import",
            )?;
            continue;
        };
        let mut w = Work::new(&record, title, kind);
        if kind == ItemKind::Login {
            w.username = Some(login.to_string());
            w.url(url);
            w.secret("password", password);
        }
        w.secret("note", notes);
        for (n, pair) in custom.chunks(2).enumerate() {
            let label = pair.first().map(|c| c.as_str()).unwrap_or("").trim();
            let value = pair.get(1).map(|c| c.as_str()).unwrap_or("");
            let label = if label.is_empty() {
                format!("field {}", n + 1)
            } else {
                label.to_string()
            };
            w.custom_secret(&label, value);
        }
        c.accept(w)?;
    }
    c.note("Keeper CSV has no header row: the columns were read by position (title, login, password, URL, notes, then name and value pairs).");
    c.note("A passkey is not imported from this Keeper CSV: a site that used one must be registered again.");
    Ok(c.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ImportedItem;

    const GOOD: &str = "Example,ada,correct-horse-42,https://example.com,recovery words,PIN,4321\n\
Wifi,,,,network key 1234\n";

    fn limits() -> Limits {
        Limits::default()
    }

    fn titled<'a>(batch: &'a ImportBatch, title: &str) -> Option<&'a ImportedItem> {
        batch.items.iter().find(|i| i.title == title)
    }

    #[test]
    fn a_keeper_export_reads_columns_by_position_and_custom_pairs_as_secrets() -> Result<()> {
        let batch = import(GOOD.as_bytes(), &limits())?;
        assert_eq!(batch.report.format, "keeper_csv");
        assert_eq!(batch.items.len(), 2);
        assert!(batch.report.totals_reconcile);
        let login = titled(&batch, "Example").ok_or(Error::Invalid {
            what: "test item",
            reason: "Example is missing",
        })?;
        assert_eq!(login.kind, ItemKind::Login);
        assert_eq!(login.username.as_deref(), Some("ada"));
        assert_eq!(
            login.secrets.get("password").map(|s| s.expose()),
            Some("correct-horse-42")
        );
        assert_eq!(
            login.secrets.get("custom.PIN").map(|s| s.expose()),
            Some("4321")
        );
        let note = titled(&batch, "Wifi").ok_or(Error::Invalid {
            what: "test item",
            reason: "Wifi is missing",
        })?;
        assert_eq!(note.kind, ItemKind::Note);
        assert_eq!(
            note.secrets.get("note").map(|s| s.expose()),
            Some("network key 1234")
        );
        Ok(())
    }

    #[test]
    fn a_custom_name_without_a_value_rejects_that_row_only() -> Result<()> {
        let text = "Example,ada,pw-one-two-3,,,PIN\nWifi,,,,network key\n";
        let batch = import(text.as_bytes(), &limits())?;
        assert_eq!(batch.items.len(), 1);
        assert_eq!(batch.report.rejected.len(), 1);
        assert!(batch.report.totals_reconcile);
        Ok(())
    }

    #[test]
    fn an_empty_file_is_refused() -> Result<()> {
        let refused = import(b"\n\n", &limits());
        assert!(matches!(refused, Err(Error::Format { .. })));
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
