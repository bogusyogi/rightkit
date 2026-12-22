//! Group 1, reads: thread lists, label catalog, unread counts, local search.
//! `get_thread` is not here: it fetches missing bodies from Gmail and writes
//! them back, so it belongs with the mutation group.

use serde::Deserialize;
use serde_json::Value;
use std::time::Instant;

use super::{finish, parse, EngineCtx, EngineError, Handler};
use crate::db;
use crate::runtime::timing::record;

pub(crate) const LIST_THREADS: &str = "mail.list_threads";
pub(crate) const COUNT_THREADS: &str = "mail.count_threads";
pub(crate) const LIST_LABELS: &str = "mail.list_labels";
pub(crate) const UNREAD_COUNTS: &str = "mail.unread_counts";
pub(crate) const SEARCH_THREADS: &str = "mail.search_threads";

// Timing labels match the repository layer's, so existing timing greps hold.
const OP_LIST_THREADS: &str = "list_threads";
const OP_COUNT_THREADS: &str = "count_threads";
const OP_LIST_LABEL_CATALOG: &str = "list_label_catalog";
const OP_UNREAD_COUNTS: &str = "unread_counts";
const OP_SEARCH_THREADS: &str = "search_threads";

pub(super) fn methods() -> Vec<(&'static str, Handler)> {
    vec![
        (LIST_THREADS, list_threads as Handler),
        (COUNT_THREADS, count_threads as Handler),
        (LIST_LABELS, list_labels as Handler),
        (UNREAD_COUNTS, unread_counts as Handler),
        (SEARCH_THREADS, search_threads as Handler),
    ]
}

#[derive(Deserialize)]
struct ListThreads {
    account_id: Option<String>,
    label: String,
    category: Option<String>,
    #[serde(default)]
    unread_only: bool,
    /// "oldest" or, by default, newest first.
    #[serde(default)]
    sort: Option<String>,
    #[serde(default)]
    before: Option<db::SearchCursor>,
    #[serde(default)]
    limit: Option<usize>,
}

fn list_threads(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: ListThreads = parse(LIST_THREADS, params)?;
    let started = Instant::now();
    let rows = ctx.read(OP_LIST_THREADS, |c| {
        db::list_threads_page(
            c,
            p.account_id.as_deref(),
            &p.label,
            p.category.as_deref(),
            &db::ListPage {
                unread_only: p.unread_only,
                oldest_first: p.sort.as_deref() == Some("oldest"),
                after: p.before.as_ref(),
                limit: p.limit,
            },
        )
    });
    record(OP_LIST_THREADS, started);
    finish(rows)
}

fn count_threads(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: ListThreads = parse(COUNT_THREADS, params)?;
    let started = Instant::now();
    let count = ctx.read(OP_COUNT_THREADS, |c| {
        db::count_threads(
            c,
            p.account_id.as_deref(),
            &p.label,
            p.category.as_deref(),
            p.unread_only,
        )
    });
    record(OP_COUNT_THREADS, started);
    finish(count)
}

#[derive(Deserialize)]
struct ListLabels {
    account_id: String,
}

fn list_labels(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: ListLabels = parse(LIST_LABELS, params)?;
    let started = Instant::now();
    let rows = ctx.read(OP_LIST_LABEL_CATALOG, |c| {
        db::list_label_catalog(c, &p.account_id)
    });
    record(OP_LIST_LABEL_CATALOG, started);
    finish(rows)
}

fn unread_counts(ctx: &EngineCtx, _params: Value) -> Result<Value, EngineError> {
    let started = Instant::now();
    let counts = ctx.read(OP_UNREAD_COUNTS, db::unread_counts);
    record(OP_UNREAD_COUNTS, started);
    finish(counts)
}

#[derive(Deserialize)]
struct SearchThreads {
    query: String,
    account_id: Option<String>,
    label: Option<String>,
    category: Option<String>,
    before: Option<db::SearchCursor>,
    /// Present: relevance order, skipping this many threads.
    offset: Option<usize>,
}

fn search_threads(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: SearchThreads = parse(SEARCH_THREADS, params)?;
    let started = Instant::now();
    let rows = ctx.read(OP_SEARCH_THREADS, |c| {
        db::search_threads_sorted(
            c,
            &p.query,
            p.account_id.as_deref(),
            p.label.as_deref(),
            p.category.as_deref(),
            db::SearchPage {
                before: p.before.as_ref(),
                ranked_offset: p.offset,
                limit: db::SEARCH_PAGE_SIZE,
            },
        )
    });
    record(OP_SEARCH_THREADS, started);
    finish(rows)
}
