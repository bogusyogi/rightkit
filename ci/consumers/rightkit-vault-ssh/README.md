# rightkit-vault-ssh 0.1.0 registry consumer

Standalone consumer, outside the workspace. Staged with a path dependency; once the crate is published it pins `rightkit-vault-ssh =0.1.0` exactly and runs `src/main.rs` through the offline directory registry. The program exits non-zero on the first failed assertion.

All keys are synthetic: fixed seeds written in the source. No socket, no process, no network, no file. Requests are byte frames fed to `serve` through an in-memory stream, and replies are decoded here with an independent encoder and the signature libraries used directly.

## What it proves

- `REQUEST_IDENTITIES` lists exactly the keys marked exposable and unexpired: not the hidden key, not the expired ones, not a key whose blob is RSA-shaped. Comments are cleaned to printable ASCII. A locked key source lists nothing. After the clock passes a key's expiry it is no longer listed and cannot be signed with.
- An ed25519 signature and an ecdsa-sha2-nistp256 signature returned for a request verify against the public key with the libraries called directly (`verify_strict`, P-256 ECDSA).
- Add, remove, remove-all, smartcard, lock, unlock, constrained-add, an unknown extension and unknown types each get `FAILURE`; the connection keeps working and the identity list is unchanged.
- A host-constrained key is refused with no session-bind, with a bind whose signature does not verify, with a bind for the wrong host, with data that is not a user-authentication request, with data for a session the connection never bound, with data that embeds another public key, with a host-bound hostkey that contradicts the bind and over a forwarding bind. It signs with a verified bind for the allowed host, and the signature verifies. A refused request never reaches the approval prompt.
- Confirm-each-use: the approver is asked once per request with the verified host (or none), the client's claimed user and service (display only) and the SHA-256 of the data; denied, timed out and unavailable all give `FAILURE`; approved gives a verifying signature.
- RSA is refused: an RSA-shaped key blob, and the RSA hash flags 2 and 4 on an ed25519 key.
- An oversize frame is answered `FAILURE` and `serve` returns `Oversize` without reading the body; sign data over the limit is refused and the connection continues; a truncated frame is an error.
- `sign_with` refuses a secret that does not belong to the public key and a wrong-length secret.

## What it deliberately does not prove

- Any listener, named pipe, Unix socket, peer check or OS prompt: those are the engine's, in `INTEGRATION.md`.
- A real `ssh` client's session-bind bytes. The bind is built here from the draft's layout; verify against OpenSSH once on a real machine.
- Zeroization of memory: it is by construction (`Zeroizing`, `ZeroizeOnDrop` signing keys), not measured.
