//! Keeper CSV export. The file has no header row, so columns are read by position: folder, title, login, password,
//! URL, notes, shared folder, then custom fields as name and value pairs. The pair `TFC:Keeper` is the seed of the
//! one-time codes. Every other custom value is kept as a secret, because the file does not say which ones are
//! sensitive. A row whose custom cells do not pair up is rejected, not guessed; an empty value is reported by its
//! position.
//!
//! The whole file is refused when it does not have this shape, because the folder, title and login are plain: a first
//! row that names the columns of another export, a row of fewer than 6 cells, or a row with a web address in the
//! password column and none in the URL column. Keeper's own header row is skipped.

use rightkit_password_vault::ItemKind;

use crate::assemble::{source_ref, Collector, Work};
use crate::error::{Error, Result};
use crate::model::{ImportBatch, Limits, SourceFormat};
use crate::table::{parse, Cell, Row};

/// Whether a custom field holds the seed of the one-time codes: `TFC:Keeper` in an export of the app,
/// `$oneTimeCode`, with or without a label, in one of Keeper Commander.
fn is_totp(label: &str) -> bool {
    label == "TFC:Keeper" || label.split(':').next() == Some("$oneTimeCode")
}

/// The cell at `idx`, or the empty string when the row is shorter.
fn at(row: &Row, idx: usize) -> &str {
    row.cells.get(idx).map(|c: &Cell| c.as_str()).unwrap_or("")
}

/// The first columns of Keeper's documented header row; the URL column has more than one name.
const HEADER: [&[&str]; 7] = [
    &["folder"],
    &["title"],
    &["login"],
    &["password"],
    &["website address", "login url", "url"],
    &["notes"],
    &["shared folder"],
];

fn is_keeper_header(row: &Row) -> bool {
    row.cells.len() >= 6
        && row.cells.iter().zip(HEADER).all(|(cell, names)| {
            names
                .iter()
                .any(|name| cell.trim().eq_ignore_ascii_case(name))
        })
}

/// Whether a row names columns: a password and two things it belongs to (one alone can be a
/// record's own words), or a column of another product's card or identity export.
fn is_header(row: &Row) -> bool {
    let named = |names: &[&str]| {
        row.cells
            .iter()
            .filter(|cell| {
                names
                    .iter()
                    .any(|name| cell.trim().eq_ignore_ascii_case(name))
            })
            .count()
    };
    let belongs_to = named(&[
        "title",
        "name",
        "url",
        "login",
        "username",
        "login name",
        "login_username",
        "web site",
    ]);
    (named(&["password", "pwd", "login_password"]) > 0 && belongs_to > 1)
        || named(&["cc_number", "issue_date", "security code"]) > 0
}

fn is_http(cell: &str) -> bool {
    let lower = cell.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// Keeper also writes an address without a scheme, such as `www.example.com`.
fn is_address(cell: &str) -> bool {
    let t = cell.trim();
    is_http(t) || (t.contains('.') && !t.contains("://") && !t.contains(char::is_whitespace))
}

/// The rows that hold records, after the whole file was checked for Keeper's shape. No error holds a cell.
fn records(rows: &[Row]) -> Result<&[Row]> {
    let records = match rows.split_first() {
        Some((first, rest)) if is_keeper_header(first) => rest,
        Some((first, _)) if is_header(first) => {
            return Err(Error::format(
                first.record(),
                "this is not a Keeper CSV export: the first row names the columns of another file",
            ));
        }
        _ => rows,
    };
    for row in records {
        if row.cells.len() < 6 {
            return Err(Error::format(
                row.record(),
                "this is not a Keeper CSV export: the row has fewer than 6 columns",
            ));
        }
        if is_http(at(row, 3)) && !is_address(at(row, 4)) {
            return Err(Error::format(
                row.record(),
                "this is not a Keeper CSV export: the web address is in the password column",
            ));
        }
    }
    Ok(records)
}

pub(crate) fn import(bytes: &[u8], limits: &Limits) -> Result<ImportBatch> {
    let rows = parse(bytes, limits)?;
    if rows.is_empty() {
        return Err(Error::format("line 1", "the file is empty"));
    }
    let mut c = Collector::new(SourceFormat::KeeperCsv, *limits);
    for row in records(&rows)? {
        let record = row.record();
        // A folder inside another one is written `outer\inner`.
        let folder = at(row, 0).trim().replace('\\', "/");
        let title = at(row, 1);
        let login = at(row, 2);
        let password = at(row, 3);
        let url = at(row, 4).trim();
        let notes = at(row, 5);
        let shared_folder = at(row, 6).trim().replace('\\', "/");
        let custom = row.cells.get(7..).unwrap_or(&[]);
        if custom.len() % 2 != 0 && custom.iter().any(|cell| !cell.is_empty()) {
            c.reject(
                "unknown",
                source_ref(&record, title),
                "the custom fields are not name and value pairs",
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
        if folder.is_empty() {
            w.folder = Some(shared_folder);
        } else {
            w.folder = Some(folder);
            w.custom_field("Shared Folder", &shared_folder);
        }
        for (n, pair) in custom.chunks_exact(2).enumerate() {
            let label = pair.first().map(|c| c.as_str()).unwrap_or("").trim();
            let value = pair.get(1).map(|c| c.as_str()).unwrap_or("");
            if is_totp(label) {
                w.secret("totp_seed", value);
                continue;
            }
            let label = if label.is_empty() {
                format!("field {}", n + 1)
            } else {
                label.to_string()
            };
            if value.is_empty() {
                // Never the label: in a shifted row it is somebody's value.
                w.unmapped(format!("custom field {}", n + 1));
            } else {
                w.custom_secret(&label, value);
            }
        }
        c.accept(w)?;
    }
    c.note("Keeper CSV has no header row: the columns were read by position (folder, title, login, password, URL, notes, shared folder, then name and value pairs).");
    c.note("A passkey is not imported from this Keeper CSV: a site that used one must be registered again.");
    Ok(c.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ImportedItem;

    const GOOD: &str = "Work\\Web,Example,ada,correct-horse-42,https://example.com,recovery words,,TFC:Keeper,JBSWY3DPEHPK3PXP,PIN,4321,Empty,\n\
,Wifi,,,,network key 1234,Home\n";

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
        assert_eq!(login.origins, ["https://example.com"]);
        assert_eq!(login.folder.as_deref(), Some("Work/Web"));
        assert!(login.fields.values().all(|v| v != "correct-horse-42"));
        assert_eq!(batch.report.unmapped.len(), 1);
        assert_eq!(batch.report.unmapped[0].fields, ["custom field 3"]);
        for (name, value) in [
            ("custom.PIN", "4321"),
            ("note", "recovery words"),
            ("totp_seed", "JBSWY3DPEHPK3PXP"),
        ] {
            let kept = login.secrets.get(name).map(|s| s.expose());
            assert_eq!(kept, Some(value), "{name}");
        }
        let note = titled(&batch, "Wifi").ok_or(Error::Invalid {
            what: "test item",
            reason: "Wifi is missing",
        })?;
        assert_eq!(note.kind, ItemKind::Note);
        assert_eq!(note.folder.as_deref(), Some("Home"));
        assert_eq!(
            note.secrets.get("note").map(|s| s.expose()),
            Some("network key 1234")
        );
        Ok(())
    }

    #[test]
    fn a_custom_name_without_a_value_rejects_that_row_only() -> Result<()> {
        let text = ",Example,ada,pw-one-two-3,,,,PIN\n,Wifi,,,,network key\n";
        let batch = import(text.as_bytes(), &limits())?;
        assert_eq!(batch.items.len(), 1);
        assert_eq!(batch.report.rejected.len(), 1);
        assert!(batch.report.totals_reconcile);
        Ok(())
    }

    #[test]
    fn a_file_of_another_shape_is_refused_without_naming_a_cell() {
        let good = ",Wifi,,,,network key\n";
        for text in [
            "Title,Login,Password,URL,Notes\nExample,ada,pw-made-up,https://example.com,\n",
            "\"url\",\"username\",\"password\",\"httpRealm\",\"formActionOrigin\",\"guid\"\n",
            "Title,Url,Username,Password,OTPAuth,Favorite,Archived,Tags,Notes\n",
            "type,account_name,account_holder,cc_number,code,expiration_month\n",
            "Example,ada,pw-made-up,https://example.com,\n",
            "Example,ada,pw-made-up,https://example.com,,\n",
        ] {
            let text = format!("{text}{good}");
            let message = match import(text.as_bytes(), &limits()) {
                Err(e @ Error::Format { .. }) => e.to_string(),
                _ => String::new(),
            };
            assert!(message.contains("not a Keeper CSV export"), "{text}");
            assert!(!message.contains("pw-made-up") && !message.contains("ada"));
        }
    }

    #[test]
    fn a_password_that_is_an_address_is_read_beside_a_web_address() -> Result<()> {
        let text = ",Hook,ada,https://example.com/hook/made-up,www.example.com,,\n";
        let batch = import(text.as_bytes(), &limits())?;
        assert_eq!(batch.items.len(), 1);
        Ok(())
    }

    #[test]
    fn keepers_own_header_row_is_not_a_login() -> Result<()> {
        let text = "Folder,Title,Login,Password,Website Address,Notes,Shared Folder,Custom Field1 Name,Custom Field1 Value\n\
,Example,ada,pw-made-up,https://example.com,,\n";
        let batch = import(text.as_bytes(), &limits())?;
        assert_eq!(batch.items.len(), 1);
        assert!(titled(&batch, "Title").is_none());
        assert!(batch.report.totals_reconcile);
        Ok(())
    }

    #[test]
    fn a_shifted_custom_value_stays_out_of_the_report() -> Result<()> {
        let text = ",Example,ada,pw-made-up,,,,made-up-secret,\n\
,Odd,ada,pw-made-up,,,,PIN,made-up-secret,\n\
,Padded,ada,pw-made-up,,,,\n";
        let batch = import(text.as_bytes(), &limits())?;
        assert_eq!(batch.items.len(), 2);
        assert_eq!(batch.report.rejected.len(), 1);
        assert_eq!(batch.report.unmapped.len(), 1);
        assert_eq!(batch.report.unmapped[0].fields, ["custom field 1"]);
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
