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

fn sending_to_the_other_device(name: &str) -> (Model<Fake>, PathBuf, String) {
    let dir = std::env::temp_dir().join(format!("rk-send-card-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a folder");
    let mut model = Model::new(Fake {
        dir: Some(dir.clone()),
        ..Fake::default()
    });
    model.apply(fetched(&format!(
        r#"{{"running":true,"updatedAt":{},"chat":{{"enabled":false}},
            "devices":[{{"fingerprint":"other","alias":"Other","state":"allow"}}]}}"#,
        wall_ms()
    )));
    model.send_via(Vec::new(), Some("hello".into()), false, None, None);
    let request = model.send_request.clone().expect("a request");
    (model, dir, request)
}

fn shown_transfer(model: &Model<Fake>) -> Option<&str> {
    match model.prompt() {
        Some(Prompt::Sending { transfer, .. }) => transfer.as_ref().map(|t| t.id.as_str()),
        _ => None,
    }
}

#[test]
fn a_send_card_shows_its_own_request_and_not_the_newest_send() {
    let (mut model, dir, request) = sending_to_the_other_device("own");
    let state = |requests: &str, rows: &str| {
        fetched(&format!(
            r#"{{"running":true,"updatedAt":{},"chat":{{"enabled":false}},
                "sendRequests":{{{requests}}},"transfers":[{rows}]}}"#,
            wall_ms()
        ))
    };
    let row = |id: &str| {
        format!(r#"{{"id":"{id}","direction":"send","state":"sending","retryable":false}}"#)
    };
    model.apply(state(r#""theirs":"2""#, &row("2")));
    assert_eq!(shown_transfer(&model), None);
    let mine = format!(r#""{request}":"1","theirs":"2""#);
    model.apply(state(&mine, &format!("{},{}", row("1"), row("2"))));
    assert_eq!(shown_transfer(&model), Some("1"));
    let moved = format!(r#""{request}":"3","theirs":"2""#);
    model.apply(state(&moved, &format!("{},{}", row("3"), row("2"))));
    assert_eq!(shown_transfer(&model), Some("3"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_retried_send_follows_only_its_own_new_request() {
    let (mut model, dir, request) = sending_to_the_other_device("retry");
    let state = |requests: &str, rows: &str| {
        fetched(&format!(
            r#"{{"running":true,"updatedAt":{},"chat":{{"enabled":false}},
                "sendRequests":{{{requests}}},"transfers":[{rows}]}}"#,
            wall_ms()
        ))
    };
    let failed = r#"{"id":"1","direction":"send","state":"failed","retryable":true}"#;
    let row = |id: &str| {
        format!(r#"{{"id":"{id}","direction":"send","state":"sending","retryable":false}}"#)
    };
    let first = format!(r#""{request}":"1""#);
    model.apply(state(&first, failed));
    model.perform(Command::Retry);
    let again = model.send_request.clone().expect("a request");
    assert_ne!(again, request);
    model.apply(state(&first, &format!("{failed},{}", row("2"))));
    assert_eq!(shown_transfer(&model), None);
    let named = format!(r#"{first},"{again}":"3""#);
    model.apply(state(
        &named,
        &format!("{failed},{},{}", row("3"), row("2")),
    ));
    assert_eq!(shown_transfer(&model), Some("3"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_service_that_names_no_requests_is_followed_by_the_next_send() {
    let (mut model, dir, _) = sending_to_the_other_device("older");
    model.apply(fetched(&format!(
        r#"{{"running":true,"updatedAt":{},"chat":{{"enabled":false}},"transfers":[
            {{"id":"1","direction":"send","state":"sending","retryable":false}}]}}"#,
        wall_ms()
    )));
    assert_eq!(shown_transfer(&model), Some("1"));
    let _ = std::fs::remove_dir_all(dir);
}
