//! The request queue between the command and the hub: an oversized request is not read and run,
//! a claim whose hub died is given back, and a queue that cannot be claimed from says so.

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rightkit_chat_bridge_adapters::chat::control::{
    claimed_dir, recover_stale_claims, requests_dir, take_requests,
};
use rightkit_chat_bridge_adapters::chat::store::Store;

fn store(name: &str) -> (PathBuf, Store) {
    let dir = std::env::temp_dir().join(format!("rk-control-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("scratch");
    let store = Store::at_chat_folder(&dir);
    fs::create_dir_all(requests_dir(&store)).expect("requests");
    (dir, store)
}

fn request(id: &str, padding: usize) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_millis();
    format!(
        r#"{{"id":"{id}","ts":{now},"op":"peers","args":{{"pad":"{}"}}}}"#,
        "x".repeat(padding)
    )
}

#[test]
fn an_oversized_request_is_not_run() {
    let (dir, store) = store("oversize");
    let requests = requests_dir(&store);
    fs::write(requests.join("small.json"), request("small", 10)).expect("small");
    fs::write(requests.join("huge.json"), request("huge", 2 * 1024 * 1024)).expect("huge");
    let taken: Vec<String> = take_requests(&store)
        .requests
        .into_iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(taken, ["small"], "an oversized request was read and run");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn a_claim_whose_hub_died_is_given_back() {
    let (dir, store) = store("stale");
    let claimed = claimed_dir(&store);
    fs::create_dir_all(&claimed).expect("claimed");
    let claim = claimed.join("lost.json");
    fs::write(&claim, request("lost", 1)).expect("claim");
    fs::File::options()
        .write(true)
        .open(&claim)
        .expect("open")
        .set_modified(SystemTime::now() - Duration::from_secs(120))
        .expect("age it");
    recover_stale_claims(&store);
    assert!(
        requests_dir(&store).join("lost.json").exists(),
        "the request was not given back to the queue"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn a_claim_that_fails_is_reported_not_read_as_an_empty_queue() {
    let (dir, store) = store("blocked");
    fs::write(requests_dir(&store).join("one.json"), request("one", 1)).expect("request");
    // A file where the claims folder belongs.
    fs::write(claimed_dir(&store), "").expect("block");
    let taken = take_requests(&store);
    assert!(taken.requests.is_empty());
    assert!(taken.error.is_some(), "the failed claim was swallowed");
    let _ = fs::remove_dir_all(dir);
}
