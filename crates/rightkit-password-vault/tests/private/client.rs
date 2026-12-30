use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn wire(id: &str, title: &str) -> Value {
    json!({
        "id": id,
        "collection": "col_home",
        "kind": "login",
        "title": title,
        "username": null,
        "origins": [],
        "fields": {},
        "secret_fields": [],
        "hidden_fields": [],
        "codes": [],
        "revision": 1,
        "updated_at": 1,
        "meta": {},
    })
}

#[test]
fn list_search_keeps_the_hits_in_rank_order_as_the_host_sent_them() -> TestResult {
    let answer = Outcome::ok(
        "req".to_owned(),
        json!({"items": [wire("a", "Digital Wallet"), json!({"id": "not-a-summary"}), wire("b", "GitLab")]}),
    );
    let query = Query {
        text: "git".to_owned(),
        limit: MAX_LIMIT,
        ..Query::default()
    };
    let found = search_list(answer, &query);
    let items = found
        .result
        .as_ref()
        .and_then(|r| r.get("items"))
        .and_then(Value::as_array)
        .ok_or("no items")?;
    let ids: Vec<&str> = items
        .iter()
        .filter_map(|item| item.get("id").and_then(Value::as_str))
        .collect();
    assert_eq!(ids, ["b", "a"]);
    assert_eq!(items.first(), Some(&wire("b", "GitLab")));
    Ok(())
}

#[test]
fn a_text_query_searches_every_item() {
    let query = text_query("git");
    assert_eq!(query.text, "git");
    assert_eq!(query.limit, MAX_LIMIT);
    let answer = Outcome::ok(
        "req".to_owned(),
        json!({"items": [wire("a", "Bank"), wire("b", "GitLab")]}),
    );
    assert_eq!(
        search_list(answer, &query).result,
        Some(json!({"items": [wire("b", "GitLab")]}))
    );
}

#[test]
fn every_status_reads_back_from_its_exit_code() {
    for code in [0, 10, 11, 12, 13, 14, 15] {
        assert_eq!(
            Status::from_exit_code(code).map(Status::exit_code),
            Some(code)
        );
    }
    assert_eq!(Status::from_exit_code(1), None);
}

struct Closed;

impl std::io::Write for Closed {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::ErrorKind::BrokenPipe.into())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_local_failure_is_one_line_with_its_exit_code() {
    let outcome = Outcome::local(Status::InvalidRequest, "invalid");
    assert_eq!(outcome.request_id.len(), 32);
    let mut out = Vec::new();
    assert_eq!(outcome.write_line(&mut out), 14);
    let text = String::from_utf8_lossy(&out);
    assert!(text.ends_with('\n') && text.lines().count() == 1);
    assert_eq!(Some(text.trim_end()), outcome.to_json().as_deref());
}

#[test]
fn a_line_nobody_received_is_a_transport_failure() {
    let outcome = Outcome::local(Status::InvalidRequest, "invalid");
    assert_eq!(outcome.write_line(&mut Closed), 15);
}

#[test]
fn the_unserialisable_line_keeps_the_contract() {
    let line: Option<Value> = serde_json::from_str(UNSERIALISABLE_LINE).ok();
    assert_eq!(
        line,
        Outcome::failure("0".to_owned(), Status::TransportFailure, "host_error")
            .to_json()
            .and_then(|text| serde_json::from_str(&text).ok())
    );
}

#[test]
fn a_failed_list_is_returned_unchanged() {
    let failed = Outcome::failure("req".to_owned(), Status::Unavailable, "locked");
    let query = Query {
        text: "git".to_owned(),
        ..Query::default()
    };
    assert_eq!(search_list(failed.clone(), &query), failed);
}
