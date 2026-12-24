# rightkit-stream-server

A loopback stream server that plays one file of a torrent over HTTP range requests, and the supervisor that runs it
as a sidecar.

The application supervises the sidecar with `StreamServer` (`ClientLimits` are its limits). The sidecar binary is the
application's own, built with the `server` feature:

```rust
fn main() -> std::process::ExitCode {
    rightkit_stream_server::server::main(env!("CARGO_PKG_VERSION"), LIMITS)
}
```

`LIMITS` is a `server::ServerLimits` the application chooses. The wire protocol and the HTTP rules are in the crate
documentation. Tests of the sidecar need `--features server`.
