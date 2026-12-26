# Changelog

## 0.1.0

- Enabled `TCP_NODELAY` and a 256 KiB `BufReader` + `tokio::io::copy_buf` streaming loop on loopback HTTP connections to reduce seek latency and syscall overhead.
- `StreamServer` (supervisor and lease client) and, with feature `server`, the sidecar itself, both from the app. Written, not compiled.
- Changed from the app: the idle reaper leaves a sidecar with an open in flight; a refused or timed-out open removes its torrent unless a lease or another open holds it; opening a second file of a torrent keeps the first file selected and no longer fails on a live torrent; a revoke cannot delete a torrent an open is adding; control lines are bounded at 1 MiB.
