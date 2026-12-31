use super::*;
use rightkit_db::rusqlite::{params_from_iter, types::Value};

const OTHER_CATEGORIES: &str =
    "'CATEGORY_PROMOTIONS', 'CATEGORY_SOCIAL', 'CATEGORY_UPDATES', 'CATEGORY_FORUMS'";

/// Rows a list page holds when the caller names no limit, and the most it may ask for.
const DEFAULT_PAGE: usize = 200;
const MAX_PAGE: usize = 500;

/// Which page of a thread list to read. The default is the newest `DEFAULT_PAGE` rows.
#[derive(Default)]
pub struct ListPage<'a> {
    pub unread_only: bool,
    pub oldest_first: bool,
    /// The last row already shown; the page starts after it in the chosen order.
    pub after: Option<&'a crate::db::SearchCursor>,
    pub limit: Option<usize>,
}

/// Threads in a scope (unwrapped of category). `account` None = all accounts.
pub fn list_threads(
    conn: &Connection,
    account: Option<&str>,
    label: &str,
) -> Result<Vec<ThreadRow>, String> {
    list_threads_cat(conn, account, label, None)
}

/// Threads in a scope, optionally narrowed to an inbox category tab: the newest page.
pub fn list_threads_cat(
    conn: &Connection,
    account: Option<&str>,
    label: &str,
    category: Option<&str>,
) -> Result<Vec<ThreadRow>, String> {
    list_threads_page(conn, account, label, category, &ListPage::default())
}

/// The rows of one list scope: the FROM and WHERE clauses over `threads t`, with their
/// values in placeholder order.
///
/// `label` = ALL_MAIL → every thread not in Trash/Spam (the archive view); SNOOZED →
/// threads with an unexpired snooze; otherwise threads carrying that Gmail label. When
/// `label` == INBOX and `category` is set, also filter by the tab: "PRIMARY" = INBOX
/// minus the other categories; "CATEGORY_*" = INBOX threads in that category.
///
/// `walk` is a page's sort order (`Some(true)` = oldest first), None for a count; it
/// picks the plan. All Mail, and a newest-first Inbox, walk `threads` along a date index
/// and reach the limit early. A rare label (DRAFT, a custom Label_*) driven that way
/// walks the ENTIRE table (the 9-11s freezes logged before), so other labels drive from
/// thread_labels (`CROSS JOIN` pins that order), and so do every label count and the
/// oldest-first Inbox, whose date walk would first cross all the older archived mail.
fn scope_sql(
    account: Option<&str>,
    label: &str,
    category: Option<&str>,
    unread_only: bool,
    walk: Option<bool>,
) -> (&'static str, String, Vec<Value>) {
    let now = now_ms();
    let mut wheres: Vec<String> = Vec::new();
    let mut args: Vec<Value> = Vec::new();
    let by_label =
        !matches!(label, "SNOOZED" | ALL_MAIL) && !(walk == Some(false) && label == "INBOX");
    let from = if label == "SNOOZED" {
        // The MailRight-managed Snoozed view (Gmail has no Snooze API; local-only).
        wheres.push(format!("s.until_ms > {now}"));
        "threads t JOIN snoozes s ON s.account_id = t.account_id AND s.thread_id = t.id"
    } else if by_label {
        wheres.push("tl.label = ?".to_string());
        args.push(Value::Text(label.to_string()));
        "thread_labels tl CROSS JOIN threads t
           ON t.account_id = tl.account_id AND t.id = tl.thread_id"
    } else if walk.is_none() || unread_only {
        "threads t"
    } else if account.is_some() {
        // Left to itself, the (time, account, id) order makes SQLite scan and sort
        // the whole table; along the date index only rows sharing a time are sorted.
        "threads t INDEXED BY idx_threads_by_account"
    } else {
        "threads t INDEXED BY idx_threads_unified"
    };
    if let Some(account) = account {
        let column = if by_label {
            "tl.account_id"
        } else {
            "t.account_id"
        };
        wheres.push(format!("{column} = ?"));
        args.push(Value::Text(account.to_string()));
    }
    if label == ALL_MAIL {
        wheres.push(
            "NOT EXISTS(SELECT 1 FROM thread_labels tl1
               WHERE tl1.account_id = t.account_id AND tl1.thread_id = t.id
                 AND tl1.label IN ('TRASH', 'SPAM'))"
                .to_string(),
        );
    } else if label == "INBOX" && !by_label {
        wheres.push(
            "EXISTS(SELECT 1 FROM thread_labels tl1
               WHERE tl1.account_id = t.account_id AND tl1.thread_id = t.id
                 AND tl1.label = 'INBOX')"
                .to_string(),
        );
    }
    match (label, category) {
        ("INBOX", Some("PRIMARY")) => wheres.push(format!(
            "NOT EXISTS(SELECT 1 FROM thread_labels tl2
               WHERE tl2.account_id = t.account_id AND tl2.thread_id = t.id
                 AND tl2.label IN ({OTHER_CATEGORIES}))"
        )),
        ("INBOX", Some(cat)) => {
            wheres.push(
                "EXISTS(SELECT 1 FROM thread_labels tl2
                   WHERE tl2.account_id = t.account_id AND tl2.thread_id = t.id
                     AND tl2.label = ?)"
                    .to_string(),
            );
            args.push(Value::Text(cat.to_string()));
        }
        _ => {}
    }
    // Threads with an unexpired snooze are hidden from every other view.
    if label != "SNOOZED" {
        wheres.push(format!(
            "NOT EXISTS(SELECT 1 FROM snoozes s WHERE s.account_id = t.account_id
               AND s.thread_id = t.id AND s.until_ms > {now})"
        ));
    }
    if unread_only {
        wheres.push("t.unread = 1".to_string());
    }
    let filter = if wheres.is_empty() {
        "1".to_string()
    } else {
        wheres.join(" AND ")
    };
    (from, filter, args)
}

/// One page of a scope in `(last_message_at, account_id, thread_id)` order; `account`
/// None = all accounts. The keyset never skips or repeats rows that share a time.
///
/// The query declares two pre-aggregated CTEs (`msg_agg`, `lbl_agg`) once and joins
/// them into the limited base, not per-row correlated subqueries.
pub fn list_threads_page(
    conn: &Connection,
    account: Option<&str>,
    label: &str,
    category: Option<&str>,
    page: &ListPage<'_>,
) -> Result<Vec<ThreadRow>, String> {
    let (from, mut filter, mut args) = scope_sql(
        account,
        label,
        category,
        page.unread_only,
        Some(page.oldest_first),
    );
    let (dir, past, from_here) = if page.oldest_first {
        ("ASC", ">", ">=")
    } else {
        ("DESC", "<", "<=")
    };
    if let Some(after) = page.after {
        // The first bound lets the date index seek to the cursor.
        filter = format!(
            "{filter} AND t.last_message_at {from_here} ? AND (t.last_message_at {past} ?
               OR (t.account_id, t.id) > (?, ?))"
        );
        args.push(Value::Integer(after.last_message_at));
        args.push(Value::Integer(after.last_message_at));
        args.push(Value::Text(after.account_id.clone()));
        args.push(Value::Text(after.thread_id.clone()));
    }
    let limit = page.limit.unwrap_or(DEFAULT_PAGE).clamp(1, MAX_PAGE);
    let order = format!("t.last_message_at {dir}, t.account_id, t.id");
    let sql = format!(
        "WITH base AS (
           SELECT t.* FROM {from} WHERE {filter} ORDER BY {order} LIMIT {limit}
         ), {MSG_AGG_CTE}, {LBL_AGG_CTE}
         SELECT {THREAD_COLS}
         FROM base t
         JOIN accounts a ON a.id = t.account_id
         {THREAD_JOINS}
         ORDER BY {order}"
    );
    crate::db::query_map_collect(conn, &sql, params_from_iter(args), "threads", row_to_thread)
}

/// How many local threads a scope holds: the total of the list `list_threads_page` pages.
pub fn count_threads(
    conn: &Connection,
    account: Option<&str>,
    label: &str,
    category: Option<&str>,
    unread_only: bool,
) -> Result<i64, String> {
    let (from, filter, args) = scope_sql(account, label, category, unread_only, None);
    let rows = crate::db::query_map_collect(
        conn,
        &format!("SELECT COUNT(*) FROM {from} WHERE {filter}"),
        params_from_iter(args),
        "thread-count",
        |r| r.get::<_, i64>(0),
    )?;
    Ok(rows.first().copied().unwrap_or(0))
}

#[derive(serde::Serialize)]
pub struct AccountCount {
    pub account_id: String,
    pub count: i64,
}

#[derive(serde::Serialize)]
pub struct UnreadCounts {
    pub total: i64,
    /// The part of `total` that the Primary tab shows: new mail outside the other categories.
    pub primary: i64,
    pub per_account: Vec<AccountCount>,
}

/// Unread INBOX thread counts, total + per account, for sidebar badges.
pub fn unread_counts(conn: &Connection) -> Result<UnreadCounts, String> {
    let rows = crate::db::query_map_collect(
        conn,
        &format!(
            "SELECT t.account_id, COUNT(*), SUM(NOT EXISTS(
             SELECT 1 FROM thread_labels tl2
             WHERE tl2.account_id = t.account_id AND tl2.thread_id = t.id
               AND tl2.label IN ({OTHER_CATEGORIES})
           ))
         FROM threads t
         WHERE t.unread = 1
           AND EXISTS(
             SELECT 1 FROM thread_labels tl
             WHERE tl.account_id = t.account_id AND tl.thread_id = t.id
               AND tl.label = 'INBOX'
           )
           AND NOT EXISTS(
             SELECT 1 FROM snoozes s
             WHERE s.account_id = t.account_id AND s.thread_id = t.id AND s.until_ms > ?1
           )
         GROUP BY t.account_id"
        ),
        [now_ms()],
        "unread",
        |r| {
            let account = AccountCount {
                account_id: r.get(0)?,
                count: r.get(1)?,
            };
            Ok((account, r.get::<_, i64>(2)?))
        },
    )?;
    let primary = rows.iter().map(|(_, primary)| primary).sum();
    let per_account: Vec<_> = rows.into_iter().map(|(account, _)| account).collect();
    let total = per_account.iter().map(|ac| ac.count).sum();
    Ok(UnreadCounts {
        total,
        primary,
        per_account,
    })
}
