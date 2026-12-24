//! `link.import_visits`: a platform visit report, handed in as CSV text, into the visits of tracked links.
//! Nothing is fetched. The whole report is checked before the first write, and every visit is written in one
//! transaction.
//!
//! A visit id is derived from the scope, the link, the instant, the row number and the visit number within
//! the row, so importing the same report again stores nothing new. The row number is part of the id: a row
//! added above existing rows renumbers them, and the renumbered rows are stored again. Changing that would
//! change the ids of visits already stored, so it is kept.

use rightkit_social_publish::calendar_time as time;
use rightkit_social_publish::util::{
    bad, in_txn, non_empty, parse_input, require_channel, to_value,
};
use serde_json::Value;

use super::{derived_id, slug, LinksStore};
use crate::metric_import::parse_csv;
use crate::protocol::{LinkImportVisitsInput, LinkImportVisitsOutput, LinkVisit};
use crate::Fail;

/// The largest report text and the most visits one import accepts. The row limit (10,000) is the CSV
/// parser's.
const IMPORT_MAX_BYTES: usize = 1024 * 1024;
const IMPORT_MAX_VISITS: u64 = 10_000;

/// One checked report row. Its number is its position among the data rows, from 1.
struct ReportRow {
    link_id: String,
    visited_at: String,
    count: u64,
    note: String,
}

/// The id of visit `visit` (from 1) of report row `row` (from 1): `vis_` plus 32 hex digits. `visited_at`
/// is the stored form of the instant. Stored ids depend on every part and on their order.
fn visit_id_of(
    venture: &str,
    channel: &str,
    account: &str,
    link_id: &str,
    visited_at: &str,
    row: usize,
    visit: u64,
) -> String {
    derived_id(
        "vis_",
        &[
            venture,
            channel,
            account,
            link_id,
            visited_at,
            &row.to_string(),
            &visit.to_string(),
        ],
    )
}

/// Reads the report. Each non-blank line is one row: a quoted field may hold a comma but never a line break,
/// because a row's number goes into its visit ids.
fn parse_report(text: &str, default_link: Option<&str>) -> Result<Vec<ReportRow>, Fail> {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        return Err(bad("report_csv has no header row"));
    }
    // Spreadsheets end every line with a comma when an empty column trails: that column is not a column.
    let trailing = lines[0].ends_with(',');
    let lines: Vec<&str> = lines
        .into_iter()
        .map(|l| {
            if trailing {
                l.strip_suffix(',').unwrap_or(l)
            } else {
                l
            }
        })
        .collect();
    let csv =
        parse_csv(&lines.join("\n")).map_err(|(code, why)| (code, format!("report_csv: {why}")))?;
    if csv.records.len() + 1 != lines.len() {
        return Err(bad(
            "report_csv: every non-blank line must be one row; a quoted field may not span lines",
        ));
    }

    let columns: Vec<String> = csv.header.iter().map(|c| c.to_ascii_lowercase()).collect();
    let column_of = |name: &str| columns.iter().position(|c| c == name);
    let at_col =
        column_of("visited_at").ok_or_else(|| bad("report_csv header needs visited_at"))?;
    let count_col = column_of("count").ok_or_else(|| bad("report_csv header needs count"))?;
    let link_col = column_of("link_id");
    let note_col = column_of("note");
    if link_col.is_none() && default_link.is_none() {
        return Err(bad(
            "report_csv has no link_id column, so the input needs link_id",
        ));
    }

    let mut rows = Vec::new();
    let mut total: u64 = 0;
    for (index, record) in csv.records.iter().enumerate() {
        let number = index + 1;
        let cells: Vec<&str> = record.iter().map(|c| c.trim()).collect();
        let visited_at = time::format_instant(time::parse_instant(cells[at_col], "visited_at")?);
        let count: u64 = cells[count_col]
            .parse()
            .map_err(|_| bad(format!("report row {number} count must be a whole number")))?;
        if count == 0 {
            return Err(bad(format!("report row {number} count must be at least 1")));
        }
        total = total.saturating_add(count);
        if total > IMPORT_MAX_VISITS {
            return Err(bad(format!(
                "report_csv adds more than {IMPORT_MAX_VISITS} visits"
            )));
        }
        let link_id = match link_col.map(|c| cells[c]).filter(|v| !v.is_empty()) {
            Some(id) => id.to_string(),
            None => default_link
                .map(str::to_string)
                .ok_or_else(|| bad(format!("report row {number} has no link_id")))?,
        };
        let note = match note_col.map(|c| cells[c]).filter(|v| !v.is_empty()) {
            Some(text) => format!("import; {text}"),
            None => "import".to_string(),
        };
        rows.push(ReportRow {
            link_id,
            visited_at,
            count,
            note,
        });
    }
    Ok(rows)
}

/// `link.import_visits`: reads a visit report whose header names `visited_at`, `count` and optionally
/// `link_id` and `note`. A row is attributed to its own `link_id`, or to the input `link_id`, and writes
/// `count` visits at `visited_at` with the note `import` (plus `; <note>` when the row has one). An unknown
/// link, or a link whose UTM values differ from the input, refuses the whole import before any write.
pub(super) fn import_visits(store: &dyn LinksStore, input: Value) -> Result<Value, Fail> {
    let req: LinkImportVisitsInput = parse_input(input, "link.import_visits")?;
    if req.report_csv.len() > IMPORT_MAX_BYTES {
        return Err(bad(format!(
            "report_csv is {} bytes; the limit is {IMPORT_MAX_BYTES}",
            req.report_csv.len()
        )));
    }
    if let Some(utm) = req.utm_campaign.as_deref() {
        slug(utm, "utm_campaign")?;
    }
    if let Some(utm) = req.utm_source.as_deref() {
        slug(utm, "utm_source")?;
    }
    let default_link = match req.link_id.as_deref() {
        Some(id) => {
            non_empty(id, "link_id")?;
            Some(id.trim())
        }
        None => None,
    };
    time::now_secs(req.now.as_deref())?;
    let rows = parse_report(&req.report_csv, default_link)?;

    in_txn(store, || {
        require_channel(store, &req.scope)?;
        let mut checked: Vec<&str> = Vec::new();
        for row in &rows {
            let link_id = row.link_id.as_str();
            if checked.contains(&link_id) {
                continue;
            }
            let link = store.load_link(&req.scope, link_id)?.ok_or_else(|| {
                (
                    "not_found",
                    format!("no tracked link {link_id} for this scope"),
                )
            })?;
            if let Some(utm) = req.utm_campaign.as_deref() {
                if link.utm_campaign != utm {
                    return Err(bad(format!(
                        "link {link_id} has utm_campaign {}, not {utm}",
                        link.utm_campaign
                    )));
                }
            }
            if let Some(utm) = req.utm_source.as_deref() {
                if link.utm_source != utm {
                    return Err(bad(format!(
                        "link {link_id} has utm_source {}, not {utm}",
                        link.utm_source
                    )));
                }
            }
            checked.push(link_id);
        }

        let mut imported: u64 = 0;
        for (index, row) in rows.iter().enumerate() {
            for visit in 1..=row.count {
                let visit_id = visit_id_of(
                    &req.scope.venture,
                    &req.scope.channel,
                    &req.scope.account,
                    &row.link_id,
                    &row.visited_at,
                    index + 1,
                    visit,
                );
                if store.load_visit(&req.scope, &visit_id)?.is_some() {
                    continue;
                }
                store.insert_visit(&LinkVisit {
                    scope: req.scope.clone(),
                    visit_id,
                    link_id: row.link_id.clone(),
                    visited_at: row.visited_at.clone(),
                    source_note: row.note.clone(),
                })?;
                imported += 1;
            }
        }
        to_value(&LinkImportVisitsOutput {
            imported,
            rows: rows.len() as u64,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Literals computed outside this crate from the rule PostRight stored ids with: `vis_` plus the first
    /// 32 hex digits of SHA-256 over the seven parts joined with `0x1f`.
    #[test]
    fn visit_ids_are_the_stored_ones() {
        let id = |row, visit| {
            visit_id_of(
                "v",
                "c",
                "a",
                "lnk_0123456789abcdef0123456789abcdef",
                "2026-01-02T03:04:05Z",
                row,
                visit,
            )
        };
        assert_eq!(id(1, 1), "vis_8a9737309f138fba93778b3580165240");
        assert_eq!(id(12, 3), "vis_86d49bdf5009600a020e04cd63d55b2c");
    }

    #[test]
    fn rows_are_numbered_by_non_blank_lines() {
        let rows = parse_report(
            "\r\n Visited_At , link_id,count,note\r\n\r\n2026-01-02T03:04:05Z, l1 ,2, a \r\n   \r\n2026-01-03T00:00:00Z,,1,\"b, c\"\r\n",
            Some("d"),
        )
        .unwrap();
        let got: Vec<_> = rows
            .iter()
            .map(|r| {
                (
                    r.link_id.as_str(),
                    r.visited_at.as_str(),
                    r.count,
                    r.note.as_str(),
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("l1", "2026-01-02T03:04:05Z", 2, "import; a"),
                ("d", "2026-01-03T00:00:00Z", 1, "import; b, c"),
            ]
        );
    }

    #[test]
    fn a_quoted_field_cannot_join_two_rows() {
        let report = "visited_at,count,note\n2026-01-02T03:04:05Z,1,\"open\n2026-01-03T00:00:00Z,1,close\"\n";
        assert_eq!(
            parse_report(report, Some("d")).err().unwrap().0,
            "bad_input"
        );
    }
}

#[cfg(test)]
mod trailing_comma {
    use super::parse_report;

    #[test]
    fn a_trailing_empty_column_is_read_as_before() {
        let report = "visited_at,count,\n2026-12-24T10:00:00Z,1,\n";
        assert_eq!(parse_report(report, Some("link")).map(|r| r.len()), Ok(1));
    }
}
