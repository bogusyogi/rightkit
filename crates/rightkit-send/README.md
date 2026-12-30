# rightkit-send

Nearby file and text sharing over the open LocalSend v2 protocol, with the Pulse extensions:
TLS identity pinning, per-device trust (Allow, Ask, Deny), macOS Bonjour discovery, and
received files that are never executable. Blocking sockets and threads; no async runtime.

Status: `0.4.0` (unpublished). Rust API only: no C ABI is exported and no xcframework is in this repository.

The wire, identity, discovery and `hub` modules live in `rightkit-send-core`; this crate re-exports them.

## What it owns

- `Service`: starts sharing, keeps the device list, receives after the owner answers, sends
  to a chosen device, and reports changes through the `Event` callback and `Service::snapshot`.
- `ZeroizingIdentity`: the same pair with the private key in a buffer that is wiped on drop;
  start the service with `Service::start_secret`. `Identity` keeps plain `Vec`s.
- `Identity`: a certificate and private key. `Identity::generate(alias)` creates one;
  `Identity::load(cert_der, key_der)` restores a stored pair. The host stores both (for
  example in the Keychain) and passes the same pair on every start, so the fingerprint other
  devices remember survives restarts.
- Trust: `Service::set_trust` (Allow, Ask, Deny), `set_label`, `forget`, `set_default_state`,
  `devices_trust`. A record that proved its certificate never accepts the weaker callback.
  If the stored device list cannot be read at start, nothing is written over it: a change reads
  it again first and fails with `Error::TrustStore` while it stays unreadable. Known limit: until
  the list has been read, every device is treated as Ask, so a device the owner denied gets a
  request card again. It is never allowed by this.
- Transport: `transport::{Transport, Sender, Receiver}` apply the same send and receive rules (trust admission,
  whole-manifest approval, strict file names) over a channel other than LocalSend's HTTPS, such as a device mesh.
  Trust is keyed by `TrustSubject`: a TLS fingerprint or any other identifier the transport proves (`dev_<32 hex>`).
  `TrustStore` is public so a host keeps one Allow, Ask, Deny record file per transport.
- Commands: `commands::invoke` is a JSON command surface over `Service` for a Tauri host (one registered command);
  the React side is `@rightkit/send-ui`.
- Errors: `Error`, typed. Hosts map variants (or the serialized `code`) to their own words.
  `Service::failure_phase(transfer_id)` says where a failed send stopped (`FailurePhase`): only
  `BeforeRequest` means the receiver's owner was provably not asked, so only then may a host
  try another route.
- `Policy`: the unproven-sender limits, the 64 GiB single-file refusal, the message cap and
  the answer wait. `Policy::default()` is Pulse's current behaviour.

## Configuration

`Config` is supplied by the host. The crate never names a product. Required strings:
`product_name`, `alias`, `device_type` (desktop, mobile, web, headless or server),
`device_model`, `user_agent`, `quarantine_agent`, `temp_suffix` (`.pulse-part` for Pulse),
`log_prefix` (`pulse sharing:` for Pulse). Paths: `save_dir` and `trust_path`.
`port: 0` picks a free port, reported by `Service::bound_port`.

## Cargo features

| Feature | Default | Enables |
|---|---|---|
| `multicast` | no | UDP discovery and HTTP register for LocalSend peers. Off by default. When enabled it compiles on every target except iOS, macOS included (`src/lib.rs:14`); enable it only where it is the discovery path, for example through a target-specific dependency. Never compiled into iOS builds. |
| `bonjour` | no | macOS dns_sd advertise and browse of `_pulse-send._tcp`. A no-op on other targets; Windows DnsService is not in this release. |

On iOS the crate opens no mDNS or multicast sockets. Browse and advertise belong to Swift
(NWBrowser and NWListener), which feeds results through `Service::peer_add_resolved` and
`Service::peer_remove`.

## Security notes

- TXT records (Bonjour) and announcements are claims. Identity comes only from the handshake
  certificate. A certificate that is not the one the fingerprint names is
  `Error::PeerIdentityMismatch`.
- Sends go only over verified TLS to a pinned fingerprint. A peer on plain HTTP is refused
  before any connection.
- A request's text message is never shown before the owner accepts.
- Auto-accept happens only for an Allow record with proof: a certificate, or a connect-back
  callback (a convenience tier, see `trust.rs`).

## Limits of this release

- One `Service` per process. The client identity and User-Agent are process-wide settings,
  as they were in Pulse.
- `suspend` and `resume` (iOS background), the C ABI and the Windows DnsService backend are
  not in this release.

## Tests

The crate carries no unit tests (Adrian: end-to-end only). The registry consumer in `ci/consumers/rightkit-send`
exercises a real TLS exchange over loopback; the transport layer is proven by a real send between two devices.

## Runtime budget

Generated from `runtime-budget.json`; change both together.

- Resident memory ceiling: 17.0 MiB.
- CPU ceiling (idle, steady state): 1%.
- Wake-ups ceiling: 1 per second.
- Disk operations ceiling: 1 operations per second.
- Required scale: 50 devices or more.
- Required hosts: macOS only (Adrian 2026-10-14 local-build grant (.rightkit-local-build.json); Windows covered by the next CI run).
- Status exposure: `Service::status()` in `src/lib.rs`; exposes resident memory, idle CPU, wake-ups, disk operations.
- Measured: darwin/arm64 (Mac18,5), rightkit-send 0.2.0 at a0de6304c28a, 50 devices (50 discovered devices; service idle for 30 seconds), synthetic, `rustright cargo test -p rightkit-send --profile dev --bench budget --jobs 12 -- 50 30`, 2026-10-18, evidence 12fb890b2283: resident memory 8.4 MiB, idle CPU 0.012%, wake-ups 0.199 per second, disk operations n/a (not measurable on this host).
- Measured: win32/x64 (13th Gen Intel(R) Core(TM) i9-13900H), rightkit-send 0.2.0 at a1c00a3f6163, 50 devices (synthetic bench at the declared requiredScale (crates/rightkit-send/benches/budget.rs): 50 listed devices, 30 s idle, Windows 11 dev profile, measured at a937654d), synthetic, `rustright cargo test -p rightkit-send --profile dev --bench budget --jobs 20 -- 50 30`, 2026-10-18, evidence 1d37a3a96a82: resident memory 7.6 MiB, idle CPU 0.052%, wake-ups 0.766 per second, disk operations 0 operations per second.
