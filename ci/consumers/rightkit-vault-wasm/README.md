# rightkit-vault-wasm 0.1.0 registry consumer

Standalone consumer, outside the workspace, pinning `rightkit-vault-wasm =0.1.0` exactly; it runs `src/main.rs` through the offline directory registry. The program prints `ok:` or `FAIL:` for each check and exits non-zero on any failure.

It runs the **native** build of the crate: the plain-Rust `Core` that the wasm-bindgen layer wraps one call per export, so each exported function of `pkg.d.ts` is called here as ordinary Rust. All data is synthetic (a made-up password, made-up secret values, fixed RFC 6238 seed). No file, no network, no clock: times are passed in. The vault runs at its minimum Argon2id cost to keep the run short.

## What it proves

- Create: a Secret Key kit of the right form is returned once; the persisted header has the `/2` format, one collection and no revisions; neither the password nor the kit appears in the persisted text; a short password, an out-of-range cost and a cost above `kdf_capacity_kib` are each refused with their code.
- Unlock: a wrong password and a wrong Secret Key answer `unlock_failed`; a missing kit answers `secret_key_needed` before any work; a malformed kit answers `invalid`. A password over the bound is refused.
- Save and reveal: a secret saved is returned only by `reveal`, equal to what was saved; `list`, `get`, the save result and the delta never contain it. A save returns one new head envelope and one queued operation; an edit also lists the replaced head for deletion. A `totp_seed` secret gives the RFC 6238 codes (base32 seed at T=59, an `otpauth://` seed with 8 digits at four times).
- Lock clears: after `lock`, `reveal`, `list` and `save` answer `locked` and the core reports it is not unlocked.
- Stored form: the records a browser would hold (header, collection wraps, one envelope per head, built here by applying only the deltas) open a second core that reveals the same secrets; a stored record altered to name another item refuses the open (`format`).
- `to_bytes` and `from_bytes`: the vault's file form carries neither the password nor a secret value, opens with the right credentials, refuses a wrong password, and lists the same items.
- Envelope export and import (a second core opened from the same stored records stands in for a second device): a new item and an edit import as `attached` and the edit's delta deletes the replaced head; a repeat is `already_known` with an empty delta; two edits of one item from the same parent leave a conflict, and `save` on it answers `conflict`; an envelope with one altered hex digit is refused (`invalid`) and the unaltered one then imports; another vault's envelope is refused; a tombstone imports and the item reads as absent.
- Generator: default options give 20 characters from every class; a lower-case-only request gives only lower case; a length out of range is refused.
- Bounds: an item over the size limit and a negative or non-finite time are refused.

## What it deliberately does not prove

- The wasm build itself: `wasm-bindgen` glue, the JS entropy source, the `--max-memory` link limit, `free()` from JS. Those need a browser or a headless runner; the crate's README names the build command and the checks.
- Zeroization of memory: it is by construction (`Zeroizing`, `SecretString`, the vault's key types), not measured. The README lists where unzeroed copies can remain.
- Poisoning after a failed write: it is reached only by a fault in the vault after a change, which cannot be injected from outside.
- Key distribution to a second device (W3-07): a second core here is opened from the same stored records.
- The W3-06 cross-target gate (identical key wraps and encodings on native and wasm from shared fixtures). It needs a wasm run to compare against; nonces are random, so it cannot compare whole ciphertexts.
