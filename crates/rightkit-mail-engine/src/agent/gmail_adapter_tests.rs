//! What the production Gmail adapters put on the wire, against a stand-in for Gmail on this
//! computer. The gateway's tests prove the gate hands out no send without an approval; these prove
//! that the adapters behind the gate do not send or trash by themselves.
//!
//! Each test compares every request the stand-in received, so one call too many fails it.
use super::approval::MailFailure;
use super::draft::DraftRequest;
use super::forward::ForwardRequest;
use super::mutate::ModifyRequest;
use super::{draft_gmail, forward_gmail, mutate_gmail, send_gmail, trash_gmail};
use crate::engine_api::run_blocking;
use crate::google::Google;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

const ME: &str = "/gmail/v1/users/me";
const DRAFT: &str = r#"{"id":"d1","message":{"id":"m1","payload":{"mimeType":"text/plain",
    "headers":[{"name":"To","value":"to@example.com"},{"name":"Subject","value":"Report"}],
    "body":{"size":5,"data":"aGVsbG8="}}}}"#;

pub(super) struct Gmail {
    pub(super) client: Google,
    /// `METHOD path` and the JSON body of every request, in order.
    seen: Arc<Mutex<Vec<(String, serde_json::Value)>>>,
}

impl Gmail {
    pub(super) fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                answer(stream.unwrap(), &log);
            }
        });
        Gmail {
            client: Google::for_loopback(&address).unwrap(),
            seen,
        }
    }

    pub(super) fn calls(&self) -> Vec<String> {
        let seen = self.seen.lock().unwrap();
        seen.iter().map(|(call, _)| call.replace(ME, "")).collect()
    }

    pub(super) fn bodies(&self) -> Vec<serde_json::Value> {
        let seen = self.seen.lock().unwrap();
        seen.iter().map(|(_, body)| body.clone()).collect()
    }
}

fn answer(stream: TcpStream, log: &Mutex<Vec<(String, serde_json::Value)>>) {
    let mut reader = BufReader::new(stream);
    let mut first = String::new();
    reader.read_line(&mut first).unwrap();
    let mut length = 0;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
            break;
        }
        if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let call = first.rsplit_once(' ').unwrap().0.to_string();
    let (method, path) = call.split_once(' ').unwrap();
    let path = path.split('?').next().unwrap();
    let (status, reply) = match (method, path.strip_prefix(ME).unwrap_or(path)) {
        ("POST", "/drafts") | ("GET", "/drafts/d1") => ("200 OK", DRAFT),
        ("GET", "/labels") => ("200 OK", r#"{"labels":[]}"#),
        ("POST", "/labels") => ("200 OK", r#"{"id":"L1","name":"Agent draft"}"#),
        ("GET", "/messages/m1/attachments/att-1") => ("200 OK", r#"{"data":"aGVsbG8"}"#),
        ("POST", "/messages/batchModify") => ("200 OK", "{}"),
        ("POST", "/drafts/send") => ("200 OK", r#"{"id":"sent1"}"#),
        _ => ("404 Not Found", "{}"),
    };
    log.lock().unwrap().push((
        format!("{method} {path}"),
        serde_json::from_slice(&body).unwrap_or_default(),
    ));
    let mut stream = reader.into_inner();
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
        reply.len()
    );
}

pub(super) fn own(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

fn draft() -> DraftRequest {
    DraftRequest {
        account: "me@example.com".into(),
        to: own(&["to@example.com"]),
        cc: vec![],
        bcc: vec![],
        subject: "Report".into(),
        body: "hello".into(),
        reply_thread: None,
        in_reply_to: None,
        attachment_names: vec![],
        attachments: vec![],
    }
}

#[tokio::test]
async fn a_draft_is_created_and_labelled_and_nothing_is_sent() {
    let gmail = Gmail::start();
    let made = draft_gmail::run(&gmail.client, &draft(), true).await;
    let made = made.unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!((made.draft_id.as_str(), made.labelled), ("d1", true));
    assert_eq!(
        gmail.calls(),
        [
            "POST /drafts",
            "GET /labels",
            "POST /labels",
            "POST /messages/batchModify"
        ]
    );
    // The label is all that changes on the draft's message.
    let change = &gmail.bodies()[3];
    assert_eq!(change["ids"], serde_json::json!(["m1"]));
    assert_eq!(change["addLabelIds"], serde_json::json!(["L1"]));
    assert_eq!(change["removeLabelIds"], serde_json::json!([]));
}

#[tokio::test]
async fn a_draft_without_the_label_is_one_request() {
    let gmail = Gmail::start();
    let made = draft_gmail::run(&gmail.client, &draft(), false).await;
    assert!(!made.unwrap_or_else(|e| panic!("{e:?}")).labelled);
    assert_eq!(gmail.calls(), ["POST /drafts"]);
}

#[tokio::test]
async fn a_forward_is_a_draft_read_back_and_nothing_is_sent() {
    let gmail = Gmail::start();
    let request = ForwardRequest {
        account: "me@example.com".into(),
        message_id: "m0".into(),
        to: own(&["to@example.com"]),
        cc: vec![],
        bcc: vec![],
        subject: "Report".into(),
        body: "hello".into(),
        note_chars: 0,
        attachments: vec![],
    };
    let made = forward_gmail::run(&gmail.client, &request).await;
    assert_eq!(made.unwrap_or_else(|e| panic!("{e:?}")).draft_id, "d1");
    assert_eq!(gmail.calls(), ["POST /drafts", "GET /drafts/d1"]);
}

#[tokio::test]
async fn a_label_change_asks_for_exactly_the_labels_it_was_given() {
    let gmail = Gmail::start();
    let request = ModifyRequest {
        account: "me@example.com".into(),
        message_ids: own(&["m1", "m2"]),
        add: own(&["L1"]),
        remove: own(&["INBOX"]),
        threads: 1,
    };
    assert!(mutate_gmail::run(&gmail.client, &request).await.is_ok());
    assert_eq!(gmail.calls(), ["POST /messages/batchModify"]);
    assert_eq!(
        gmail.bodies()[0],
        serde_json::json!({"ids": ["m1", "m2"], "addLabelIds": ["L1"], "removeLabelIds": ["INBOX"]})
    );
}

#[tokio::test]
async fn reading_a_draft_for_the_card_only_reads() {
    let gmail = Gmail::start();
    let read = send_gmail::read(&gmail.client, "d1").await;
    assert_eq!(read.unwrap_or_else(|e| panic!("{e:?}")).subject, "Report");
    assert_eq!(gmail.calls(), ["GET /drafts/d1"]);
}

#[tokio::test]
async fn an_approved_send_sends_that_draft_once() {
    let gmail = Gmail::start();
    let sent = send_gmail::send(&gmail.client, "d1").await;
    assert_eq!(sent.unwrap_or_else(|e| panic!("{e:?}")), "sent1");
    assert_eq!(gmail.calls(), ["POST /drafts/send"]);
    assert_eq!(gmail.bodies()[0], serde_json::json!({"id": "d1"}));
}

#[tokio::test]
async fn an_approved_delete_moves_to_trash_and_deletes_nothing() {
    let gmail = Gmail::start();
    let moved = trash_gmail::move_to_trash(&gmail.client, &own(&["m1"])).await;
    assert_eq!(moved, Ok::<(), MailFailure>(()));
    assert_eq!(gmail.calls(), ["POST /messages/batchModify"]);
    assert_eq!(
        gmail.bodies()[0],
        serde_json::json!({"ids": ["m1"], "addLabelIds": ["TRASH"], "removeLabelIds": ["INBOX"]})
    );
}

/// The engine calls these from plain threads too. A timer made outside the runtime panics there.
#[test]
fn a_thread_without_a_runtime_can_read_send_and_trash() {
    assert!(tokio::runtime::Handle::try_current().is_err());
    let gmail = Gmail::start();
    let ids = own(&["m1"]);
    let read = run_blocking(send_gmail::read(&gmail.client, "d1")).unwrap();
    assert!(read.is_ok());
    let sent = run_blocking(send_gmail::send(&gmail.client, "d1")).unwrap();
    assert!(sent.is_ok());
    let moved = run_blocking(trash_gmail::move_to_trash(&gmail.client, &ids)).unwrap();
    assert!(moved.is_ok());
}
