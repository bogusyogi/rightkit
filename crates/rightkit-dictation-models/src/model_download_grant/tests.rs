#![cfg(not(feature = "dev-worker-override"))]

use super::test_requests::request;
use super::*;
use std::io::ErrorKind;
use std::net::TcpListener;

#[test]
fn acquire_refuses_a_cleartext_loopback_worker_without_connecting() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let worker_base = format!("http://{}", listener.local_addr().unwrap());
    let error = acquire_model_grant(request(&worker_base), Duration::from_secs(10)).unwrap_err();
    assert!(error.contains("https"), "{error}");
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}
