# Changelog

## 0.1.2

- Trackers are held to the public-web address policy before a torrent is added: a tracker URL whose host is not a public address, or whose name resolves to any non-public address or does not resolve, is left out. A `udp://` tracker must write its port.
- Only `udp://` trackers are used. `http://` and `https://` trackers are left out, because the torrent library requests them with a client that follows redirects and takes no address policy.

## 0.1.1

- Additive: the feature `server` holds the sidecar itself (`server::main`, `ServerLimits`), from the Stream app. Off by default.
- Changed from the app: an open that fails, is refused or runs out of time removes the torrent only when no lease and no other open holds it; before, a refused reopen deleted a file that was playing.
- Changed from the app: a file the disk has no room for is refused with the code `no_space`, not `open_failed`; the application chooses how much stays free (`keep_free_bytes`); a file that is already playing is not asked for its room again.
- Loopback connections send without delay (`TCP_NODELAY`) and copy through a 256 KiB buffer.

## 0.1.0

- `StreamServer`, the sidecar supervisor and lease client, from the Stream app. Written, not compiled.
- Changed from the app: `ClientLimits` chooses the idle stop and the open timeout; a sidecar whose output ends, or that writes unreadable lines in a row, is stopped and replaced; `is_live` tells a lease holder that it stopped; a lease waiting for a start starts nothing after a shutdown; an unanswered open or revoke stops the sidecar once no lease is held; no state lock is held during a start; an error displays the sidecar's message without its code; the idle reaper leaves a sidecar with an open in flight; control lines are bounded at 1 MiB.
