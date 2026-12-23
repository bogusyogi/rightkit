//! Foreign-type `From` impls. They live here because `HistoryRow`, `TranscriptDetail` and
//! `HistoryPage` are owned by this crate; Rust's coherence rules require that a `From<X>` impl
//! for `Y` lives in the crate that defines `Y` or `X`. `rightkit-library` stores and serves a
//! record's kind as the host's tag string; the wire types here carry the app's closed `Kind`,
//! and every foreign row maps through `Kind::from_tag` (a tag the app does not know reads as
//! `unknown`).

use crate::{HistoryPage, HistoryRow, Kind, TranscriptDetail};

impl From<rightkit_library::HistoryRecord> for HistoryRow {
    fn from(r: rightkit_library::HistoryRecord) -> Self {
        rightkit_library::HistoryRow::from(r).into()
    }
}

impl From<rightkit_library::HistoryRow> for HistoryRow {
    fn from(r: rightkit_library::HistoryRow) -> Self {
        HistoryRow {
            id: r.id,
            url: r.url,
            kind: Kind::from_tag(&r.kind),
            title: r.title,
            lang: r.lang,
            duration_s: r.duration_s,
            created_at: r.created_at,
            txt_path: r.txt_path,
            md_path: r.md_path,
            srt_path: r.srt_path,
            slide_dir: r.slide_dir,
            snippet: r.snippet,
            media_path: r.media_path,
            media_meta: r.media_meta,
            media_action: r.media_action,
        }
    }
}

impl From<rightkit_library::HistoryPage> for HistoryPage {
    fn from(page: rightkit_library::HistoryPage) -> Self {
        HistoryPage {
            rows: page.rows.into_iter().map(HistoryRow::from).collect(),
            next_cursor: page.next_cursor,
            total: page.total,
        }
    }
}

impl From<rightkit_library::TranscriptDetail> for TranscriptDetail {
    fn from(d: rightkit_library::TranscriptDetail) -> Self {
        TranscriptDetail {
            id: d.id,
            url: d.url,
            kind: Kind::from_tag(&d.kind),
            title: d.title,
            text: d.text,
            md_text: d.md_text,
            timed_text: d.timed_text,
            timed_md_text: d.timed_md_text,
            srt: d.srt,
            slides: d.slides,
            media_path: d.media_path,
            media_meta: d.media_meta,
            media_action: d.media_action,
            variants: d.variants,
            truncated_at_s: d.truncated_at_s,
        }
    }
}
