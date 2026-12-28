//! `EventBroadcaster::stream` behind a real `rightkit-daemon` host and client on the local
//! socket (bogusyogi/prana#686, #734): what a reader that reconnects with its last cursor gets.

use std::path::Path;
use std::time::Duration;

use rightkit_daemon::event_log::MAX_EVENTS;
use rightkit_daemon::stop::StopSource;
use rightkit_daemon::{host, Allowlist, CallContext, Client, Emit, Handler, Hosted};
use rightkit_daemon::{ServiceConfig, ServiceError, Suite};
use rightkit_engine_host::events::EventBroadcaster;
use serde_json::{json, Value};

const SERVICE: &str = "ev";
const SUBSCRIBE: &str = "events.subscribe";

struct Engine {
    events: EventBroadcaster,
    stop: StopSource,
}

impl Handler for Engine {
    fn call(
        &self,
        cx: &CallContext,
        _method: &str,
        params: &Value,
        emit: &Emit,
    ) -> Result<Value, ServiceError> {
        let after = params["after"].as_u64();
        self.events.stream(cx, emit, &self.stop.token(), after, &[]);
        Ok(json!({}))
    }
}

fn suite(root: &Path) -> Suite {
    Suite::at(root.join("suite")).unwrap()
}

/// One engine process: a fresh broadcaster served on the socket.
fn engine(suite: &Suite) -> (EventBroadcaster, Hosted) {
    let events = EventBroadcaster::new();
    let cfg = ServiceConfig::new(
        SERVICE,
        "test",
        5,
        "test",
        Allowlist::new().allow("*", [SUBSCRIBE]),
    );
    let handler = Engine {
        events: events.clone(),
        stop: StopSource::new(),
    };
    let hosted = host(suite, cfg, std::sync::Arc::new(handler)).unwrap();
    (events, hosted)
}

/// Subscribes after `after` and hands each frame to `on_frame` until the stream ends.
fn subscribe(
    suite: &Suite,
    after: Option<u64>,
    on_frame: &mut dyn FnMut(&Value),
) -> Result<(), ServiceError> {
    let deadline = Some(Duration::from_secs(20));
    let client = Client::connect_with(suite, SERVICE, "hub", deadline)?;
    let params = after.map_or_else(|| json!({}), |after| json!({ "after": after }));
    client.call_large(SUBSCRIBE, params, on_frame).map(drop)
}

/// What a frame says, without its cursor: the payload of an event, or "dropped".
fn said(frame: &Value) -> Value {
    if frame["dropped"] == true {
        json!("dropped")
    } else {
        frame["payload"].clone()
    }
}

/// Stands between client and host: passes `whole` event frames, then half of the next one, and
/// hangs up.
#[cfg(unix)]
fn cut_after(suite: &Suite, folder: &Path, whole: usize) -> std::thread::JoinHandle<()> {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::{UnixListener, UnixStream};

    let record = suite.service_dir(SERVICE).join("service.json");
    let text = std::fs::read(&record).unwrap();
    let mut published: Value = serde_json::from_slice(&text).unwrap();
    let real = published["endpoint"].as_str().unwrap().to_string();
    let through = folder.join("cut.sock");
    let listener = UnixListener::bind(&through).unwrap();
    published["endpoint"] = json!(through.to_str().unwrap());
    std::fs::write(&record, serde_json::to_vec(&published).unwrap()).unwrap();

    std::thread::spawn(move || {
        let (mut client, _) = listener.accept().unwrap();
        let mut host = UnixStream::connect(real).unwrap();
        let (mut asked, mut to_host) = (client.try_clone().unwrap(), host.try_clone().unwrap());
        let requests = std::thread::spawn(move || std::io::copy(&mut asked, &mut to_host));
        let mut replies = BufReader::new(host.try_clone().unwrap());
        let mut passed = 0;
        let mut line = Vec::new();
        while replies.read_until(b'\n', &mut line).unwrap() > 0 {
            let frame: Value = serde_json::from_slice(&line).unwrap();
            if frame["type"] == "event" {
                if passed == whole {
                    client.write_all(&line[..line.len() / 2]).unwrap();
                    break;
                }
                passed += 1;
            }
            client.write_all(&line).unwrap();
            line.clear();
        }
        client.shutdown(std::net::Shutdown::Both).unwrap();
        host.shutdown(std::net::Shutdown::Both).unwrap();
        requests.join().unwrap().unwrap();
        host.flush().unwrap();
        std::fs::write(&record, text).unwrap();
    })
}

#[cfg(unix)]
#[test]
fn a_stream_cut_inside_a_frame_resumes_after_the_last_whole_one() {
    let dir = tempfile::tempdir().unwrap();
    let suite = suite(dir.path());
    let (events, _hosted) = engine(&suite);
    // The first frame carries only the cursor; then events 1 and 2 arrive whole and 3 is cut.
    let proxy = cut_after(&suite, dir.path(), 3);

    let mut cursor = 0;
    let mut got = Vec::new();
    let lost = subscribe(&suite, None, &mut |frame| {
        if frame.get("topic").is_none() {
            for n in 1..=3 {
                events.publish("t", json!(n));
            }
        } else {
            got.push(said(frame));
        }
        cursor = frame["next"].as_u64().unwrap();
    })
    .unwrap_err();
    proxy.join().unwrap();
    assert_eq!(lost.code, "connection_closed");
    assert_eq!(got, [json!(1), json!(2)]);

    events.publish("t", json!(4));
    events.publish("t", json!(5));
    events.close();
    let mut missed = Vec::new();
    subscribe(&suite, Some(cursor), &mut |frame| missed.push(said(frame))).unwrap();
    assert_eq!(missed, [json!(3), json!(4), json!(5)]);
}

/// Subscribes after `cursor`, publishes `"live"` on the first frame and returns all that came.
fn reconnect(suite: &Suite, events: &EventBroadcaster, cursor: u64) -> Vec<Value> {
    let mut got = Vec::new();
    subscribe(suite, Some(cursor), &mut |frame| {
        if got.is_empty() {
            events.publish("t", json!("live"));
            events.close();
        }
        got.push(said(frame));
    })
    .unwrap();
    got
}

/// The cursor a reader holds after taking one event.
fn cursor_after_one_event(suite: &Suite, events: &EventBroadcaster) -> u64 {
    let mut cursor = 0;
    subscribe(suite, None, &mut |frame| {
        if frame.get("topic").is_none() {
            events.publish("t", json!("seen"));
            events.close();
        }
        cursor = frame["next"].as_u64().unwrap();
    })
    .unwrap();
    cursor
}

#[test]
fn a_cursor_older_than_the_log_is_told_to_reload() {
    let dir = tempfile::tempdir().unwrap();
    let suite = suite(dir.path());
    let (events, _hosted) = engine(&suite);
    let mut cursor = 0;
    subscribe(&suite, None, &mut |frame| {
        cursor = frame["next"].as_u64().unwrap();
        events.close();
    })
    .unwrap();
    for n in 0..=MAX_EVENTS {
        events.publish("t", json!(n));
    }
    // `close` ended the first stream; the log still takes events and a later stream sends them.
    let mut got = Vec::new();
    subscribe(&suite, Some(cursor), &mut |frame| got.push(said(frame))).unwrap();
    assert_eq!(got, [json!("dropped")]);
}

#[test]
fn a_cursor_from_before_a_restart_is_told_to_reload() {
    let dir = tempfile::tempdir().unwrap();
    let suite = suite(dir.path());
    let (old, hosted) = engine(&suite);
    let cursor = cursor_after_one_event(&suite, &old);
    hosted.shutdown();
    assert!(hosted.wait_released(Duration::from_secs(10)));

    let (events, _hosted) = engine(&suite);
    events.publish("t", json!("before you asked"));
    assert_eq!(
        reconnect(&suite, &events, cursor),
        [json!("dropped"), json!("live")]
    );
}
