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

## Limits

- The cloud key is a secret in the cloud environment. Whoever reads it can sign sessions until it ends or is removed,
  and each of them may only chat.
- A removal list is only as fresh as the last one that reached the checker. A host can hold back a newer one; the
  24-hour end of a session and the parent's end bound that.
- What is removed is the union of every list seen. A list that lacks an earlier id, or two lists with one number,
  are harmless. A checker that restarts must be given `Checker::removed` back with `Checker::restore`.
- An id is forgotten only by `Checker::forget`, 90 days after the last list that named it.
- The constructions here have had no outside cryptographic review.
