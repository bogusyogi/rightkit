//! A URL is parsed once, at the client's entry: for every spelling below, the host the address
//! policy saw is the host the server was asked for.

use std::sync::{Arc, Mutex};

use crate::testing::{MockResponse, MockServer};
use rightkit_http::*;

type Seen = Arc<Mutex<Vec<String>>>;

/// Every name resolves to loopback; names looked up and addresses checked are recorded.
fn recording(seen: &Seen) -> AddressPolicy {
    let (names, addrs) = (seen.clone(), seen.clone());
    AddressPolicy::default()
        .with_resolver(move |name| {
            names.lock().unwrap().push(name.to_string());
            vec!["127.0.0.1".parse().unwrap()]
        })
        .deny_if(move |ip| {
            addrs.lock().unwrap().push(ip.to_string());
            None
        })
        .allow_loopback()
}

fn config(policy: AddressPolicy) -> ClientConfig {
    ClientConfig {
        address_policy: policy,
        retry: RetryPolicy::none(),
        max_redirects: 1,
        ..ClientConfig::default()
    }
}

/// `/go` redirects to a percent-encoded spelling of `name.test`.
fn server() -> MockServer {
    MockServer::start(|req, _| match req.path() {
        "/go" => {
            let port = req.header("host").unwrap().rsplit_once(':').unwrap().1;
            MockResponse::new(302).header("Location", &format!("http://name%2Etest:{port}/x"))
        }
        _ => MockResponse::text(200, "ok"),
    })
}

/// `(as written, host judged and sent)`.
fn sent_rows(port: u16) -> Vec<(String, &'static str)> {
    [
        ("http://Name.Test:PORT/x", "name.test"),
        ("HTTP://name.test.:PORT/x", "name.test"),
        ("http://na\tme.test:PORT/x", "name.test"),
        ("http://name%2Etest:PORT/x", "name.test"),
        ("http://ｎａｍｅ。test:PORT/x", "name.test"),
        ("http://bücher.test:PORT/x", "xn--bcher-kva.test"),
        ("http://user:p%40ss@name.test:PORT/x", "name.test"),
        ("http://other.test@name.test:PORT/x", "name.test"),
        ("http://name.test:PORT\\@other.test/", "name.test"),
        ("http://first.test:PORT/go", "name.test"),
    ]
    .into_iter()
    .map(|(url, host)| (url.replace("PORT", &port.to_string()), host))
    .collect()
}

/// Not written `scheme://host`: refused before anything is looked up or sent.
fn refused_rows(port: u16) -> Vec<String> {
    [
        "http:name.test:PORT/x",
        "http:/name.test:PORT/x",
        "http:\\\\name.test:PORT/x",
    ]
    .into_iter()
    .map(|url| url.replace("PORT", &port.to_string()))
    .collect()
}

fn check_sent(url: &str, host: &str, server: &MockServer, seen: &Seen) {
    let request = server.requests().pop().expect("a request");
    let sent = request.header("host").unwrap().rsplit_once(':').unwrap().0;
    assert_eq!(sent.trim_end_matches('.'), host, "{url:?}");
    let seen = std::mem::take(&mut *seen.lock().unwrap());
    // The redirect row looks up its first host too.
    let last_name = seen.iter().rev().find(|s| s.ends_with(".test"));
    assert_eq!(
        last_name.map(String::as_str),
        Some(host),
        "{url:?} {seen:?}"
    );
    if url.contains("p%40ss") {
        // `user:p@ss`
        assert_eq!(
            request.header("authorization"),
            Some("Basic dXNlcjpwQHNz"),
            "{url:?}"
        );
    }
}

fn check_legacy(server: &MockServer, seen: &Seen) {
    let request = server.requests().pop().expect("a request");
    assert_eq!(
        request.header("host"),
        Some(format!("127.0.0.1:{}", server.port()).as_str())
    );
    let seen = std::mem::take(&mut *seen.lock().unwrap());
    assert!(
        !seen.is_empty() && seen.iter().all(|s| s == "127.0.0.1"),
        "{seen:?}"
    );
}

/// `(URL, caller's Host, requests the server gets)`: a `Host` that names another host or
/// port than the URL is refused, on the first request and on a redirect hop.
fn host_rows(port: u16) -> Vec<(String, String, usize)> {
    [
        ("http://name.test:PORT/x", "name.test:PORT", 1),
        ("http://name.test:PORT/x", "NAME.test.:PORT", 1),
        ("http://name.test:PORT/x", "name.test", 0),
        ("http://name.test:PORT/x", "name.test:1", 0),
        ("http://name.test:PORT/x", "other.test:PORT", 0),
        ("http://name.test:PORT/x", "name%2Etest:PORT", 0),
        ("http://name.test:PORT/x", "other.test@name.test:PORT", 0),
        // Right for the first hop, wrong for the one it redirects to.
        ("http://first.test:PORT/go", "first.test:PORT", 1),
    ]
    .into_iter()
    .map(|(url, host, sent)| {
        let port = port.to_string();
        (
            url.replace("PORT", &port),
            host.replace("PORT", &port),
            sent,
        )
    })
    .collect()
}

#[test]
fn the_blocking_client_refuses_another_host_header() {
    let (server, seen) = (server(), Seen::default());
    for (url, host, sent) in host_rows(server.port()) {
        let before = server.request_count();
        let result = Client::new(config(recording(&seen)))
            .send(&Request::get(url.as_str()).header("Host", host.as_str()));
        match result {
            Ok(_) => assert!(!url.ends_with("/go") && sent == 1, "{url} {host}"),
            Err(e) => assert!(
                matches!(e, HttpError::AddressDenied { .. }),
                "{host}: {e:?}"
            ),
        }
        assert_eq!(server.request_count() - before, sent, "{url} {host}");
    }
}

#[cfg(feature = "async")]
#[tokio::test]
async fn the_async_client_refuses_another_host_header() {
    let (server, seen) = (server(), Seen::default());
    for (url, host, sent) in host_rows(server.port()) {
        let before = server.request_count();
        let result = AsyncClient::new(config(recording(&seen)))
            .unwrap()
            .send(&Request::get(url.as_str()).header("Host", host.as_str()))
            .await;
        match result {
            Ok(_) => assert!(!url.ends_with("/go") && sent == 1, "{url} {host}"),
            Err(e) => assert!(
                matches!(e, HttpError::AddressDenied { .. }),
                "{host}: {e:?}"
            ),
        }
        assert_eq!(server.request_count() - before, sent, "{url} {host}");
    }
}

#[test]
fn the_blocking_client_sends_to_the_host_the_policy_judged() {
    let (server, seen) = (server(), Seen::default());
    for (url, host) in sent_rows(server.port()) {
        let client = Client::new(config(recording(&seen)));
        client
            .send(&Request::get(url.as_str()))
            .unwrap_or_else(|e| panic!("{url:?}: {e}"));
        check_sent(&url, host, &server, &seen);
    }
    let before = server.request_count();
    for url in refused_rows(server.port()) {
        let client = Client::new(config(recording(&seen)));
        let err = client.send(&Request::get(url.as_str())).unwrap_err();
        assert!(
            matches!(err, HttpError::InvalidRequest(_)),
            "{url:?}: {err:?}"
        );
    }
    let legacy = format!("http://0x7f.1:{}/x", server.port());
    let err = Client::new(config(recording(&seen)))
        .send(&Request::get(legacy.as_str()))
        .unwrap_err();
    assert!(matches!(err, HttpError::AddressDenied { .. }), "{err:?}");
    assert_eq!(server.request_count(), before);
    assert!(seen.lock().unwrap().is_empty());
    Client::new(config(recording(&seen).allow_legacy_ipv4()))
        .send(&Request::get(legacy.as_str()))
        .unwrap();
    check_legacy(&server, &seen);
}

#[cfg(feature = "async")]
#[tokio::test]
async fn the_async_client_sends_to_the_host_the_policy_judged() {
    let (server, seen) = (server(), Seen::default());
    for (url, host) in sent_rows(server.port()) {
        let client = AsyncClient::new(config(recording(&seen))).unwrap();
        client
            .send(&Request::get(url.as_str()))
            .await
            .unwrap_or_else(|e| panic!("{url:?}: {e}"));
        check_sent(&url, host, &server, &seen);
    }
    let before = server.request_count();
    for url in refused_rows(server.port()) {
        let client = AsyncClient::new(config(recording(&seen))).unwrap();
        let err = client.send(&Request::get(url.as_str())).await.unwrap_err();
        assert!(
            matches!(err, HttpError::InvalidRequest(_)),
            "{url:?}: {err:?}"
        );
    }
    let legacy = format!("http://0x7f.1:{}/x", server.port());
    let err = AsyncClient::new(config(recording(&seen)))
        .unwrap()
        .send(&Request::get(legacy.as_str()))
        .await
        .unwrap_err();
    assert!(matches!(err, HttpError::AddressDenied { .. }), "{err:?}");
    assert_eq!(server.request_count(), before);
    assert!(seen.lock().unwrap().is_empty());
    AsyncClient::new(config(recording(&seen).allow_legacy_ipv4()))
        .unwrap()
        .send(&Request::get(legacy.as_str()))
        .await
        .unwrap();
    check_legacy(&server, &seen);
}
