# rightkit-stream-server

Runs an application's stream-server sidecar: starts it for the first lease, asks it to open and revoke files, stops
it when idle or dropped. The sidecar serves the files over loopback HTTP and is the application's own binary.

With the feature `server` the crate is also that sidecar: a torrent session and the loopback HTTP listener. The
application's binary is then one call, and the limits are its own:

```rust
fn main() -> std::process::ExitCode {
    rightkit_stream_server::server::main(env!("CARGO_PKG_VERSION"), LIMITS)
}
```

What the sidecar must do (the protocol is in the crate documentation): take `--cache-dir <dir>`, print its ready
line, answer `open`, `revoke` and `shutdown`, and exit when stdin closes. This crate does not make or check the
lease: the sidecar draws 256 random bits for it, listens on 127.0.0.1 only, serves nothing but `GET`/`HEAD
/s/<lease>`, and refuses web pages (any `Origin` header, a foreign `Host`).

```rust
let streams = StreamServer::new(sidecar_path, cache_dir, ClientLimits {
    idle_stop: Duration::from_secs(600),
    open_timeout: Duration::from_secs(200),
});
let lease = streams.lease(&info_hash, None, &trackers)?; // blocks: call it off the UI thread
player.open(&lease.url);
streams.revoke(&lease);
```

A lease URL is a capability: never log it or give it to a web page. `is_live` says whether a held lease is still served. A `StreamError::Failed` displays the sidecar's
message; its `code` is a field of its own, for the app to choose its words by.

`rightkit-job-queue`'s `ChildSupervisor` is not used: it polls a readiness probe that must not block and hands the pipes
on afterwards, so this sidecar's ready line would need the same reader thread and a hand-over besides.
