# Changelog

## Unreleased

- Additive. `rkmesh_desk_start`/`_next`/`_command`: the phone's remote desktop viewer session, signaled through `desktop.*` requests.
- `rkmesh_desk_command` takes `{"kind":"requestKeyframe"}`, for a decoder that failed; a picture dropped by a full queue asks too.

## 0.1.0 (unpublished)

- New `rkmesh_term_*`: an SSH terminal (`rightkit-remote-terminal`) over the mesh SSH tunnel to a paired computer, with a caller-pinned host key and a caller-held Ed25519 seed. Not compiled.
- Fixed: a restart for another relay left the other pairings' tasks, and with them the old runtime and endpoint, alive; restart and stop now end them the same way. Test: repeated start, restart and stop.
- `Trust` answers `PeerTrust` with `Result` and says which computers were revoked, so mail from a computer this phone does not know is no longer deleted. The C interface is unchanged. Not compiled, not tested.
- Delivery to hosts: the host's own static library crate takes this crate from a RightKit tag (README "Linking into a host"); the Swift side is the RightKitSwift product `RightKitMeshLink`. Not compiled here.
- The phone checks the relay of a scanned QR against the owner-signed token grant and refuses a different one with `invalid_relay` (prana#457). The saved in-flight pairing gains `qr_relay`.
- A phone applies a removal of any age that expires within 30 days of its clock. Not compiled here.
- A finished pairing keeps the relay the computer sends in its enrolment (`PairEnrol::relay`), over the one the QR named. Not compiled here.
- Member list, removal, owner-check and pairing-math code now comes from `rightkit-device-link-types` (0.1.5, `verify` and `pairing`); the hand-kept copy and the direct `ring` dependency are gone.
- New `rkmesh_wipe_notice`, `rkmesh_wipe_ack` and `rkmesh_note_addrs`.
- A failure to save a pairing that resumed after a restart is reported once as `resumeError` in `rkmesh_peers` (`PeerList.resumeError` in the Swift package). Cancelling a pairing now fails if the saved pairing cannot be removed; other failed saves and removals are logged.
- Restarting with the same pairing protocol name no longer leaks a new copy of it. Peer addresses are written atomically with `rightkit-fs`.
- `ios-netwatch`: a failed UDP send is returned to the caller (`try_send`) instead of being swallowed.
- The phone checks the relay of a scanned QR against the owner-signed token grant and refuses a different one with `invalid_relay` (prana#457). The saved in-flight pairing gains `qr_relay`.
- A phone applies a removal of any age that expires within 30 days of its clock.
- A finished pairing keeps the relay the computer sends in its enrolment (`PairEnrol::relay`), over the one the QR named.
- Written, not compiled.
- Lockfile: `iroh-mdns-address-lookup` 0.6.0 -> 0.6.1 with the mesh crate's pin (#1572). No source difference from the Pulse copy remained.
- Handed over from bogusyogi/pulse `main` at 9369a0108 (`rightkit-mesh-ffi/`, `rightkit-mesh-ffi/ios-netwatch/`, `android/meshlink/`) into this repository (#786). Package renamed `pulse-mesh-ffi` to `rightkit-mesh-ffi`; the dependency on the mesh is now `rightkit-mesh` (path), `rightkit-fs` and `rightkit-crypto` are path dependencies. No source change in `src/`, `include/` or `ios-netwatch/src/`. The Pulse `Cargo.lock` was not carried over; the gate generates one.
- The unit tests of the Pulse tree and the Swift golden-transcript test (`MeshLinkTests`) were not carried over (no unit tests; end-to-end only).
- Unchanged from Pulse and still unproven: end-to-end pairing between a phone and a computer, the Android build, the FFI release build (the xcframework is built from the dev profile libraries).
- The Android `meshlink` Kotlin module is not part of this release: it has no `gradle.lockfile` and one cannot be written without running Gradle on a host with the Android SDK (rightkit#786, class A `gradle-lock`).
