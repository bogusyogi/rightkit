use rightkit_transcript_library::delivery::{
    DeliveryMethod, DeliveryOutcome, DeliveryRecord, DeliverySource, TargetSnapshot,
};
use rightkit_transcript_library::export::{format_history, ExportLabels, HistoryExportFormat};

fn record(transcript: &str) -> DeliveryRecord {
    let target = TargetSnapshot {
        process_id: Some(1),
        process_name: Some("editor".to_string()),
        window_title: Some("Notes".to_string()),
        window_handle: Some(1),
        focused_control_handle: None,
        foreground_target: None,
        focused_text_input: None,
        is_elevated: Some(false),
        stop_continuity: None,
        exe_path: None,
    };
    let mut record = DeliveryRecord::new("history-1", transcript, DeliveryOutcome::Pasted, target);
    record.delivered_at_ms = 1_735_689_600_000;
    record.recording_ms = Some(1_250);
    record.raw_transcript = Some("raw \"words\"".to_string());
    record
}

fn export(records: &[DeliveryRecord], format: HistoryExportFormat) -> String {
    format_history(records, format, &ExportLabels::default()).unwrap()
}

#[test]
fn accepts_all_portable_extensions_case_insensitively() {
    for extension in ["json", "md", "txt", "csv", "CSV"] {
        assert!(
            HistoryExportFormat::from_path(std::path::Path::new(&format!("history.{extension}")))
                .is_ok()
        );
    }
    assert!(HistoryExportFormat::from_path(std::path::Path::new("history.srt")).is_err());
}

#[test]
fn preserves_json_shape() {
    let output = export(&[record("hello")], HistoryExportFormat::Json);
    assert!(output.contains("\"delivery_id\": \"history-1\""));
    assert!(output.contains("\"transcript\": \"hello\""));
}

#[test]
fn markdown_and_plain_text_keep_multiline_transcript() {
    let records = [record("first line\nsecond line")];
    let markdown = export(&records, HistoryExportFormat::Markdown);
    assert!(markdown.contains("> first line\n> second line"));
    let plain = export(&records, HistoryExportFormat::PlainText);
    assert!(plain.contains("Transcript:\nfirst line\nsecond line\n"));
}

#[test]
fn csv_quotes_commas_quotes_and_newlines() {
    let output = export(
        &[record("hello, \"world\"\nnext")],
        HistoryExportFormat::Csv,
    );
    assert!(output.contains("\"hello, \"\"world\"\"\nnext\""));
    assert!(output.starts_with("delivery_id,delivered_at,delivered_at_ms,"));
}

#[test]
fn source_and_method_are_exported() {
    let mut item = record("hello");
    item.source = Some(DeliverySource::CloudSync {
        device: "Phone".to_string(),
    });
    assert_eq!(item.method, DeliveryMethod::ClipboardThenPaste);
    let csv = export(&[item], HistoryExportFormat::Csv);
    assert!(csv.contains("Cloud sync: Phone"));
    assert!(csv.contains("ClipboardThenPaste"));
}
