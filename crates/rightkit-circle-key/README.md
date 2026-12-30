# rightkit-circle-key

A key for cloud containers that allows chat between the owner's chats and nothing else.

| Document | Signed by | Says | Lasts |
| --- | --- | --- | --- |
| cloud grant | an owner device | id, scope `chat`, the cloud key | at most 90 days |
| session grant | the cloud key | id, parent, scope `chat`, the session's own keys | at most 24 hours, never past the parent |
| removal list | an owner device | a number, the time and the removed ids | each id until 90 days after the list |

```rust,ignore
// On the owner's computer, once: give `cloud` (two seeds) and `grant` to the cloud environment.
let cloud = Keys::generate()?;
let grant = CloudGrant::issue(&owner_device, &cloud.public().sign, new_id()?, now, ttl);
// In each container:
let session = Keys::generate()?;
let chain = Chain::issue(&cloud, &grant, session.public(), now, MAX_SESSION_SECS);
// Where the session is admitted:
let session = checker.check(&chain, now)?;
```

`Sign` is what an owner device signs with; a host that already holds `rightkit_vault_sync::DeviceKeys` wraps it in a
newtype. Feature `keys` (default) makes key pairs; without it the crate only checks, which is what a Worker needs.

## The encoding, exactly

What another implementation needs to write and check a credential.

- `encode(domain, parts)`: for `domain` and then each part, its length in bytes as 8 bytes big-endian, then the bytes.
- A signed document is JSON `{"format", "body", "signer", "signature"}`. `body` is a JSON **string** holding the
  document; its bytes are signed as they are, never re-serialised. `signer` is the Ed25519 public key and `signature`
  the signature, both lower-case hex. The signature is over `encode("rightkit-circle-key/signed/1", [format, body])`,
  and verification is strict (no small-order keys, no malleable signatures).
- `format` is `rightkit-circle-key/cloud/1`, `…/session/1` or `…/removals/1`.
- The cloud grant's body: `{"id", "scope":"chat", "sign_key", "issued_at", "expires_at"}`.
- The session grant's body: `{"id", "parent", "scope":"chat", "sign_key", "enc_key", "issued_at", "expires_at"}`.
  `id` is the session's address: the first 16 bytes, in hex, of the SHA-256 of
  `encode("rightkit-circle-key/session-id/1", [sign key, encryption key])`, both as raw bytes. `parent` is the grant's
  `id`.
- A removal list's body: `{"seq", "issued_at", "removed":[id]}`.
- A credential (`Chain`) is JSON `{"grant": signed, "session": signed}`.
- Ids are 32 lower-case hex characters, keys lower-case hex, times whole seconds since 1970. The encryption key is an
  X-Wing public key; a key pair's two seeds are 32 bytes each. A field not named here is refused.

## Limits

- The cloud key is a secret in the cloud environment. Whoever reads it can sign sessions until it ends or is removed,
  and each of them may only chat.
- A removal list is only as fresh as the last one that reached the checker. A host can hold back a newer one; the
  24-hour end of a session and the parent's end bound that.
- What is removed is the union of every list seen. A list that lacks an earlier id, or two lists with one number,
  are harmless. A checker that restarts must be given `Checker::removed` back with `Checker::restore`.
- An id is forgotten only by `Checker::forget`, 90 days after the last list that named it.
- A device that has left the list still has its removal lists taken (`Checker::set_former`), for cloud keys and
  sessions only. No removal list takes out a computer that is on the list (`Checker::set_computers`): a computer is
  removed through the list.
- The constructions here have had no outside cryptographic review.
