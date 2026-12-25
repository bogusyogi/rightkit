use std::time::Duration;

use rightkit_stream_server::{ClientLimits, Lease, StreamError, StreamServer};

fn check(name: &str, ok: bool) {
    if !ok {
        eprintln!("FAIL: {name}");
        std::process::exit(1);
    }
    println!("ok: {name}");
}

fn main() {
    // No sidecar is started and nothing touches the network: the binary named here does not exist.
    let dir = std::env::temp_dir().join(format!("rk-stream-consumer-{}", std::process::id()));
    let streams = StreamServer::new(
        dir.join("missing-stream-server"),
        dir.join("cache"),
        ClientLimits {
            cache_limit_bytes: None,
            idle_stop: Duration::from_secs(60),
            open_timeout: Duration::from_secs(40),
        },
    );
    check(
        "a malformed info hash is refused",
        matches!(
            streams.lease("abc", None, &[]),
            Err(StreamError::Invalid(_))
        ),
    );
    check(
        "a missing sidecar binary does not launch",
        matches!(
            streams.lease(&"a".repeat(40), None, &[]),
            Err(StreamError::Launch(_))
        ),
    );
    let unknown = Lease {
        url: "http://127.0.0.1:1/s/secret".to_owned(),
        id: "secret".to_owned(),
        file_name: "a.mkv".to_owned(),
        length: 1,
    };
    check(
        "a lease does not print its capability",
        !format!("{unknown:?}").contains("secret"),
    );
    check("an unknown lease is not revoked", !streams.revoke(&unknown));
    streams.shutdown();
    check(
        "nothing is running",
        !streams.is_running() && streams.active_leases() == 0 && streams.pid().is_none(),
    );
    println!("OK rightkit-stream-server 0.1.0 (registry consumer, no network)");
}
