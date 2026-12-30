# Changelog

## 0.1.1

- Added `verify_peer_uid_in` for multi-user Unix socket admission (Ward `wardd`, P7.1) and `verify_parent_signed` for macOS Team ID / Windows Authenticode parent process verification (Contract C7 v1.1 / S14).

## 0.1.0

- Split out of `rightkit-daemon` 0.9.15 (bogusyogi/rightkit#2960): the loopback HTTP host and app client, LAN discovery, and the local host, transport, discovery record and peer checks they are built on. `rightkit-daemon` 0.9.16 re-exports all of it under the same paths.
