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

#[cfg(test)]
mod tests {
    use crate::{HistoryPage, HistoryRow, Kind, TranscriptDetail};

    fn library_row(kind: &str) -> rightkit_library::HistoryRow {
        rightkit_library::HistoryRow {
            id: "row-1".into(),
            url: "https://example.test/a".into(),
            kind: kind.into(),
            title: Some("Title".into()),
            lang: Some("en".into()),
            duration_s: Some(12.5),
            created_at: "1748995200".into(),
            txt_path: Some("/t.txt".into()),
            md_path: None,
            srt_path: None,
            slide_dir: None,
            snippet: Some("snip".into()),
            media_path: Some("/m.mp4".into()),
            media_meta: Some("{}".into()),
            media_action: Some("both".into()),
        }
    }

    #[test]
    fn library_row_converts_field_for_field_and_maps_the_kind_tag() {
        let row = HistoryRow::from(library_row("youtube"));
        assert_eq!(row.kind, Kind::YouTube);
        assert_eq!(row.id, "row-1");
        assert_eq!(row.url, "https://example.test/a");
        assert_eq!(row.title.as_deref(), Some("Title"));
        assert_eq!(row.lang.as_deref(), Some("en"));
        assert_eq!(row.duration_s, Some(12.5));
        assert_eq!(row.created_at, "1748995200");
        assert_eq!(row.txt_path.as_deref(), Some("/t.txt"));
        assert_eq!(row.md_path, None);
        assert_eq!(row.snippet.as_deref(), Some("snip"));
        assert_eq!(row.media_path.as_deref(), Some("/m.mp4"));
        assert_eq!(row.media_meta.as_deref(), Some("{}"));
        assert_eq!(row.media_action.as_deref(), Some("both"));
    }

    #[test]
    fn library_row_with_a_tag_the_app_does_not_know_reads_as_unknown() {
        assert_eq!(
            HistoryRow::from(library_row("future_source")).kind,
            Kind::Unknown
        );
        assert_eq!(HistoryRow::from(library_row("")).kind, Kind::Unknown);
        assert_eq!(HistoryRow::from(library_row("YouTube")).kind, Kind::Unknown);
    }

    #[test]
    fn history_record_converts_to_a_row_and_keeps_the_row_fields() {
        let record = rightkit_library::HistoryRecord {
            id: "rec-1".into(),
            url: "https://example.test/post".into(),
            kind: "article".into(),
            title: None,
            lang: None,
            duration_s: None,
            created_at: "2026-05-29T12:00:00Z".into(),
            txt_path: None,
            md_path: Some("/a.md".into()),
            srt_path: None,
            slide_dir: None,
            tags: Some("rust,programming".into()),
            snippet: None,
            media_path: None,
            media_meta: None,
            media_action: None,
            srt_text: Some("1\n00:00:00,000 --> 00:00:01,000\nhi\n".into()),
            truncated_at_s: Some(30.0),
        };
        let row = HistoryRow::from(record);
        assert_eq!(row.id, "rec-1");
        assert_eq!(row.kind, Kind::Article);
        assert_eq!(row.md_path.as_deref(), Some("/a.md"));
        assert_eq!(row.created_at, "2026-05-29T12:00:00Z");
    }

    #[test]
    fn library_page_keeps_the_cursor_and_total_and_converts_each_row() {
        let page = rightkit_library::HistoryPage {
            rows: vec![library_row("article")],
            next_cursor: Some("next".into()),
            total: Some(42),
        };
        let converted = HistoryPage::from(page);
        assert_eq!(converted.rows.len(), 1);
        assert_eq!(converted.rows[0].kind, Kind::Article);
        assert_eq!(converted.next_cursor.as_deref(), Some("next"));
        assert_eq!(converted.total, Some(42));
    }

    #[test]
    fn library_transcript_keeps_text_variants_and_the_cap_and_maps_the_kind() {
        let detail = rightkit_library::TranscriptDetail {
            id: "t-1".into(),
            url: "https://example.test/reel".into(),
            kind: "reel".into(),
            title: None,
            text: "full text".into(),
            md_text: Some("# md".into()),
            timed_text: None,
            timed_md_text: None,
            srt: None,
            slides: vec!["s1.png".into()],
            media_path: None,
            media_meta: None,
            media_action: None,
            variants: vec![rightkit_library::TranscriptVariantInfo {
                kind: rightkit_library::TranscriptVariantKind::Srt,
                bytes: 9,
            }],
            truncated_at_s: Some(600.0),
        };
        let converted = TranscriptDetail::from(detail);
        assert_eq!(converted.kind, Kind::Reel);
        assert_eq!(converted.text, "full text");
        assert_eq!(converted.md_text.as_deref(), Some("# md"));
        assert_eq!(converted.slides, vec!["s1.png".to_string()]);
        assert_eq!(converted.variants.len(), 1);
        assert_eq!(converted.variants[0].bytes, 9);
        assert_eq!(converted.truncated_at_s, Some(600.0));
    }
}
