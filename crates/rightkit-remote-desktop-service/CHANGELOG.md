# Changelog

## Unreleased

- Relay: `RelayIssuer`, `WorkerIssuer` (signed `POST /turn` and `/turn/revoke`) and a stored budget ledger; off without a Worker address and the device's grant.
- Windows screen process (`run_screen`, `listen_local`): capture, input, display changes and the banner over loopback with a token file.
- New: one host session at a time, signals carried over the app link, and the framed local socket to the screen process.
- `listen_local` writes the token file for its owner only, on Unix and Windows.
- Windows screen process: a stop while the screen is locked keeps the capture that reports the unlock, so the picture comes back.
