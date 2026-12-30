# Changelog
## Unreleased

- New: `peer_hello_now` asks a peer's hello again instead of answering from the cache.

## 0.3.3

- Additive. `Mesh::start_loopback_only` and `SyncMesh::start_loopback_only`, for tests and measurements between endpoints in one computer: one socket on `127.0.0.1`, no relay, local discovery or port mapping. The tests use it, so macOS asks no firewall question. `start` is unchanged.
- Fixed: `SyncMesh::network_change` panicked ("there is no reactor running") when called from a plain thread, its only use.
- `Mesh::pair_keys` reads the pairing keys held for a peer.
- `rightkit-mesh-contention` (bin): echo round trips on one stream, alone and while a bulk send runs, with a JSON receipt of the p95 ratio (bar: at most 2x).
- `Mesh::network_change` forgets where each peer was last nearby, so the old network's evidence no longer lengthens a settle wait or adds its address to a dial.
- Fixed: a connection whose handshake raced a revoke could be listed after `close_peer` had looked and stay open; it is now listed before trust is read. Tests: a stream survives `network_change` and ends at a later revoke, on both sides.
- `signal_seal`: the end-to-end sealed envelope for remote-desktop signaling (SDP, ICE candidates, lifecycle notices) under the pairing keys, bound to both devices, audience, scope, session, expiry, generation and DTLS fingerprint, with replay refused.

## 0.3.2

- Requires `rightkit-device-link-core` 0.2.1, for `devicelink::relay_admit::sign_relay_access`.

## 0.3.1

- Fixed: a peer reached at a private address on another subnet (a VPN, a routed network) was labelled nearby, which also let `on_live_nearby_path` pass for it. Nearby now needs the same network, as `path_is_nearby` already did; a private address alone counts only when the path names no local address. Tested on Linux only.
- Fixed: after a peer left the network, each new relay dial waited 2 s for a direct path for up to ten minutes. A failed wait is now remembered: no wait for a minute, then the short one. Tested on Linux only.

## 0.3.0

- `RegistryTrust::members_and_ended`: active devices and the ids of revoked ones, from one read. Written, not compiled.
- Additive, moved from a host, written, not compiled: `MeshCounts::record`.
- **Breaking:** `PeerTrust::{peer, peer_by_device, members}` return `Result` and `PeerTrust::is_revoked` is new and required: an unreadable device registry is an error, no longer "no devices". Gates still refuse on it; a mailbox pull acknowledges nothing further and stops, an owed receipt stays owed and the allow list is not sent. `MailQueue::round` reads the paired devices itself (the `members` argument is gone). An item from an unknown sender stays in the mailbox until it expires; only a revoked sender's is dropped. Such items at the head of the mailbox are fetched once, not on every pull, until their sender is paired or revoked. `Mesh::connect` and `connect_shared` answer `MeshError::Store`, not `NotPaired`, when the registry cannot be read. `mailbox::store::Limits` gains `sender_parts` (default 4): one sender may fill at most a quarter of a mailbox. Not compiled, not tested.
- `mail_route::{Mail, MailSlot, MailNames, open_keys}`: typed mail over `MailQueue`, from the app. Written, not compiled.
- Added `MeshError::code`, `link_call::call_redialing` (with `RedialWaits` and `RedialWatch`) and `gather_from_peers`, `on_live_nearby_path` and tunnel log fields (written, not compiled).
- **Breaking:** requires `rightkit-device-link-core` 0.2; its `LinkError`, `DeviceIdentity` and `JoinToken` are in the public API.
- `mail_route::{MailItem, MailHost, route}`: the mailbox item format (unchanged on the wire) and what a collected item does, from the app.
- `pump::send_blocking`, `pair_stream::{join_with_code, join_with_token}`, `MeshShape::serves` and `SyncMesh::publish_lan_addrs`, from the app. Not compiled.
- Additive, feature `devicelink` (new dependency `rightkit-sidecar`): `link_call` (answers, line and frame exchange, a call with a deadline and one redial), `small_item` (one small item and its verdict byte) and `tcp_tunnel` (a loopback port over a paired stream), taken over from the app. Who may call, protocol names and waits come from the host. Written, not compiled.
- Additive, feature `devicelink`: `pair_stream` (the pairing service over mesh streams and the joiner's redial) and `relay_enrol` (both sides of a guest's relay admission request), taken over from the app.- `circle_household::HouseholdStore`: the household link and capability lease calls over the host's file and lock, with their codes (`household_not_kept`, `lease_not_kept`, `lease_expired`). Written, not compiled.

- Additive, moved from a host (feature `devicelink`): `RegistryTrust`, `PeerTrust` over the paired-device registry. Not compiled.

## 0.2.6

- Feature `circle-keys`: `circle_keys::CircleKeys` seals record bodies with the circle's data key and rotates and erases it. Sealing format unchanged.
- `circle_pull::Puller`: paced, cursor-keeping pulls of a peer's records.
- `circle_ledger`: `LedgerFile::retry`, one pass over the due wipes, and `wipe_self`, this device carrying out a wipe.
- `circle_ledger::{LedgerFile, PlanFailure, RevocationHost, RevocationStore}`: the wipe ledger on disk and the record store that serves and applies revocations, taken over from the app that kept them, with the same check order and file format. The host supplies the path, the lock, the seal, the local id and the self-wipe. Written, not compiled.
- `circle_household::HouseholdFile`: household links and capability leases. The serialised shape is unchanged; the host stores it and names the longest windows. Written, not compiled.
- `circle_ledger::{WipeLedger, WipeRow}`: the held revocations and the state of each ordered wipe, taken over from the app that kept them. The serialised shape is unchanged; storage and retry timing stay with the host. Written, not compiled.
- New module `queue`: `MailQueue`, the host side of the mailbox (sequence numbers, seen items, receipts, key exchange), from Prana. The host passes its trust store, members, eligibility rule and log. Not compiled.
- `SealedKeyStore`: pair keys in one sealed private file, from Prana. The host passes the path, key domain and record id. Not compiled.
- New binary `rightkit-mesh-admission`: the circle-only relay admission callback (`POST /admit`, allowlist and grant file, loopback only), taken over from the app that ran it. `rightkit-mesh-relay-admission` is unchanged. Written, not compiled.

## 0.2.5

Prana MSH-2 (revoke, wipe and expiry). Additive only. Written, not compiled.

- `circle`: `ExpiryWindow`, `RemoteCapabilityLease` and `HouseholdAccess` (remote capabilities and household access to shared data expire on the holder's own clock), `plan_revoke` and `RevokePlan` (the revoke record, the sealed wipe notice, the live revoke messages, the next membership revision and the next key epoch), and `WipeLedgerEntry` (a wipe shows pending until the revoked computer acknowledges, and an acknowledgement is never undone). Not re-exported at the crate root; reach them as `rightkit_mesh::circle::*`.
- `endpoint.rs`: unchanged. The remote tool request needs no new mesh shape: the host registers its own stream protocol, which the paired-device handshake already authenticates.

## 0.2.4

Prana MSH-1 (device link and sync). Additive only: no existing item changed shape or behaviour (`CircleMessage`, `CircleOutcome`, `RecordStore` and `pull_collection` are as in 0.2.3). Written, not compiled.

- `sync::collections`: the names of the sync collections the circle host registers once (thread, message, task, claim, human_request, approval, mandate, effect, schedule, instruction, device, grant, memory, revocation), the `CIRCLE` list, the one-collection `HOUSEHOLD` list (`share_grant_view`) and `NEVER_SYNCED` (credential, token, secret, vault).
- `sync::CollectionGate`: wraps a `RecordStore` so a link carries only the listed collections; others read as empty and refuse a write; a `NEVER_SYNCED` name is refused even when listed.
- `sync::Stamp` and `sync::supersedes`: the merge rule a store applies in `put` (versions only rise; a held tombstone is final; an incoming tombstone wins over a live copy).
- `circle`: `MembershipRevision` (only rises), `RevokeRecord` and `apply_revoke_record` (a record a computer that was off reads at its next start; not refused for age), `WipeNotice`, `handle_wipe_notice`, `WipeOrder`, `WipeAck`, `check_wipe_ack`, `WipeStatus` (`Pending` until acknowledged; a partial erase stays pending), `WipeTarget` and `WIPE_TARGETS` (synced copies and the circle key, never a computer's own data), `DeadmanPolicy` and `DeadmanClock` (owner-only, off by default, 30 days, clock starts at the first look), and `HouseholdLink` (carries share-grant views and nothing else).
- Not here: the remote tool request (it belongs to `rightkit-agent-tools` and `endpoint.rs`, outside this change).

## 0.2.3

- `SyncMesh::handle() -> tokio::runtime::Handle`: the handle of the runtime that drives the mesh, so a host need not run `block_on(async { Handle::current() })`. Written, not compiled.
- Additive: module `pump` (`bulk_pipe`, `pump_blocking`, `PumpEnd`), the blocking-reader-to-async-send bridge Pulse wrote in `devicelink_host.rs` (#846): copies `size` bytes from a blocking `Read` into the in-memory pipe that `Mesh::send_bulk_until` reads, with per-chunk progress, a cancel check before each read, typed endings (`Cancelled`, `Local`, `Pipe`) and the pipe closed on every exit. Written, not compiled;.
- Additive, feature `devicelink`: `policy::is_owner_paired(record)` and `policy::is_owner_paired_in(registry, device_id)`: the device is active, not revoked, not a guest, and admitted by the owner check. Source for the approvals `Authority` host's owner-paired fact. `authorize` is unchanged in behaviour (its owner test moved into a private helper); it still answers "owner" for a guest, so it must not be used for this fact.

## 0.2.2

- Feature `devicelink`: `DeviceLink::approve_guest` refuses a guest that has no owner-check signed grant with this computer's redemption of it (a PIN-made or unredeemed guest), and one whose lease exceeds the redeemed (signed) one, as Pulse does. A guest joined by a signed link is approved as before.
- Feature `devicelink`: the redeemed-pairing ledger keeps an entry `CLOCK_SKEW_MS` longer (a grant issued ahead of first sight cannot be redeemed twice in its window's tail); redeeming a guest grant whose signed lease has already ended is refused (`Expired`); a circle revocation of an introduced device records a `circle.introduced_revoked` security event (short device id and conflict count). All three as in Pulse.

## 0.2.1

- Additive: `BlockingStream::split(read_wait, write_wait)` returns a `TunnelReader` and a `TunnelWriter`, a byte pipe over one stream for the ssh tunnel (both exported from the crate root). The pipe counts relayed bytes against the session cap (25 MB) and the circle's monthly relay budget, reserving in 64 KiB steps and refunding what a closed pipe did not use; a direct path is not charged. `BlockingStream` now carries the circle budget (internal; `BlockingStream::new` is not public API) (#1572).
- Additive: the hello capability word `agent-files` is accepted from a peer (`KNOWN_CAPS`) (#1572).
- Dependency pin `iroh-mdns-address-lookup` `=0.6.0` -> `=0.6.1` (#1572).

## 0.2.0

- Breaking for dependents: dependency requirements `rightkit-logs` 0.3 -> 0.4. 0.1.2 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.2.0 instead of changing 0.1.2 in place (#1572). No source change in this crate since 0.1.2.

## 0.1.2 (unpublished)

- Added the relay admission registry `mailbox::registry` and the service `rightkit-mesh-relay-admission` (#952): device registration by proof of work (`pow_ok`, default 20 leading zero bits) or by a pairing attestation, an Ed25519 signature from a current circle member over `attestation_input(circle, endpoint)`; quotas per circle, per /24 (IPv4) or /48 (IPv6) network prefix, per registry; eviction (`evict`, `evict_circle`, `readmit`) effective at the next relay connection with no relay restart, persisted in one atomically replaced JSON state file that fails closed when unreadable. The service answers the relay's `POST /admit` from the registry, the operator allowlist (the floor, loaded by the existing `Allowlist`) or unexpired grants, and serves `POST /register`, `POST /evict` (admin token) and `GET /pow`, loopback only behind a TLS proxy. Limit: a connection already up is not cut by an eviction (iroh-relay 1.4.1 has no per-connection revocation hook and no per-endpoint byte metering); a cut of a live device still restarts the relay. Additive. Not compiled here. Needs: relay-side deployment (`deploy/relay`, the Pulse owner) to point `access.http.url` at the new service.

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.1 (unreleased)

- Additive: the `devicelink` module (feature `devicelink`, off by default): device identity, short-code and join-token pairing, the paired-device registry file, the device circle (member lists, introductions, endorsements, grants), resume tickets and the per-request capability check, moved from Pulse (`pulse-core devicelink`). The record types come from `rightkit-device-link-types` 0.1.0 and owner-check verification from `rightkit-owner-approvals` 0.1.0. `devicelink::policy::authorize` decides whether a paired computer may use chat here. No existing API changed.

## 0.1.0 (unreleased)

- First RightKit release of the device mesh, moved from the Pulse repository (`pulse-mesh`, in-tree since 2026-10-17): iroh live sessions, end-to-end encrypted mailbox (`rightkit-mesh-mailbox`), sync reconciliation, capped relayed transfers, capability hello.
- The Pulse trust adapter (`pulse-link` feature, `trust_pulse.rs`) is removed: the host implements `PeerTrust`.
- Unit tests for the seal and the relay caps.
