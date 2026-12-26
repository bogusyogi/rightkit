use super::*;
use std::sync::Mutex;

#[derive(Default)]
struct Fake {
    dir: Option<PathBuf>,
    copied: Mutex<Vec<String>>,
}

impl Host for Fake {
    fn state_dir(&self) -> Option<PathBuf> {
        self.dir.clone()
    }
    fn state_read(&self, _bytes: u64) {}
    fn command_written(&self) {}
    fn shelf_enabled(&self) -> bool {
        false
    }
    fn shelve(&self, _files: &[String], _peer: &str) -> Vec<(String, String)> {
        Vec::new()
    }
    fn shelve_text(&self, _message: &str, _peer: &str) {}
    fn chat_light(&self) -> bool {
        true
    }
    fn mailbox_set(&self) -> bool {
        false
    }
    fn default_device(&self) -> String {
        String::new()
    }
    fn write_text(&self, text: &str) -> bool {
        if let Ok(mut copied) = self.copied.lock() {
            copied.push(text.into());
        }
        true
    }
    fn write_files(&self, _paths: &[PathBuf]) -> bool {
        false
    }
    fn double_click(&self) -> Duration {
        Duration::from_millis(500)
    }
    fn info(&self, _event: &str, _fields: &[(&str, &str)]) {}
}

fn fetched(json: &str) -> Option<files::Fetched> {
    Some(files::Fetched {
        stamp: None,
        state: super::super::state::parse(json.as_bytes(), 4096),
        bytes: json.len() as u64,
    })
}

#[test]
fn a_request_is_shown_until_the_service_withdraws_it() {
    let mut model = Model::new(Fake::default());
    model.apply(fetched(
        r#"{"chat":{"enabled":false},"incoming":[{"id":"1","from":"A","verified":true}]}"#,
    ));
    assert_eq!(model.card(), &Card::Incoming("1".into()));
    model.apply(fetched(r#"{"chat":{"enabled":false}}"#));
    assert_eq!(model.card(), &Card::None);
}

#[test]
fn transfers_finished_before_the_first_read_are_not_announced() {
    let mut model = Model::new(Fake::default());
    let done = r#"{"chat":{"enabled":false},"transfers":[
        {"id":"1","direction":"send","state":"done","retryable":false}]}"#;
    model.apply(fetched(done));
    assert_eq!(model.card(), &Card::None);
}

#[test]
fn a_failed_send_that_can_be_retried_offers_it() {
    let mut model = Model::new(Fake::default());
    model.apply(fetched(r#"{"chat":{"enabled":false}}"#));
    model.apply(fetched(
        r#"{"chat":{"enabled":false},"transfers":[
            {"id":"1","direction":"send","state":"failed","retryable":true}]}"#,
    ));
    assert!(matches!(
        model.prompt(),
        Some(Prompt::Note {
            note: Note::Failed { sending: true, .. },
            retry: true
        })
    ));
}

#[test]
fn a_received_clipboard_text_is_copied_and_counts_as_a_toast() {
    let mut model = Model::new(Fake::default());
    model.apply(fetched(r#"{"chat":{"enabled":false}}"#));
    model.apply(fetched(
        r#"{"chat":{"enabled":false},"transfers":[{"id":"1","direction":"receive",
            "state":"done","retryable":false,"clipboard":true,"message":"one\ntwo"}]}"#,
    ));
    assert!(model.is_toast());
    assert!(matches!(
        model.prompt(),
        Some(Prompt::Note { note: Note::ClipboardReceived { line, .. }, .. }) if line == "one"
    ));
}

fn running_with_one_other_device() -> Option<files::Fetched> {
    fetched(&format!(
        r#"{{"running":true,"updatedAt":{},"chat":{{"enabled":false}},
            "devices":[{{"fingerprint":"other","alias":"Other"}}]}}"#,
        wall_ms()
    ))
}

#[test]
fn a_paste_to_a_device_that_left_asks_instead_of_using_another() {
    let mut model = Model::new(Fake::default());
    model.apply(running_with_one_other_device());
    model.paste(Some("gone"), Paste::Text("secret".into()));
    assert!(matches!(model.prompt(), Some(Prompt::Choose(_))));
}

#[test]
fn a_held_paste_keeps_the_device_that_was_named() {
    let mut model = Model::new(Fake::default());
    model.paste(Some("gone"), Paste::Text("secret".into()));
    model.apply(running_with_one_other_device());
    assert!(matches!(model.prompt(), Some(Prompt::Choose(_))));
}

#[test]
fn only_a_single_http_token_is_a_link() {
    assert_eq!(
        link_in(" https://a.example/x "),
        Some("https://a.example/x".into())
    );
    assert_eq!(link_in("https://a.example/x y"), None);
    assert_eq!(link_in("file://c/x"), None);
}

#[test]
fn closing_a_card_that_can_decline_declines() {
    let asked = [("Yes".to_string(), 'y'), ("No".to_string(), 'n')];
    let (pills, closes) = close_policy(&asked, 'n', 'c');
    assert_eq!((pills.len(), closes), (2, 'n'));
    let told = [("Show".to_string(), 's'), ("Close".to_string(), 'c')];
    let (pills, closes) = close_policy(&told, 'n', 'c');
    assert_eq!((pills.len(), closes), (1, 'c'));
}

#[test]
fn a_held_chat_message_is_not_complete() {
    let face = Ring::Chat { held: true }.face();
    assert!(face.held && !face.complete && face.active);
    assert_eq!(Ring::Idle { problem: true }.face().fraction, None);
}
