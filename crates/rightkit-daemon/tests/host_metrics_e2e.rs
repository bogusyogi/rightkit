//! `Hosted::metrics` of a live host, driven by real clients over the local transport (#1280):
//! request counts, latency histogram, error codes and a connection table filled to its cap.

use rightkit_daemon::metrics::LATENCY_BOUNDS_MS;
use rightkit_daemon::{
    host_with_options, Allowlist, CallContext, Client, Emit, Handler, HostOptions, ServiceConfig,
    ServiceError, Suite,
};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};

const CAP: usize = 2;

struct Echo;

impl Handler for Echo {
    fn call(
        &self,
        _cx: &CallContext,
        method: &str,
        params: &Value,
        _emit: &Emit,
    ) -> Result<Value, ServiceError> {
        match method {
            "echo" => Ok(params.clone()),
            _ => Err(ServiceError::new("boom", "refused by the handler")),
        }
    }
}

#[test]
fn host_counts_requests_latency_errors_and_reports_a_full_connection_table() {
    let tmp = tempfile::tempdir().unwrap();
    let suite = Suite::at(tmp.path()).unwrap();
    let allow = Allowlist::new().allow("alpha", ["echo", "fail"]);
    let cfg = ServiceConfig::new("metrics", "host", 10, "test", allow);
    // Unix bounds the table by connections, Windows by pipe instances.
    let options = HostOptions::new()
        .max_connections(CAP)
        .reserved_slots(0)
        .max_pipe_instances(CAP as u32);
    let hosted = host_with_options(&suite, cfg, Arc::new(Echo), options).unwrap();

    let first = Client::connect(&suite, "metrics", "alpha").unwrap();
    let second = Client::connect(&suite, "metrics", "alpha").unwrap();
    for i in 0..5 {
        assert_eq!(
            first.call("echo", json!({"i": i})).unwrap(),
            json!({"i": i})
        );
    }
    for _ in 0..2 {
        second.call("echo", json!({})).unwrap();
    }
    for _ in 0..3 {
        assert_eq!(second.call("fail", json!({})).unwrap_err().code, "boom");
    }

    let m = hosted.metrics();
    assert_eq!(m.total_requests(), 10);
    for (method, requests, errors) in [("echo", 7, 0), ("fail", 3, 3)] {
        let stats = &m.methods[method];
        assert_eq!(stats.requests, requests, "{method}");
        assert_eq!(stats.error_count(), errors, "{method}");
        assert_eq!(stats.latency_buckets.len(), LATENCY_BOUNDS_MS.len() + 1);
        assert_eq!(
            stats.latency_buckets.iter().sum::<u64>(),
            requests,
            "{method}"
        );
        assert!(stats.total_micros >= stats.max_micros, "{method}");
        let per_minute: u64 = stats.per_minute.iter().map(|(_, n)| n).sum();
        assert_eq!(per_minute, requests, "{method}");
    }
    assert_eq!(m.methods["fail"].errors.get("boom"), Some(&3));
    assert_eq!(m.inflight, 0);
    assert_eq!(m.inflight_max, 1);
    assert_eq!(
        (m.connections, m.connections_peak, m.connection_limit),
        (CAP, CAP, CAP)
    );

    assert!(
        Client::connect(&suite, "metrics", "alpha").is_err(),
        "a connection past the cap is not admitted"
    );
    // Only Unix refuses in the host; on Windows the pipe itself is busy. The host counts the
    // refusal just after closing the socket, so poll for it.
    if cfg!(unix) {
        let until = Instant::now() + Duration::from_secs(5);
        while hosted.metrics().connections_refused == 0 && Instant::now() < until {
            std::thread::yield_now();
        }
        assert!(hosted.metrics().connections_refused >= 1);
    }
    let full = hosted.metrics();
    assert_eq!((full.connections_peak, full.total_requests()), (CAP, 10));

    drop(first);
    drop(second);
    drop(hosted);
}
