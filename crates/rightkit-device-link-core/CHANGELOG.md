# Changelog

## 0.2.3

- Re-export link protocol types from `rightkit-device-link-protocol`. Phone services and administration remain here.

## 0.2.2

- Additive. Per-phone `desktop_relay` grant, the owner's signaling Worker address (no default) and `relay_admit::sign_signal_post`.
- Additive. A separate per-phone `desktop` scope (`PolicyStore::set_desktop`/`desktop_allowed`), off by default and never implied by pairing or chat access.
- Additive. A separate per-phone `terminal` scope (`PolicyStore::set_terminal`/`terminal_allowed`), off by default and never implied by pairing or chat access. `phone.hello` answers `terminal.allowed`.
- Additive. `send.files.end` answers `timing` (`chunkCalls`, `chunkBytes`, `wallMs`, `hostMs`, `betweenMs`) for the transfer's serial chunk calls. Chunk size is unchanged.
- Test: a repeated phone send is not sent again, and no more than the shown number of sends are held.

## 0.2.1

- Additive. `relay_admit::sign_relay_access`: an owner device's signature over changes to the access list a relay keeps itself.

## 0.2.0

- Fixed: an invite whose queued answer has no `expiresAtMs` waits ten minutes at most, not without a deadline; an explicit 0 from the host still means none. Not compiled.
- Fixed: a circle outbox that cannot be read or parsed is kept, and a push or remove reports it instead of replacing the file with one entry. Not compiled.
- Fixed: the relay admission state that cannot be read refuses the open and is kept, not overwritten with the other guests' keys removed. `admit_state_read` is new; `admit_state_load` is unchanged. Not compiled.
- Fixed: a relay admission whose paired-device registry cannot be read refuses a revoked guest key (fail closed), as `publish` does. Not compiled.
- Fixed: a registry lock that fails for a reason other than contention is reported as that error, not as busy. Not compiled.
- Fixed: a relay learned while a kept relay was being saved is not cleared with it. Not compiled.
- Fixed: after a valid accept, the joiner's reveal must arrive within the first-message wait, not the whole pairing session. Not compiled.
- Fixed: the local tunnel's token read ends at the accept deadline. Not compiled.
- Fixed: the Linux guest install command's curl has a connect timeout and a total time limit. Not compiled.
- Fixed: `tcsh`, `csh`, `fish`, `mksh` and `yash` scripts are pinned like the other shells. Not compiled.

- Security (not compiled): unpairing a phone ends the admin command it approved, as switching its admin access off does (`Phone::unpaired`).

- Fixed (not compiled): a waiting circle message, a removal notice among them, is kept when the registry cannot be read; it was deleted as if the device were gone. `PumpHost::record` and `build` now return `Result`.

- Fixed (not compiled), Linux: a keyring that exists but fails to read gives its error; it no longer leads to a new identity in a file, which every paired device would see as a stranger.

- Security (not compiled), Unix: switching a phone's administrator access off now stops a command it approved, before the next step or while it runs. On Windows nothing is sent to the elevated service after the switch-off, the wait for a busy pipe included, and the service is told to end the phone's command and everything it started (`Elevator::switch_off`, `rightkit-elevated-service` `stop`); `set_admin_access` returns `stop_unconfirmed` where that cannot be confirmed.

- Fixed (not compiled): the files of one phone transfer together stay within its announced total; each was compared alone.

- Security (not compiled): a phone counts as the owner's in the phone service only with an enrolled approval key, as the policy already said; a pairing alone could read all chats where the app allows the owner all chats.
- Additive, moved from a host, not compiled: `admin_cli::change_admin_right` (revoke, then change) and `device_params::{role_set_params, phone_access_params}`.

- Additive, moved from an app, not compiled: `tunnel::MeshCommand`. **Breaking:** `pair_cli::Stopped` gains `Unknown`; a join answered without a pairing id now stops as that, with `Why::NoPairingId`, not as `Stopped::Refused`. The host still words it.
- Additive, moved from an app, not compiled: `pair_cli::{DeviceCommand, BadDevice, JoinState, join_state, DEVICE_METHODS, UNSEEN_AFTER, JOIN_WAIT}` and `admin_cli::{AdminCommand, BadAdmin, RunRequest, route, take_askpass_nonce}`; `admin_cli::ServiceVerb` is on every platform.
- Additive, moved from an app (bogusyogi/prana#774): `admin_cli::bundled_cli` and `admin_cli::revoke_before_admin_change`. Not compiled.
- Additive, written, not compiled: owner phone rules in `policy` (`owner_phone`, `owner_phone_gate`, `trim_owner_phone_hello`, `owner_phone_listed`); the one-at-a-time answer check comes from `rightkit-owner-approvals`.
- `admin_cli`, `pair_cli`, `tunnel::connect` and `OwnerKeyService` for `WindowsService`, from the app; written, not compiled.
- **Behaviour:** a device registry that was kept and is gone is an error in `RegistryStore::load` and `update`, no longer an empty registry. A marker file (`<registry>.present`) is written with the registry; a registry without one loads and is marked. New `RegistryStore::reset` forgets every device on purpose. `relay_admit_host::AdmitFile::publish` changes neither file and returns the error when the registry cannot be read. Not compiled, not tested.
- Additive. `host_support::active_device_rows`, from the app; written, not compiled.
- Additive. `join_admission::{PreparedSecrets, PendingAdmissions, redeem_prepared}`: the single-use join secrets and waiting signed admissions of a host, from the app; written, not compiled.
- Additive. `host_support::{admitted_relay, mailbox_id, learned_relay, keep_learned_relay, host_label}` and `policy::{is_phone_platform, is_phone, is_own_computer, is_owner_role}`, from the app; written, not compiled.
- **Breaking:** `DeviceLink::complete_pairing_with_grant` refuses a grant whose relay differs from the relay it is given, including a grant without one; 0.1.4 accepted it. `PairEnrol` gains the public field `relay`.
- `pair_hooks::{PairHooks, PairHost}`: what a host does at each step of a pairing it offers (record the joiner, admit it, refuse an unsigned guest, confirm or revoke at the end), from the app.
- `pair_session::{PairingSlot, OfferPlan, open_offer}`, `join_request::{status_answer, pending_answer, publishable}`, `join_token::redeem_relay`, `relay_repair`, `revoke::revoke_and_tell`, `link_inbound::outgoing_request` and `linux_install::guest_offer`, from the app. Not compiled.
- `link_inbound` (a paired device's signed task request, through `RequestHost`), `relay_admit_host` (applying a minter's admission call and writing the admit list), `guest_duty` (guest rows, who to cut off, a device by name or id), `pair_session` (the offered pairing's view and the owner's decision, the join slot) and `circle_outbox::{build, revocations}`, taken over from the app. Written, not compiled.- `circle_inbound`: what a device does with a paired device's member list, introduction, removal, check key and revoke notice, through `CircleInboundHost`. `circle_place`: `PlaceCall` (the parameters of a placement call) and `place_answer`. Written, not compiled.
- Additive. `admin_keys` (offer choice, typed fingerprint, revoke targets, `KeyEdit`), `WindowsService::install`, `uninstall` and `apply_key_edit`, `tunnel::relay` (the client of the local door) and `join_request::{await_answer, endpoint_id, pairing_code}`, taken over from the app. Not compiled here.
- Fixed: `lib.rs` declared `phone_admin` and `phone_service` twice after a merge.

- `circle_outbox`: the circle's outbox file, its delivery loop (`pump`, `PumpHost`), `pushable` and who is told of a change.
- `circle_place`: `offers`, what each computer of the circle offers a placement. New dependency `rightkit-agent-task-contract`.
- `join_request::record_failure` takes a callback that runs before the lock-out state changes.
- `phone_service` (`Phone`, `PhoneHost`, `PhoneNames`), `phone_admin` (`Elevator`, `SudoElevator`, the privileged-request queue) and, on Windows, `admin_win` (`WindowsService`, `WinElevator`): the service paired phones call, taken over from the app. Chats, settings, browser and screen tools and every name come from the host. Written, not compiled.
- `relay_admit`: `EnrolSlot`, `slot_for`, `bind_guest`, `register`, `prune_admitted` and `admit_entries`, the deciding computer's rules for guest registrations and the admit list, taken over from the app. Who may register, the lock and the storage stay with the host. Written, not compiled.
- Additive. `phone_attachment::HeldAttachment`: the JPEG held beside a pending approval, checked against the operation's size and sha256 and read in chunks. Not compiled here.
- Additive. `linux_install`: parses a Linux release digest manifest and writes the guest install command; the host passes the bundle file names and the heredoc marker. Not compiled here.
- Additive. `phone_typing` (`Typing`, `Job`, `Outcome`): the queue through which a local helper claims a phone's message and types it into a chat. `Typing::new` takes the helper's name for the fallback reasons. Not compiled here.

- `join_request`: the queue of requests to be let in (id rule, replace-the-older rule, cap, one-time answer, retry back-off and lock), taken over from the app. Whether the host may be joined, the lock and the wording stay with it. Written, not compiled.

- `tunnel`: the status bytes, the loopback connect and the token-proven local accept of a byte tunnel over a paired stream, taken over from the app. Who may open a tunnel stays the host's check. Written, not compiled.

- Additive (bogusyogi/coderight#784). `phone_policy` gains `skills.install` (`SkillInstalls`, `SkillOffer`, `SkillInstaller`): a skill a paired phone offers is held on `Asks` until the owner at the computer allows it, and only then handed to the host's own install pipeline. Declined, unanswered or malformed offers install nothing; a retry with the same `clientMsgId` installs once. Not compiled; no host calls it yet.

- The pairing derivations move to `rightkit_device_link_types::pairing`; `join_verifier`, `key_fingerprint`,
  `device_id_for_key` and `PAIRING_CODE_DIGITS` keep their paths here. No behaviour change.

- `DeviceLink::complete_pairing_with_grant` refuses a join token whose relay differs from the one in the owner-signed grant, and a grant with a malformed relay fails verification (prana#457). Needs `rightkit-device-link-types` 0.1.5.
- The final pairing message carries the Host's advertised relay (`PairEnrol::relay`, from `HostHooks::relay_url`, default none). Additive. Not compiled here.

- A removal no longer lapses 30 days after the revocation: once the original window has nearly passed it is signed valid from the send time and keeps the revocation as its issue time, `make_circle_revokes_for` includes older removals (members before guests), and a receiver accepts one that expires within 30 days of its own clock.
- A Joiner whose stream is cut after its confirmation was sent dials again through the new `PairControl::redial` (default: no new stream) and repeats the same confirmation to the Host's resume path. A repeat that arrives before the owner has decided is held until the Host's first session ends. `PairStream` is public. Additive. Not compiled here.
- The mesh path log forgets a quiet peer that has no connection open, so its memory no longer grows with every device it has seen. Not compiled. Not compiled.
- Starting the phone outbox removes only its own item files from its folder; other files there are kept. Not compiled. Not compiled.
- An outbox item whose id is already queued is refused before its body is written, so the queued item keeps its own file. Not compiled. Not compiled.

## 0.1.4

Compiled and clippy-clean on Linux with the pinned Rust 1.99.1; a scratch run checked the lock. Not installed; no journey run. Additive.

- SERVICE-HOSTING H-1, completing the entry point's "start under the circle lock". `host::CircleLock::try_acquire(state_root, host, persistent)` takes the one circle lock (`circle.lock` in the circle state root) without waiting. It returns `Ok(None)` when another host holds it: that host keeps the circle, and there is no takeover. A host must name its app, so `none` is refused. The lock releases on drop or when the process ends.
- `host::circle_host(state_root)` reads who hosts from the holder recorded beside the lock (host, persistent), counting only a live process on this machine. It does not take the lock and is meant for status; the lock itself decides who hosts.
- `rightkit-fs` gains its `json` feature here, so the holder record is written and read. That feature adds no dependency this crate did not already have.

## 0.1.3

- Additive (Prana MSH-1, `docs/SERVICE-HOSTING.md` row H-1, bogusyogi/pulse#835). New `host` module: the circle host role's entry point. `CircleHost` (status, stop with a bounded drain), `ServiceHostStatus` (`service`, `host`, `persistent`), `HostName` (`pulse`, `coderight`, another app id, `none`; validated), `RetryBasis` (only a read, an unsent request or an idempotency-keyed operation may be retried once), `circle_state_root()` (`<data base>/Orthic Labs/DeviceLink/state`), `relay_admit_file()` (`RIGHTKIT_RELAY_ADMIT_FILE`, then the legacy `PULSE_RELAY_ADMIT_FILE`), and the legacy Pulse folder names a migration reads. `migrate_legacy_circle(legacy, target)` moves Pulse's old circle folder to the state root in one rename on one volume, under the caller's circle lock; across volumes it changes nothing (`LeftInPlace`); it never copies, merges, overwrites or deletes. Depends on `rightkit-roots` 0.3.0 and `rightkit-fs`'s `app-dirs` feature. No existing item changed; nothing calls it yet (Prana CIR-2 fills it in CW2b).

## 0.1.2

- `MemberList`, `CircleMember`, `CircleRevoke`, `circle_pairing_id` and `wire::Enc` are `rightkit-device-link-types` 0.1.4's, re-exported under the same paths: one definition for the computer and the phone (pulse#669). Not compiled.

## 0.1.1

- Logic moved from Pulse into this crate (bogusyogi/pulse#643): see the module docs for what each new module holds.

## 0.1.0

- Depends on `rightkit-owner-approvals` 0.1.3 (was 0.1.0). Not compiled.
- Split out of `rightkit-mesh`: the `devicelink` module, with no transport dependency. `PathAggregate::observe` takes any `PathObservation`.
