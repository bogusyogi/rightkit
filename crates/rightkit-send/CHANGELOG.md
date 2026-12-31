# Changelog
## 0.6.5

- Fixed (bogusyogi/prana#1010): takes `rightkit-send-core` 0.1.1, so every send made while the service is starting goes out or is shown as not sent.

## 0.6.4

- Fixed (bogusyogi/prana#562): after the other device was updated, a Send was still refused as older for up to 10 minutes. The hello is now asked again before refusing (`BatchHost::hello_again`, `MeshLink::peer_hello_now`; both default to the cached answer).
- Fixed: a device the owner denied or removed could keep sending on the local network until the next state refresh, and a removed paired device could keep sending from its old Allow record. The receiver now asks the host at the offer, before each file and while a file arrives, and refuses when the answer stays unreadable for 2 seconds (a momentary read failure does not end a transfer); a stopped file leaves nothing that looks finished (bogusyogi/prana#563).
- Added: `Standing`, `StandingCheck`, `Service::start_secret_checked`, `Service::start_loopback_checked`, `ShareHost::lan_standing` (default: no say) and `MeshTrust::lan_standing`.
- Fixed (bogusyogi/prana#1009): a command-line send waiting for its transfer took any new notice as its own result, so another send's failure answered for it. The hub now publishes why each request's send failed (`sendFailures`), and a reader of such a hub ignores the notice. A hub that publishes none is followed as before.
- Fixed (bogusyogi/prana#1013): while a file arrived, an empty file already had its final name, and stayed if the receiver died. A file now takes its name only when it is whole; until then only hidden partial files exist. `MeshSink::finish_at` and `FileSink::finish_at` say where it went.
- Fixed (bogusyogi/prana#1017): two files of one name picked from different folders made a paired computer refuse the whole send. Repeated names are numbered ("name (1).ext") before the list goes out.
- Changed (bogusyogi/prana#1007): part of a name picks only a device the owner approved (paired, or set to Allow itself). Otherwise the send is refused and names it in full. A whole name or an id still picks any device.
- Changed: `net`, `proto`, `discovery`, Bonjour, `identity_store`, `handoff` and `hub` moved to `rightkit-send-core` and are re-exported under the same paths; no change of behaviour.

## 0.6.3

- Test (Linux, `mesh`): a file from an own computer lands complete in a server's shared inbox; a sender that is not allowed stores nothing; with no usable inbox the send fails and nothing is stored (bogusyogi/prana#726).
- `rightkit-send-bench` (bin): loopback benchmark of probe, first byte, completion, cancel-to-clean, goodput, CPU and memory, failures and wrong targets, as a JSON receipt.
- Test: a shared inbox open to others, group-writable, without set-group-id or reached through a link is refused.
- Fixed: a `retry` command that carries a `requestId` names the retried transfer under it in `sendRequests`, so a card can follow its own retry.
- Fixed: the notch card's Retry took the next send row, another send's included. It carries a new request id and follows only the transfer named for it.
- Test: the `handoff` identity round trip, and that its `Debug` and failure text carry no key material.

## 0.6.2

- **Changed:** a device the owner has not allowed or named is shown as unconfirmed, held to the unproven limits and saved to the unverified folder, also when it presents a certificate: anyone can make one.
- Fixed: a stranger who used a new certificate for each request could grow the trust file without end. Undecided records with a certificate now count toward `MAX_UNDECIDED`.
- Fixed: the notch's send card showed the newest send, whichever program or device it was for. The card now follows the transfer the service names for its own request, also when the service moves it to another route. A retry, and a service that names no requests, still take the next send. `State::names_requests` is new.
- Fixed: with two sends to one device at the same time, `Hub::send` could follow the other send and report its result, "done" included. It follows only the transfer the hub names for its own request; a hub that names none is still followed by device. Tested on Linux only.

## 0.6.1

- Fixed: when a stored local-network binding is retired, the Allow the owner gave that device returns once the same device proves the same fingerprint. Before, it stayed at Ask and every send was asked about again. Another fingerprint never gets it, and a choice the owner makes in between is kept.

## 0.6.0

- Fixed: a second unreadable trust file is set aside as `.bad.1` (then `.bad.2`, ...) instead of replacing the first `.bad`, which held older owner decisions. Not compiled.
- Fixed (not compiled): a paired device was listed twice under `trust.devices`, the second row saying it was seen now. The service's row is kept; an unlisted device's row says it was never seen.
- Fixed, not compiled: a local-network device is bound to a paired device only when, besides the name and address match, it shows the certificate fingerprint that device sent over the authenticated device link (`share_identity` small item, new `LanSide::lan_fingerprint`); a stored binding made without one is not used and its Allow becomes Ask, so until both computers run this build their sends go over the device link. A trust, diverged or binding file that cannot be read is no longer written over.
- Fixed (not compiled): on Windows a name from a peer such as `COM¹` was not treated as a device. Both name checks now use `rightkit_fs::names::is_windows_reserved_name`.
- Additive, moved from a host, not compiled: `hub::state::{Route::named, FileNote, Transfer::file_note, Transfer::done_file_count}` and `hub::cards::Quick::route`.
- Moved from an app, not compiled: `supervisor::Supervisor::retry_known` refuses an unknown transfer with `not_found` before retrying. **Breaking:** `Supervisor::knows_transfer` is gone.
- `hub::state::Device::route` reads the named route from `named_route`; same answers. Not compiled or run.
- Changed before its first release, not compiled: `mesh::MeshHost::switches` (`MeshSwitches { send, nearby }`) replaces `enabled`; the router turns sharing on only with both.
- Additive, moved from a host, not compiled: `transport::{UNREACHABLE, useful_detail, platform_name}`.
- Additive, moved from a host, not compiled: `hub::state::{IncomingNote, Incoming::notes, Device::named_route}` and `hub::cards::{Ring::face, RingFace, RingWord, close_policy}`.
- Additive, moved from an app, not compiled: `hub_client::{waiting_event, done_event, SendProgress::event, SendProgress::percent}`, a send's lines for a program.
- Additive, written, not compiled: `mesh::confirm_wait_for_size`.
- Fixed, not compiled: a paste to a device that had left the list, or could not take it, went to the default device. It now asks which device, and a paste held while the service starts keeps the device that was named. (audit mailright-012-4)
- Additive, moved from a host, not compiled: `hub_client::{parse_send, sendable_target, UNCERTAIN, Hub::send_for_agent}`.
- Additive, not compiled: `trust_request::TrustVerb::method` and `trust_call`, the engine method of each trust change.
- Additive, moved from a host, not compiled: `hub::state::{Phase, Stage}` and `Transfer::{phase, progress, can_cancel, can_retry}`.
- Fixed, not compiled: a file that takes longer than two minutes is no longer stopped when another device asks to send. A failed transfer no longer blocks the next one for two minutes, and one whose sender went away ends by itself within about two and a half minutes. A sender whose upload fails tells the receiver that it stops. A text over `Policy::max_message_chars` is refused with 413; before, it was cut and the sender was told that it had arrived.
- Additive: `trust_request`, the device trust command words read into params; written, not compiled.
- **Breaking:** `wake::Wake` is gone; use `rightkit_wait::Wake`. `hub_client::Hub::command` writes with `write_plain` itself and takes no writer. Not compiled.
- Changed: `Transfer` takes its error type (`Transfer<E = Error>`), and `is_open` also counts "queued", a state only rows of the host's own link have. Added `mesh_host`: `HostBase`, what the router, the trust store and the transfer table ask of their host, and `LanSide`, which `Supervisor` implements. Not compiled.
- Added, moved from a host (feature `mesh`): `supervisor`, the sharing service's host side (identity hand-over, start and restart, command files, state file and loop, routing between paired devices and the local network, trust). `job_queue::QueueHooks` takes boxed closures. Written, not compiled.
- Added (feature `mesh`; written, not compiled): `mesh::Mesh`, the router for sharing with paired devices (route choice, LAN-first fallback, retry, device-link batches, phone outbox sends, accept cards, file sinks, screenless inbox, files for an agent chat). The host supplies `MeshHost`, `MeshRules` and the wording.
- Added, moved from a host: `identity_store`, `handoff`, `mesh_trust`, `mesh_table`, `mesh_state`, and in `hub_client` the client send command and `write_plain`. Written, not compiled.
- Added `Service::start_loopback`: a service that listens on 127.0.0.1 only and neither announces itself nor looks for devices, for tests and tools. Not compiled.
- **Breaking** without default features: `send`, `commands`, `transport` and `trust` need the feature `transport`, which is on by default.
- New module `hub` (moved from a host): the reader of a sharing service that runs in another process. `state` parses its state file, `files` writes its commands and opens received files, and `cards::Model` decides which card is up, for how long and what each answer does; the host supplies wording, settings, clipboard and shelf through `cards::Host`. Written, not compiled.
- New feature `transport`, on by default, holding everything else. With `default-features = false` the crate is only `hub`, without TLS or sockets. `multicast` and `bonjour` turn `transport` on.

- Added, moved from a host: `hub_client`, sending through a running hub from another process (its state file, command files and following a transfer). Not compiled.

- From a host with its own send path, taken over with the same order, limits and file formats. Written, not compiled.
  - `resend`: `SendRecord`, `Records` (one JSON file per batch), `SendPlan`, `same_files`, `content_hashes`, `SentHash` and `Claims`.
  - `lan_first`: `Waiting` (local sends awaiting an outcome), `error_code`, `pre_accept_code` and `start_refusal`.
  - `peer_gate`: `PeerHello` and `gate`, what a sender does about an older peer.
  - `inbound`: `InboundSession` with `expire` and `claim`, `Receipts` and `LegacySenders`.
  - `headless`: the verdict of a computer with no screen, and `shared_inbox_sound` on Unix.
  - `batch`: `run` sends one batch over the host's own link (old-peer gate, file list, announce, one watched worker per file) through `BatchHost`, and reports a typed `BatchEnd`. Written, not compiled.
  - `intake`: `receive_small` (the order in which a text, a file list and an announce are checked and taken) and `begin` with `FileSink` (an accepted file: name rules, repeat, reservation, private write, receipt), through `SmallHost` and `FileHost`. Written, not compiled.
  - `tagged`: files sent for a tagged destination (tag rule, folder name, batch limits, the record left behind). Written, not compiled.
- `ManifestStore::announced` checks an announce's file list for `Receiver` and for hosts; `Receiver::announce_only_from` allows list-less announces per peer (phones).
- New dependency `rightkit-fs` (`fs`, `digest`).
- `transport::manifest_parts` is public, for a host that sends a manifest itself.
- Added `manifest_store::ManifestStore<K>` and `Kept`: the bounded store of manifest chunks (entries per chunk and per batch, batches per peer, ten-minute life) that `transport::Receiver` held privately, public so a host with its own receive rules applies the same bounds. `Receiver` uses it; its verdicts are unchanged. Written, not compiled.
- Added `quota`: `RollingQuota` (sends and bytes in a rolling window), `fits_with_reserve` (free space left after a take) and `real_folder` (a destination that is never a symlink), with the limits passed in by the host.
- Additive, moved from a host, in `hub`: `surface::Surface` (the loop around `cards::Model`, the paste shortcut over the send place, the drag guard) with the `Desk` trait, `text` (`bytes_text`, `age`, `short_age`), `files::sized_label`, `state::Kind` with device and transfer readings, and `cards::Status`, `Model::{popup_prompt, incoming_news, status, failed_chat, lists_live}` and `PasteTarget::marked_default`. Not compiled or run.

## 0.5.0

Breaking: `net::request_json` takes the peer as one `net::Endpoint` (bogusyogi/pulse G2 packet review by CodeRight, 3 Dec 2026).

- Added `net::Endpoint<'a> { ip: IpAddr, port: u16, https: bool, fingerprint: &'a str }` (`Clone`, `Copy`, `Debug`).
- `net::request_json(to: Endpoint<'_>, method, target, json, timeout)` replaces the eight-argument form, so the crate carries no `#[allow(clippy::too_many_arguments)]`. Wire behaviour is unchanged. A caller builds the endpoint from the fields it passed before: `request_json(Endpoint { ip, port, https, fingerprint: &fp }, "GET", &target, None, timeout)`.
- Callers moved: `lib.rs` register and the alive check, `send.rs` cancel, and the registry consumer. Written, not compiled.

## 0.4.3

- A zeroizing identity (Pulse issue #664, rightkit#886). New `ZeroizingIdentity` (re-exported at the crate root) holds the certificate DER and the PKCS#8 key DER in a `zeroize::Zeroizing<Vec<u8>>` that is wiped on drop; it has no `Clone` and its `Debug` shows only the fingerprint. API: `ZeroizingIdentity::load(cert_der: Vec<u8>, key_der: Zeroizing<Vec<u8>>) -> io::Result<Self>`, `generate(alias)`, `cert_der()`, `key_der()`, `fingerprint()`, `to_identity()` (a plain `Identity` copy that is not wiped) and `From<Identity>`. `Service::start_secret(config, &ZeroizingIdentity, on_event)` starts the service from one; `Service::start` and `Identity` are unchanged, and `start` now shares its body with `start_secret`. The process-wide client identity held by `net::set_client_identity` is now kept in a `Zeroizing` buffer as well (new `net::set_client_identity_der` and `net::server_config_der` take the two DER blobs). Limit: rustls (over ring) builds its own signing key from the bytes and does not wipe it. New dependency `zeroize = "1.9"` (already in RightKit's lock at 1.9.1, and a dependency of sibling crates). Written, not compiled.
- Where a send failed (Pulse issue #682). New `send::FailurePhase { BeforeRequest, AwaitingAnswer, AfterAcceptance, Upload }` (re-exported), with `owner_may_have_been_asked()` (false only for `BeforeRequest`) and `receiver_accepted()`. `BeforeRequest`: refused locally, could not connect, the request did not go out whole, or the receiver answered `/prepare-upload` with 401, 409, 413 or 429 without asking its owner. `AwaitingAnswer`: the whole request went out and no usable answer came (connection lost, timeout, any other status): the owner may have been asked. `AfterAcceptance`: the answer was 200 or 204 and could not be used. `Upload`: files were being uploaded. `send::deliver_phased` is `deliver` returning `Result<Outcome, send::SendFailure { error, phase }>` (`deliver` now calls it). `Service::failure_phase(&transfer_id) -> Option<FailurePhase>` answers for a failed send of that service (the newest 256), set before the transfer's `Event::Finished`; it is a lookup and not a `Transfer` field so that a host that builds a `Transfer` keeps compiling. `Transfer::accepted` is unchanged. Written, not compiled.

## 0.4.2

- Logic moved from Pulse into this crate (bogusyogi/pulse#643): see the module docs for what each new module holds.

## 0.4.1

- Added `transport::SmallOf<A>`, the small-item wire enum generic over the host's batch tag, and made `Small` the alias `SmallOf<serde_json::Value>`: the existing concrete API, names, variants and serialised shape are unchanged. A host that wants its own typed tag decodes the original bytes with `SmallOf::<Tag>::decode`, so nested duplicate keys and shape rules are the tag type's rather than lost in a `serde_json::Value`; defaults, absent and null handling and the unknown-field policy are one definition for every tag type. The registry consumer covers the raw and the typed shapes.

## 0.4.0 (unpublished)

Breaking: the trust store is public and keyed by a subject, and the crate gains a transport layer (rightkit#407; Pulse replaces `core/src/localsend` and the mesh re-implementation of the send rules in `engine/src/share_mesh.rs`).

- Added: `transport` module. `Transport` (peers, `send_small`, `send_file`, `path_of`) is what a host implements for a channel that is not LocalSend's HTTPS (a device mesh). `Sender` sends text and files over it (Deny gate, one text as one small item, files as a chunked manifest, an announce and one stream per file named `b<16 hex>/<path>`); `Receiver` applies the receive rules (trust admission, unproven limits from `Policy`, the whole manifest approved once, each stream accepted only for a name in it, once, at no more than its declared size, bounded manifest storage, expiry of unstarted and stalled batches, text replay suppression). `strict_relative` refuses, never rewrites, names with `..`, absolute or UNC paths, backslashes, control or bidi characters, and on Windows reserved device names, trailing dots or spaces and `<>:"|?*`. The small-item wire (`Small`, tag `t`: `text`, `manifest`, `batch`) is the one Pulse's mesh already speaks. Not carried: Pulse's agent-chat quota and disk-reserve rules, LAN twin binding, hub log lines (those stay in the host; a batch's `agent` tag is passed through untouched).
- Added: `TrustSubject`, the generic trust key (lowercase, 1 to 128 characters, no whitespace or control characters): `TrustSubject::tls_fingerprint` for a LocalSend peer, `TrustSubject::new` for any other proven identifier such as a mesh `dev_<32 hex>` id. It is stored in the record's existing `fingerprint` field, so every stored trust file and the Swift SendKit layout read unchanged. `TrustEntry::subject()`.
- Changed (breaking): `trust::TrustStore` is `pub` (it was crate-private), so a host can keep a mesh trust file with the same Allow, Ask and Deny records, `set_label`, `forget`, default state and unreadable-file hold. Its keyed methods take `impl AsRef<str>` (a `&str`, a `String` or a `TrustSubject`). New `TrustStore::admission(subject, proven) -> Admission`: Deny refuses, Allow accepts only from a proven peer, everything else asks. `Admission` is exported.
- Added: `commands` module, a JSON command surface over `Service` (`invoke`, `COMMANDS`) for a Tauri host to register as one command; no webview dependency. Used by `@rightkit/send-ui`.
- Added: `SERVICE_TYPE` (`_pulse-send._tcp`), the Bonjour type registered and browsed by the `bonjour` feature, exported for hosts that declare it elsewhere (Pulse #251).
- Added: `Error` variants `InvalidSubject`, `TextTooLarge`, `NameRefused`, `ItemFailed`, `FileFailed`, `UnknownCommand`, `BadArguments` (the enum is `non_exhaustive`).
- Not built or run: written without compiling; the next gate run is the first compile. End-to-end proof needs Pulse's mesh transport carrying a real send between two devices.

## 0.3.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.3.0 (2026-10-29)

- Dependency: `libc` 0.2.190 -> 0.2.191 (minimum version). (rightkit#1284)
- Dependency: `sysinfo` =0.37.2 -> =0.40.0. `Networks::new_with_refreshed_list` now returns a `Result`; an interface list the OS refuses yields no local addresses and no sweep targets. (rightkit#1284)
- Added: `Transfer.accepted: bool` (serde default false), set when the receiver answers `/prepare-upload` with 200 or 204 and never cleared, not even by `end_transfer`. A host can tell a send that failed before the receiver's owner was asked (`accepted == false`: fall back to another route) from one that failed after they said yes (`accepted == true`: do not ask again). The byte and file counts could not say so: a zero-byte file or a first-byte failure leaves both at 0 (rightkit#1275; Adrian: "those things that are wrong with right kit, can you not fix them? ... make the changes").
- Changed: the first update after the receiver accepts, and the first `Phase::Sending` update, are always emitted as `Event::Progress`, outside the 100 ms limit, so a host sees `state == "active"` and `accepted == true`. `send::Progress` gains a public `accepted` field.

## 0.2.0 (2026-10-17)

- Added: `Entry::open_reader() -> io::Result<Box<dyn Read + Send>>`, a public reader over a prepared entry (file or message text), for a host that streams entries over its own transport (rightkit#537). `Entry.source` stays private.

## 0.1.0

Initial crate, extracted from Pulse's `core/src/localsend`. First published release.

- **Fixed: a device list that could not be read is never overwritten with a partial one.** When the stored list could
  not be read at start (on Windows an open can be refused for a moment while another process replaces the file), the
  store started empty and held back automatic saves, but the first explicit change (allow, deny, label, forget, default)
  wrote a list holding only that change over the file. Every other record and a stored default of Deny were lost.
  Lost records fell back to Ask, so nothing was ever granted, but denials and labels were forgotten. Now nothing is
  written while the list is unread. An explicit change reads the file again first: if it can be read, the change is
  made to the full list (devices only sighted meanwhile are added and take the stored default); if it still cannot,
  the change fails with `Error::TrustStore` and nothing is changed. Remaining limit: until the list has been read,
  every device is treated as Ask, so a device the owner denied gets a request card again. Not built or run locally.

- Typed errors (`Error`) replace the English strings Pulse returned. `Error::code` values
  serialize as snake_case tags; `Display` is a short developer diagnostic.
- Product neutrality through `Config`: product name, alias, device type and model,
  User-Agent, quarantine agent, temporary-file suffix and log prefix are caller-supplied.
- `Policy` carries the limits and folder name (defaults equal Pulse's current values).
- Caller-supplied trust store path (`Config::trust_path`). The legacy `known-devices.json`
  beside it is still read once, as before.
- Identity defect fixed: no throwaway identity per run. `Identity::generate(alias)` makes a
  new certificate and key, `Identity::load(cert, key)` restores a stored pair, and the host
  stores both. The crate never writes key material.
- Fingerprint mismatch on a pinned connection is its own error (`PeerIdentityMismatch`).
- Feature `multicast` (UDP discovery, HTTP register and sweep) is off by default and is
  never compiled into iOS builds.
- Feature `bonjour` advertises and browses `_pulse-send._tcp` with dns_sd on macOS.
  `Service::peer_add_resolved`, `Service::peer_remove` and `Service::bound_port` serve
  externally fed peers. `Device::px` reports the Pulse extension flag.
- Received files are 0644, never executable, and carry the quarantine mark on macOS.
- **Idle wake-ups (runtime budget).** The acceptor no longer polls a non-blocking listener every 50 ms
  and the liveness thread no longer ticks every 100 ms (15.3 wake-ups per second measured while idle).
  The acceptor blocks in `accept` on a thread of its own; the liveness thread sleeps its whole
  20-second period in one timed wait that a stop ends at once. Nothing else in the service wakes
  while it is idle (a quiet two seconds is at most three wake-ups). The 64-connection cap
  (the next connection is closed unread) and the 30 s read and write timeouts of a connection are unchanged.
- **`Service::stop` joins its threads.** It sets the stop flag, wakes the blocked `accept` with a
  connection to `127.0.0.1:<bound port>` from inside the process (the same wake on macOS and Windows; see
  `src/workers.rs` for why not `shutdown` or `close`), ends the liveness wait, and joins both threads, so
  it returns in a few milliseconds with the listener closed: a second `Service::start` on the same port
  right after `stop` succeeds (it could race the acceptor's next 50 ms poll before). If the wake were ever
  to fail, `stop` gives up on that thread after 2 s and leaves it detached rather than hanging.
  Connection handlers and liveness probes already running are not joined; they end on their own within
  their socket timeouts. Public API and signatures unchanged; `Service` gains private fields only.
- Not changed, recorded for the lead: with the `multicast` feature the announcer and scanner threads
  still tick every 100 ms and the discovery socket times out every 500 ms (`spawn_announcer`,
  `spawn_scanner`, `spawn_discovery`). The runtime budget bench builds without that feature.
- Tests: `workers.rs` (a stop ends an hour-long wait; a connection to itself ends a blocked accept and
  frees the port; a thread that will not end is left after the bound), `lib.rs` (at most three wake-ups
  in a quiet two seconds; `stop` under a second with every thread joined; three restarts on one port; the
  64-connection cap), `tests/localsend.rs` (stop is prompt and the same port serves again). Not yet
  re-measured: the recorded budget evidence predates this change.
