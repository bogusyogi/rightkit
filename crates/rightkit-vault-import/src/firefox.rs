//! Firefox logins export (`about:logins` export to CSV): `url,username,password,httpRealm,formActionOrigin,guid,
//! timeCreated,timeLastUsed,timePasswordChanged`. Columns are found by header name. Firefox keeps no titles, so the
//! URL is the title. An HTTP-auth realm and a form action that differs from the page URL are kept as fields.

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
    let url = h.find(&["url"]).ok_or_else(|| {
        Error::format(
            "line 1",
            "the header has no `url` column: this is not a Firefox logins export",
        )
    })?;
    let username = h.find(&["username"]);
    let password = h.find(&["password"]).ok_or_else(|| {
        Error::format(
            "line 1",
            "the header has no `password` column: this is not a Firefox logins export",
        )
    })?;
    let realm = h.find(&["httprealm"]);
    let form = h.find(&["formactionorigin"]);
    let guid = h.find(&["guid"]);
    let created = h.find(&["timecreated"]);
    let used = h.find(&["timelastused"]);
    let changed = h.find(&["timepasswordchanged"]);

    let mut c = Collector::new(SourceFormat::FirefoxCsv, *limits);
    for row in rows {
        let record = row.record();
        let g = |idx: Option<usize>| cell(row, idx);
        let page = g(Some(url)).trim();
        let action = g(form).trim();
        let url_text = if page.is_empty() { action } else { page };
        let realm_text = g(realm).trim();
        let title = if url_text.is_empty() {
            realm_text
        } else {
            url_text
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
        w.field("source_http_realm", realm_text);
        if action != url_text {
            w.field("source_form_action_origin", action);
        }
        w.field("source_id", g(guid));
        w.field("source_created", g(created));
        w.field("source_last_used", g(used));
        w.field("source_password_changed", g(changed));
        w.unmapped_all(h.unmapped_in(row));
        c.accept(w)?;
    }
    c.note("This Firefox CSV is read as logins only: a passkey is not imported from it and must be registered again.");
    Ok(c.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ImportedItem;

    const GOOD: &str = "url,username,password,httpRealm,formActionOrigin,guid,timeCreated,timeLastUsed,timePasswordChanged\n\
https://example.com,ada,correct-horse-42,,https://example.com,{1f}, 1700000000000,1700000100000,1700000200000\n\
https://intranet.example.org,bob,long-enough-pass,Staff area,,{2f},1700000000001,,\n";

    fn limits() -> Limits {
        Limits::default()
    }

    fn titled<'a>(batch: &'a ImportBatch, title: &str) -> Option<&'a ImportedItem> {
        batch.items.iter().find(|i| i.title == title)
    }

    #[test]
    fn a_firefox_export_imports_logins_and_keeps_the_realm_and_times() -> Result<()> {
        let batch = import(GOOD.as_bytes(), &limits())?;
        assert_eq!(batch.report.format, "firefox_csv");
        assert_eq!(batch.items.len(), 2);
        assert!(batch.report.totals_reconcile);
        let bob = titled(&batch, "https://intranet.example.org").ok_or(Error::Invalid {
            what: "test item",
            reason: "the intranet item is missing",
        })?;
        assert_eq!(bob.username.as_deref(), Some("bob"));
        assert_eq!(
            bob.secrets.get("password").map(|s| s.expose()),
            Some("long-enough-pass")
        );
        assert!(bob.fields.values().any(|v| v == "Staff area"));
        assert!(bob.fields.contains_key("source_http_realm"));
        let ada = titled(&batch, "https://example.com").ok_or(Error::Invalid {
            what: "test item",
            reason: "the example item is missing",
        })?;
        assert!(!ada.fields.contains_key("source_form_action_origin"));
        Ok(())
    }

    #[test]
    fn a_missing_password_column_is_refused_by_name() -> Result<()> {
        let text = "url,username\nhttps://example.com,ada\n";
        let refused = import(text.as_bytes(), &limits());
        assert!(matches!(refused, Err(Error::Format { .. })));
        Ok(())
    }

    #[test]
    fn a_ragged_row_is_rejected_and_the_totals_still_reconcile() -> Result<()> {
        let text =
            "url,username,password\nhttps://example.com,ada,pw-one-two-3\nhttps://x.example,bob\n";
        let batch = import(text.as_bytes(), &limits())?;
        assert_eq!(batch.items.len(), 1);
        assert_eq!(batch.report.rejected.len(), 1);
        assert!(batch.report.totals_reconcile);
        Ok(())
    }

    #[test]
    fn an_input_over_the_byte_limit_is_refused() -> Result<()> {
        let small = Limits {
            max_bytes: 32,
            ..Limits::default()
        };
        let refused = import(GOOD.as_bytes(), &small);
        assert!(matches!(refused, Err(Error::TooLarge { .. })));
        Ok(())
    }
}
