# rightkit-vault-ssh

The RightPass SSH signing agent, as a library: the ssh-agent wire protocol, sign only, with per-key policy. The engine that holds the keys links it and supplies the listeners, except the system agent's (below); the private key never reaches this crate except inside the engine-side `sign_with`.

**Status: unreviewed.** Use synthetic keys until the pack's review gates pass.

## The system agent

`SystemAgent::start(socket, keys, approver)` is the agent the owner's own `ssh` uses through `SSH_AUTH_SOCK` or `IdentityAgent`. It runs only between `start` and `stop`. It lists exposable keys, signs only after `Approver` says yes (every time, for every class of data), answers nothing while `KeySource` answers `Locked`, and cannot add, remove, lock or export. The key's constraints still refuse what they refuse.

Unix only: the socket is `0600` in a directory only the user can enter (a missing one is created; an existing one that is open, linked or another user's is refused and not changed), and another user's process is closed unread. Connections have no read timeout; at most 8 are open and the next is closed. The program named in the prompt is what the system says is on the other end of the socket (full path on Linux, file name on macOS), not who started that program.

## Protocol coverage (draft-miller-ssh-agent)

| Message | Answer |
| --- | --- |
| `REQUEST_IDENTITIES` (11) | `IDENTITIES_ANSWER` (12): only keys the owner marked exposable, not expired, of a type this crate can sign; per-key comment, printable ASCII, 128 characters at most |
| `SIGN_REQUEST` (13) | `SIGN_RESPONSE` (14) for `ssh-ed25519` and `ecdsa-sha2-nistp256` (flags must be 0); `FAILURE` when policy, the approval or the data refuses |
| `EXTENSION` (27) `session-bind@openssh.com` | `SUCCESS` after the host key's signature over the session identifier verifies (ed25519 or ecdsa-sha2-nistp256 host key); `FAILURE` otherwise |
| `ADD_IDENTITY` 17, `REMOVE_IDENTITY` 18, `REMOVE_ALL_IDENTITIES` 19, smartcard 20/21, `LOCK` 22, `UNLOCK` 23, constrained adds 25/26, any other extension, any unknown type | `FAILURE`, nothing changed |

## Sign request classes

Each `SIGN_REQUEST` is classified from the data's own format before policy runs (`RequestKind`):

- **`SessionAuth`**: a user-authentication request (RFC 4252 section 7). It can carry a verified session binding, and its host comes only from that binding.
- **`SshSig { namespace }`**: an OpenSSH signed-data preamble (PROTOCOL.sshsig), which is what git's SSH signing and `ssh-keygen -Y sign` send to an agent. The preamble is the six bytes `SSHSIG`, a namespace, an empty reserved string, `sha256` or `sha512`, and the digest. `parse_signed_data` is strict: trailing bytes, an empty, over-long or non-printable namespace, a non-empty reserved field, an unknown hash name and a digest of the wrong length are all refused.
- **`Unknown`**: anything else.

Policy for each class (`decide`):

| Class | Host-pinned key | Other keys |
| --- | --- | --- |
| `SessionAuth` | as before: needs a verified bind and a listed host | confirm when `confirm_each_use`, else allow |
| `SshSig` | `KindNotAllowed` | allowed without a prompt only if the namespace is in `sshsig_namespaces`; otherwise confirm, whatever `confirm_each_use` says |
| `Unknown` | `KindNotAllowed` | always confirm |

An SSHSIG in a namespace the owner has not listed, and every unclassified request, always asks the owner, whatever `confirm_each_use` says; a key with host pins refuses both. An SSHSIG carries no session, so `require_session_bind` does not refuse it. Expiry and forwarding refuse every class. The approval prompt carries the class, so the owner sees the namespace (for example `git`) marked as the client's claim.

`sign_message` builds an SSHSIG over a message with a vault key (through `sign_with`), and `verify_message` checks one. Both use only the construction in PROTOCOL.sshsig: the armor is BEGIN and END lines with base64 wrapped at 70 characters.

## Keys

- `generate_ed25519()` makes a new ed25519 key: the seed comes from `getrandom`, the public blob is derived from it, and the seed is returned as `Zeroizing<[u8; 32]>` in the form `sign_with` reads. `Debug` prints the fingerprint, never the seed.
- `public_line(blob, comment)` writes the `authorized_keys` line. A comment with any control character (a newline above all) or over 256 bytes is refused.

### Decision: FIDO `sk-` keys stay refused

`sk-ssh-ed25519@openssh.com` and `sk-ecdsa-sha2-nistp256@openssh.com` keys are refused everywhere: `parse_public_blob` and `public_blob_from_authorized_key` answer `None`, so they are never listed, never signed for, and `sign_with` answers `UnsupportedAlgorithm`. The reason: an `sk-` key's private half is a handle inside a FIDO authenticator, not seed bytes the engine can hold. Signing needs the device's touch and counter, and the signature carries flags and a counter this agent cannot produce or check. Supporting them would need a device path, which is not in this crate.

## Policy

`KeyConstraints` per key: `allowed_host_key_fingerprints` (`SHA256:...`, as `ssh-keygen -l` prints it; an empty list allows no host), `require_session_bind`, `confirm_each_use` (through the host's `Approver`, which is the approval queue), `expires_at`, `allow_forwarded` and `sshsig_namespaces`. A key with host constraints needs a verified session binding and user-authentication data for that bound session. Without session-bind support in the client the key is refused: a bare signing request does not prove the target.

## Not supported, by decision

RSA (`rsa-sha2-256`, `rsa-sha2-512`, `ssh-rsa`), ecdsa-sha2-nistp384/521, FIDO `sk-` keys (above), certificates, SSHSIG signing with any hash other than `sha256` or `sha512`, agent forwarding (refused per key unless the owner allows it), and the `query` extension.

## Limits

A client can lie about everything in the sign data (user name, service, SSHSIG namespace). Only the verified binding is trusted for the host. A hostile process running as the owner can still ask for a signature; confirmation and the peer check are what answer that.
