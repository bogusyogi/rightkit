# rightkit-stream-server

Runs an application's stream-server sidecar: starts it for the first lease, asks it to open and revoke files, stops
it when idle or dropped. The sidecar serves the files over loopback HTTP and is the application's own binary; its
command line and wire protocol are in the crate documentation.

```rust
let streams = StreamServer::new(sidecar_path, cache_dir, ClientLimits {
    cache_limit_bytes: None,
    idle_stop: Duration::from_secs(600),
    open_timeout: Duration::from_secs(200),
});
let lease = streams.lease(&info_hash, None, &trackers)?; // blocks: call it off the UI thread
player.open(&lease.url);
streams.revoke(&lease);
```

A lease URL is a capability: never log it or give it to a web page.
