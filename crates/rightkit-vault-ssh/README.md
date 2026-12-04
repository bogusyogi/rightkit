# rightkit-vault-ssh

The RightPass SSH signing agent, as a library: the ssh-agent wire protocol, sign only, with per-key policy. The engine that holds the keys links it and supplies the listener; the private key never reaches this crate except inside the engine-side `sign_with`.

**Status: unreviewed.** Written, not compiled and not run when staged. Use synthetic keys until the pack's review gates pass.

## Protocol coverage (draft-miller-ssh-agent)

| Message | Answer |
| --- | --- |
| `REQUEST_IDENTITIES` (11) | `IDENTITIES_ANSWER` (12): only keys the owner marked exposable, not expired, of a type this crate can sign; per-key comment, printable ASCII, 128 characters at most |
| `SIGN_REQUEST` (13) | `SIGN_RESPONSE` (14) for `ssh-ed25519` and `ecdsa-sha2-nistp256` (flags must be 0); `FAILURE` when policy, the approval or the data refuses |
| `EXTENSION` (27) `session-bind@openssh.com` | `SUCCESS` after the host key's signature over the session identifier verifies (ed25519 or ecdsa-sha2-nistp256 host key); `FAILURE` otherwise |
| `ADD_IDENTITY` 17, `REMOVE_IDENTITY` 18, `REMOVE_ALL_IDENTITIES` 19, smartcard 20/21, `LOCK` 22, `UNLOCK` 23, constrained adds 25/26, any other extension, any unknown type | `FAILURE`, nothing changed |

Not supported, by decision: RSA (`rsa-sha2-256`, `rsa-sha2-512`, `ssh-rsa`), ecdsa-sha2-nistp384/521, FIDO `sk-` keys, certificates, SSHSIG namespaces beyond signing the raw data, agent forwarding (refused per key unless the owner allows it), and the `query` extension.

## Policy

`KeyConstraints` per key: `allowed_host_key_fingerprints` (`SHA256:...`, as `ssh-keygen -l` prints it; an empty list allows no host), `require_session_bind`, `confirm_each_use` (through the host's `Approver`, which is the approval queue), `expires_at` and `allow_forwarded`. A key with host constraints needs a verified session binding and user-authentication data for that bound session. Without session-bind support in the client the key is refused: a bare signing request does not prove the target.

## Limits

A client can lie about everything in the sign data (user name, service). Only the verified binding is trusted for the host. A hostile process running as the owner can still open a real session to a real host and ask for a signature; confirmation and the peer check are what answer that.
