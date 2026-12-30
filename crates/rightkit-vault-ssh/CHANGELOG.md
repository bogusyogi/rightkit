# Changelog

## 0.2.2

- `SystemAgent`: a system SSH agent for the owner's own `ssh`, `git` and `ssh-keygen`, on an owner-only Unix socket (`0600`, in a directory closed to group and others, peer uid checked by `rightkit-daemon`). Off until `start`; `stop` or drop removes the socket and no signature follows. Every signature asks the host's `Approver`, whatever the key's constraints allow. Sign-only. A socket path that is not a dead socket of the user's is left as found. Not on Windows (`start` answers `Unsupported`).
- `ApprovalPrompt::lines()` renders the prompt as printable lines, and `ApprovalPrompt::forwarded` is new.
- New Unix dependencies `rightkit-daemon` and `rightkit-fs`; the package metadata now declares the accept thread.
- Tests: the socket host, and an ignored end-to-end test against a real OpenSSH (`tests/openssh.rs`).

## 0.2.1

- Docs: `rsa` 0.10 fixes RUSTSEC-2023-0071, so the docs no longer say that no fixed release exists. RSA keys stay refused. No code change.

## 0.2.0

- SSHSIG (PROTOCOL.sshsig): `parse_signed_data` strictly parses the signed-data preamble that git's SSH signing sends to an agent (refusing trailing bytes, an empty or non-printable namespace, a non-empty reserved field, an unknown hash name and a digest of the wrong length). `sign_message` builds and armors an SSHSIG with `sign_with`, and `verify_message` checks one. Only `sha256` and `sha512` are accepted.
- Classification: each `SIGN_REQUEST` is `RequestKind::SessionAuth`, `RequestKind::SshSig { namespace }` or `RequestKind::Unknown`, carried on `SignContext::kind` and `ApprovalPrompt::kind`.
- Policy: an SSHSIG needs the owner's confirmation on every key unless its namespace is listed in the new `KeyConstraints::sshsig_namespaces`; `Unknown` always needs confirmation. A host-pinned key refuses both with the new `Refusal::KindNotAllowed` (code `kind_not_allowed`). `require_session_bind` does not apply to an SSHSIG, which carries no session.
- `generate_ed25519()` makes an ed25519 key from `getrandom` and returns `GeneratedKey` (public blob, and the seed in the form `sign_with` reads; `Debug` redacts the seed). `public_line(blob, comment)` writes an `authorized_keys` line and refuses a comment with a control character or over 256 bytes.
- FIDO `sk-` keys stay refused; the decision and its reason are in the README.
- Unit tests added for the parsers, the policy classes, the classification and a generated key. This supersedes the earlier note that the crate has no unit tests.
- Dependency: `getrandom` 0.4.

## 0.1.0

- First release (RightPass W4-06). `serve`: the ssh-agent protocol (draft-miller-ssh-agent) server side over any `Read` and `Write` pair. It answers `REQUEST_IDENTITIES` (only what `SshSigner::identities` returns, filtered to keys this crate can sign), `SIGN_REQUEST` for `ssh-ed25519` and `ecdsa-sha2-nistp256`, and the `session-bind@openssh.com` extension (the host key's signature over the session identifier is verified before the binding is recorded). Every add, remove, remove-all, smartcard, lock, unlock, constrained-add, other extension and unknown request answers `FAILURE` and changes nothing. Messages are bounded (`Limits`): an oversize frame is answered `FAILURE` and the connection ends with an error, unread.
- RSA is refused. The only RSA implementation in the RustCrypto tree (`rsa` 0.9) carries RUSTSEC-2023-0071 (Marvin timing side channel, no fixed release), and a key-signing agent is the wrong place to accept it. `rsa-sha2-256` and `rsa-sha2-512` requests, and RSA identities, are refused.
- `SshSigner`: the trait the engine implements (`identities`, `sign(key_id, data, flags, SignContext)`), so the private key never reaches the protocol code. `GuardedSigner` implements it over an engine `KeySource` and an `Approver`: it applies `decide` and calls `sign_with`, the only place key bytes are handled, which derives the public key from the secret, refuses a mismatch and zeroizes.
- `KeyConstraints` and `decide`: allowed host-key fingerprints, require-session-bind, confirm-each-use, expiry and agent-forwarding refusal. A host-constrained key is refused when the request is unbound, when the bind did not verify, when the data is not a user-authentication request for the bound session and when the host is not listed. The default is strict (bind required, confirmation required, no forwarding).
- `parse_userauth` data feeds only the approval prompt (`SignContext::claimed`, marked untrusted); host policy comes from the verified binding. Data that names a different key, or a session this connection never bound while it bound others, is refused.
- The server verifies every signature the signer returns against the public key before it leaves.
- Proven by the registry consumer recipe (`ci/consumers/rightkit-vault-ssh`), offline, synthetic keys only. No unit tests, per the 2026-11-03 rule.
- `public_blob_from_authorized_key` (the engine reads an SSH key item's `public_key` field with it) and `Refusal::RateLimited` (code `rate_limited`). `rightkit-vault-agent` implements `SshSigner` per principal and depends on this crate (this crate has no path dependency, so there is no cycle). It does not use `GuardedSigner`: that checks a key and reads its secret in two separate steps, and the per-principal signer needs them atomic under the vault lock.
